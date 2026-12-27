//! Undoing everything Tunecraft changed: `tune revert --all`, and
//! `tune uninstall --revert`.
//!
//! [`snapshot::revert`](crate::snapshot::revert) undoes one change. This goes
//! back to the values from before the first one, in a single step.

use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::executor::{self, Runner};
use crate::model::Op;
use crate::planner;
use crate::snapshot::{self, Manifest, SNAPSHOT_DIR};
use crate::state::{STATE_FILE, State};
use crate::zram::{self, ZramDevice};

#[derive(Debug, Clone, Serialize)]
pub struct UndoAll {
    /// Only ops that change something.
    pub ops: Vec<Op>,
    /// What will not be back to its old value right away, and why.
    pub notes: Vec<String>,
}

/// Plan how to put the system back as it was before Tunecraft's first change.
///
/// The files that only Tunecraft writes are removed, whatever the snapshots
/// say, so that nothing of it is left even if old snapshots are missing. Kernel
/// values and services go back to what the oldest snapshot of each one holds.
pub fn plan(ctx: &Ctx) -> Result<UndoAll> {
    let mut snapshots = snapshot::list(ctx)?;
    // What came before an earlier undo of everything is settled. Its values must
    // not replace what the user set up since.
    if let Some(last) = snapshots.iter().rposition(|s| s.undid_all) {
        snapshots.drain(..=last);
    }
    let mut ops = Vec::new();
    // Without a backend nothing can have been changed.
    if let Ok(backend) = ctx.backend() {
        // With nothing to manage, this removes every file the backend owns, and
        // sets zram up again from the config that is left.
        ops = backend.lower(ctx, &[])?;
    }
    ops.push(Op::RemoveFile {
        path: STATE_FILE.into(),
    });
    for old in snapshots.iter().flat_map(snapshot::runtime_ops) {
        if !ops.iter().any(|op| same_target(op, &old)) {
            ops.push(old);
        }
    }

    let mut undo = UndoAll {
        ops: Vec::new(),
        notes: Vec::new(),
    };
    for op in ops {
        let done = match &op {
            Op::SetZram { device } => {
                zram::matches(&zram::live(ctx)?, &complete(device, &snapshots))
            }
            _ => planner::is_noop(ctx, &op)?,
        };
        if done {
            continue;
        }
        // Do not fail on these: they must not get in the way of the rest.
        if let Some(why) = planner::service_blocker(ctx, &op)? {
            undo.notes.push(why);
        } else if matches!(op, Op::SetZram { .. })
            && let Some(why) = zram::restart_blocker(ctx)?
        {
            undo.notes.push(format!(
                "zram is not restarted now: {why}. It is back to its old settings after a reboot."
            ));
        } else {
            undo.ops.push(op);
        }
    }
    if !State::load(ctx)?.settings.is_empty() && !snapshots.iter().any(is_first) {
        undo.notes.push(
            "the snapshot of the first change is missing, so some old values are not known. \
             Kernel settings are back to the system's own after a reboot; check services \
             such as fstrim.timer yourself."
                .into(),
        );
    }
    Ok(undo)
}

/// Run the plan. Like any other change it is rolled back if a step fails, and
/// can be undone with the snapshot it returns.
pub fn apply(ctx: &Ctx, plan: &UndoAll, runner: &dyn Runner) -> Result<Option<Manifest>> {
    let Some(mut manifest) = executor::apply_ops(ctx, &plan.ops, "before revert --all", runner)?
    else {
        return Ok(None);
    };
    // With notes, something is left to undo, which needs the older snapshots.
    if plan.notes.is_empty() {
        manifest.undid_all = true;
        snapshot::save(ctx, &manifest)?;
    }
    Ok(Some(manifest))
}

/// Delete all snapshots, and Tunecraft's folders if nothing else is in them.
pub fn remove_data(ctx: &Ctx) -> Result<()> {
    ignore_missing(SNAPSHOT_DIR, fs::remove_dir_all(ctx.path(SNAPSHOT_DIR)))?;
    for file in [SNAPSHOT_DIR, STATE_FILE] {
        if let Some(dir) = Path::new(file).parent() {
            match fs::remove_dir(ctx.path(dir)) {
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {}
                result => ignore_missing(dir, result)?,
            }
        }
    }
    Ok(())
}

/// What the config does not say, for example the algorithm when it is left to
/// the kernel, was what the device had before the first change. Without this, a
/// device that differs only in that would seem to need no restart.
fn complete(device: &Option<ZramDevice>, snapshots: &[Manifest]) -> Option<ZramDevice> {
    let mut device = device.clone()?;
    let first = snapshots.iter().find_map(|s| s.zram.as_ref());
    if let Some(old) = first.and_then(|zram| zram.previous.clone()) {
        device.size_mib = device.size_mib.or(old.size_mib);
        device.algorithm = device.algorithm.or(old.algorithm);
        device.priority = device.priority.or(old.priority);
    }
    Some(device)
}

fn ignore_missing(path: impl AsRef<Path>, result: io::Result<()>) -> Result<()> {
    match result {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::io(path.as_ref(), e)),
        _ => Ok(()),
    }
}

/// Whether nothing was managed yet when the snapshot was taken.
fn is_first(manifest: &Manifest) -> bool {
    manifest
        .files
        .iter()
        .any(|file| file.path == Path::new(STATE_FILE) && file.backup.is_none())
}

fn same_target(a: &Op, b: &Op) -> bool {
    match (a, b) {
        (Op::WriteKernelParam { path: a, .. }, Op::WriteKernelParam { path: b, .. }) => a == b,
        (Op::SetService { service: a, .. }, Op::SetService { service: b, .. }) => a == b,
        _ => false,
    }
}
