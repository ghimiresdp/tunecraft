//! Snapshots of everything a plan touches, so any apply can be undone.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::executor::{self, Runner, write_atomic};
use crate::model::{Op, Service};
use crate::planner;
use crate::zram::{self, ZramDevice};

pub const SNAPSHOT_DIR: &str = "/var/lib/tunecraft/snapshots";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub created_unix: u64,
    pub label: String,
    pub files: Vec<FileBackup>,
    pub params: Vec<ParamBackup>,
    /// Set if the plan restarts zram.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zram: Option<ZramBackup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServiceBackup>,
    /// Set once the change after this snapshot undid everything, so that a later
    /// [`undo_all`](crate::undo_all) does not go back further.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undid_all: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZramBackup {
    /// The running device; `None` if zram was off.
    pub previous: Option<ZramDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceBackup {
    pub service: Service,
    pub enabled: bool,
    /// Whether it was running; `None` if that was not known.
    pub running: Option<bool>,
}

/// Save the current content of every file and kernel value the ops touch, the
/// state of every service, and what the zram device looks like if they restart
/// it.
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
    let mut zram = None;
    let mut services = Vec::new();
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
            Op::SetService { service, .. } => {
                let status = ctx.backend()?.service(ctx, *service)?;
                services.push(ServiceBackup {
                    service: *service,
                    enabled: status.enabled(),
                    running: status.running,
                });
            }
            Op::SetZram { .. } => {
                zram = Some(ZramBackup {
                    previous: zram::live(ctx)?,
                });
            }
        }
    }

    let manifest = Manifest {
        id,
        created_unix: now,
        label: label.to_owned(),
        files,
        params,
        zram,
        services,
        undid_all: false,
    };
    save(ctx, &manifest)?;
    Ok(manifest)
}

pub(crate) fn save(ctx: &Ctx, manifest: &Manifest) -> Result<()> {
    let json = serde_json::to_string_pretty(manifest).map_err(|e| Error::State(e.to_string()))?;
    let path = ctx
        .path(SNAPSHOT_DIR)
        .join(&manifest.id)
        .join("manifest.json");
    write_atomic(&path, json.as_bytes()).map_err(|e| Error::io(&path, e))
}

/// The ops that put files, kernel values, zram and services back as they were when the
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
    // After the files, because zram is set up from them.
    ops.extend(manifest.zram.iter().map(|zram| Op::SetZram {
        device: zram.previous.clone(),
    }));
    ops.extend(runtime_ops(manifest));

    let mut needed = Vec::with_capacity(ops.len());
    for op in ops {
        if !planner::is_noop(ctx, &op)? {
            needed.push(op);
        }
    }
    Ok(needed)
}

/// The ops that put back the kernel values and services of a snapshot.
pub(crate) fn runtime_ops(manifest: &Manifest) -> Vec<Op> {
    let params = manifest.params.iter().map(|param| Op::WriteKernelParam {
        path: param.path.clone(),
        value: param.previous.clone(),
    });
    let services = manifest.services.iter().map(|backup| Op::SetService {
        service: backup.service,
        enabled: backup.enabled,
        running: backup.running.unwrap_or(backup.enabled),
    });
    params.chain(services).collect()
}

/// Put everything back as it was when the snapshot was taken.
pub fn restore(ctx: &Ctx, manifest: &Manifest, runner: &dyn Runner) -> Result<()> {
    for op in restore_ops(ctx, manifest)? {
        executor::run_op(ctx, &op, runner)?;
    }
    Ok(())
}

/// Restore a snapshot, first taking a new snapshot so the revert itself can
/// be undone. Returns that new snapshot, or `None` if the system already
/// matches the snapshot and nothing was changed.
pub fn revert(ctx: &Ctx, id: &str, runner: &dyn Runner) -> Result<Option<Manifest>> {
    let target = load(ctx, id)?;
    let ops = restore_ops(ctx, &target)?;
    if ops.is_empty() {
        return Ok(None);
    }
    // A manifest is only data on disk: hold it to the same allowlist as a plan.
    for op in &ops {
        executor::validate(op)?;
    }
    for op in &ops {
        if let Some(why) = planner::service_blocker(ctx, op)? {
            return Err(Error::Service(why));
        }
    }
    if ops.iter().any(|op| matches!(op, Op::SetZram { .. }))
        && let Some(why) = zram::restart_blocker(ctx)?
    {
        return Err(Error::Zram(format!(
            "cannot be restarted to revert it: {why}; close some programs first"
        )));
    }
    let before = create(ctx, &ops, &format!("before revert to {id}"))?;
    for op in &ops {
        executor::run_op(ctx, op, runner)?;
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
