//! Snapshots of everything a plan touches, so any apply can be undone.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::executor::{self, remove_if_exists, write_atomic};
use crate::model::Op;
use crate::planner;

pub const SNAPSHOT_DIR: &str = "/var/lib/tunecraft/snapshots";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub created_unix: u64,
    pub label: String,
    pub files: Vec<FileBackup>,
    pub params: Vec<ParamBackup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileBackup {
    pub path: PathBuf,
    /// Name of the copy inside the snapshot; `None` if the file did not exist.
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamBackup {
    pub path: PathBuf,
    pub previous: String,
}

/// Save the current content of every file and kernel value the ops touch.
pub fn create(ctx: &Ctx, ops: &[Op], label: &str) -> Result<Manifest> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = ctx.path(SNAPSHOT_DIR);
    let mut id = now.to_string();
    let mut n = 1;
    while base.join(&id).exists() {
        id = format!("{now}-{n}");
        n += 1;
    }
    let dir = base.join(&id);
    let files_dir = dir.join("files");
    fs::create_dir_all(&files_dir).map_err(|e| Error::io(&files_dir, e))?;

    let mut files = Vec::new();
    let mut params = Vec::new();
    let mut seen = BTreeSet::new();
    for op in ops {
        match op {
            Op::WriteFile { path, .. } | Op::RemoveFile { path } => {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let backup = match ctx.read(path)? {
                    Some(text) => {
                        let name = files.len().to_string();
                        let copy = files_dir.join(&name);
                        fs::write(&copy, text).map_err(|e| Error::io(&copy, e))?;
                        Some(name)
                    }
                    None => None,
                };
                files.push(FileBackup {
                    path: path.clone(),
                    backup,
                });
            }
            Op::WriteKernelParam { path, .. } => {
                if seen.insert(path.clone())
                    && let Some(previous) = ctx.read_trimmed(path)?
                {
                    params.push(ParamBackup {
                        path: path.clone(),
                        previous,
                    });
                }
            }
            // TODO: record whether services were enabled, so revert can undo
            // `systemctl enable/disable` once modules start using services.
            Op::Run { .. } => {}
        }
    }

    let manifest = Manifest {
        id,
        created_unix: now,
        label: label.to_owned(),
        files,
        params,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| Error::State(e.to_string()))?;
    let path = dir.join("manifest.json");
    write_atomic(&path, json.as_bytes()).map_err(|e| Error::io(&path, e))?;
    Ok(manifest)
}

/// The ops that put files and kernel values back as they were when the
/// snapshot was taken, leaving out any that would change nothing. Show them
/// with [`planner::describe`](crate::planner::describe) to preview a revert.
pub fn restore_ops(ctx: &Ctx, manifest: &Manifest) -> Result<Vec<Op>> {
    let files_dir = PathBuf::from(SNAPSHOT_DIR).join(&manifest.id).join("files");
    let mut ops = Vec::new();
    for file in &manifest.files {
        ops.push(match &file.backup {
            Some(name) => {
                let copy = files_dir.join(name);
                let contents = ctx.read(&copy)?.ok_or_else(|| {
                    Error::State(format!(
                        "snapshot {} lost its copy of {} ({})",
                        manifest.id,
                        file.path.display(),
                        copy.display()
                    ))
                })?;
                Op::WriteFile {
                    path: file.path.clone(),
                    contents,
                }
            }
            None => Op::RemoveFile {
                path: file.path.clone(),
            },
        });
    }
    ops.extend(manifest.params.iter().map(|param| Op::WriteKernelParam {
        path: param.path.clone(),
        value: param.previous.clone(),
    }));

    let mut needed = Vec::with_capacity(ops.len());
    for op in ops {
        if !planner::is_noop(ctx, &op)? {
            needed.push(op);
        }
    }
    Ok(needed)
}

/// Put files and kernel values back as they were when the snapshot was taken.
pub fn restore(ctx: &Ctx, manifest: &Manifest) -> Result<()> {
    for op in restore_ops(ctx, manifest)? {
        run_restore_op(ctx, &op)?;
    }
    Ok(())
}

fn run_restore_op(ctx: &Ctx, op: &Op) -> Result<()> {
    match op {
        Op::WriteFile { path, contents } => {
            write_atomic(&ctx.path(path), contents.as_bytes()).map_err(|e| Error::io(path, e))
        }
        Op::RemoveFile { path } => {
            remove_if_exists(&ctx.path(path)).map_err(|e| Error::io(path, e))
        }
        Op::WriteKernelParam { path, value } => {
            fs::write(ctx.path(path), value).map_err(|e| Error::io(path, e))
        }
        Op::Run { .. } => unreachable!("restore_ops never runs programs"),
    }
}

/// Restore a snapshot, first taking a new snapshot so the revert itself can
/// be undone. Returns that new snapshot, or `None` if the system already
/// matches the snapshot and nothing was changed.
pub fn revert(ctx: &Ctx, id: &str) -> Result<Option<Manifest>> {
    let target = load(ctx, id)?;
    let ops = restore_ops(ctx, &target)?;
    if ops.is_empty() {
        return Ok(None);
    }
    // A manifest is only data on disk: hold it to the same allowlist as a plan.
    for op in &ops {
        executor::validate(op)?;
    }
    let before = create(ctx, &ops, &format!("before revert to {id}"))?;
    for op in &ops {
        run_restore_op(ctx, op)?;
    }
    Ok(Some(before))
}

pub fn load(ctx: &Ctx, id: &str) -> Result<Manifest> {
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return Err(Error::SnapshotNotFound(id.to_owned()));
    }
    let path = PathBuf::from(SNAPSHOT_DIR).join(id).join("manifest.json");
    let text = ctx
        .read(&path)?
        .ok_or_else(|| Error::SnapshotNotFound(id.to_owned()))?;
    serde_json::from_str(&text).map_err(|e| Error::State(format!("{}: {e}", path.display())))
}

/// All snapshots, oldest first.
pub fn list(ctx: &Ctx) -> Result<Vec<Manifest>> {
    let mut all = Vec::new();
    for id in ctx.read_dir_names(SNAPSHOT_DIR)? {
        if let Ok(manifest) = load(ctx, &id) {
            all.push(manifest);
        }
    }
    all.sort_by(|a, b| (a.created_unix, &a.id).cmp(&(b.created_unix, &b.id)));
    Ok(all)
}
