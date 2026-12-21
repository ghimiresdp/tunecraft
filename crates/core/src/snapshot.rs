//! Snapshots of everything a plan touches, so any apply can be undone.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::executor::{remove_if_exists, write_atomic};
use crate::model::Op;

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

/// Put files and kernel values back as they were when the snapshot was taken.
pub fn restore(ctx: &Ctx, manifest: &Manifest) -> Result<()> {
    let files_dir = ctx.path(SNAPSHOT_DIR).join(&manifest.id).join("files");
    for file in &manifest.files {
        let target = ctx.path(&file.path);
        match &file.backup {
            Some(name) => {
                let copy = files_dir.join(name);
                let data = fs::read(&copy).map_err(|e| Error::io(&copy, e))?;
                write_atomic(&target, &data).map_err(|e| Error::io(&file.path, e))?;
            }
            None => remove_if_exists(&target).map_err(|e| Error::io(&file.path, e))?,
        }
    }
    for param in &manifest.params {
        fs::write(ctx.path(&param.path), &param.previous).map_err(|e| Error::io(&param.path, e))?;
    }
    Ok(())
}

/// Restore a snapshot, first taking a new snapshot so the revert itself can
/// be undone. Returns that new snapshot.
pub fn revert(ctx: &Ctx, id: &str) -> Result<Manifest> {
    let target = load(ctx, id)?;
    // Describe the same paths as ops so `create` captures their current state.
    let mut touched: Vec<Op> = target
        .files
        .iter()
        .map(|f| Op::RemoveFile {
            path: f.path.clone(),
        })
        .collect();
    touched.extend(target.params.iter().map(|p| Op::WriteKernelParam {
        path: p.path.clone(),
        value: String::new(),
    }));
    let before = create(ctx, &touched, &format!("before revert to {id}"))?;
    restore(ctx, &target)?;
    Ok(before)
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
