//! Runs a plan: validate every op, snapshot what it touches, apply, and roll
//! back from the snapshot if a step fails.
//!
//! The future root helper (D-Bus + polkit, for the GUI) will call [`validate`]
//! and [`apply`] too, so this is the one place that decides what Tunecraft may
//! change.

use std::cell::RefCell;
use std::fs::{self, File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};
use std::process::Command;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::{Op, Program};
use crate::planner::{self, Plan};
use crate::snapshot::{self, Manifest};
use crate::zram;

/// Folders Tunecraft may write files in. Backends for other init systems add
/// theirs here (e.g. `/etc/local.d/` for OpenRC).
const WRITABLE_PREFIXES: &[&str] = &[
    "/etc/tunecraft/",
    "/etc/sysctl.d/",
    "/etc/tmpfiles.d/",
    "/etc/systemd/",
    "/etc/udev/rules.d/",
];

const KERNEL_PREFIXES: &[&str] = &["/proc/sys/", "/sys/"];

/// Runs the allowed programs. Swappable so tests and `--root` sandboxes
/// never call the real `systemctl`.
pub trait Runner {
    fn run(&self, program: Program, args: &[String]) -> Result<()>;

    /// Whether programs are only recorded, so nothing they would do can be
    /// waited for or checked.
    fn simulated(&self) -> bool {
        false
    }
}

pub struct HostRunner;

impl Runner for HostRunner {
    fn run(&self, program: Program, args: &[String]) -> Result<()> {
        let cmd = format!("{} {}", program.binary(), args.join(" "));
        let status = Command::new(program.binary())
            .args(args)
            .status()
            .map_err(|e| Error::Command {
                cmd: cmd.clone(),
                reason: e.to_string(),
            })?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::Command {
                cmd,
                reason: status.to_string(),
            })
        }
    }
}

/// Records commands instead of running them.
#[derive(Default)]
pub struct RecordingRunner {
    pub calls: RefCell<Vec<String>>,
    /// Also print each command to stderr.
    pub echo: bool,
}

impl Runner for RecordingRunner {
    fn run(&self, program: Program, args: &[String]) -> Result<()> {
        let cmd = format!("{} {}", program.binary(), args.join(" "));
        if self.echo {
            eprintln!("would run: {cmd}");
        }
        self.calls.borrow_mut().push(cmd);
        Ok(())
    }

    fn simulated(&self) -> bool {
        true
    }
}

/// Reject ops outside the allowed paths, relative paths and `..`.
pub fn validate(op: &Op) -> Result<()> {
    let (path, allowed) = match op {
        Op::WriteFile { path, .. } | Op::RemoveFile { path } => (path, WRITABLE_PREFIXES),
        Op::WriteKernelParam { path, .. } => (path, KERNEL_PREFIXES),
        // `Service` is already a closed list, and zram is always `zram0`.
        Op::SetService { .. } | Op::SetZram { .. } => return Ok(()),
    };
    let ok = path.is_absolute()
        && !path.components().any(|c| c == Component::ParentDir)
        && allowed.iter().any(|prefix| path.starts_with(prefix));
    if ok {
        Ok(())
    } else {
        Err(Error::Forbidden(path.clone()))
    }
}

/// Apply a plan. Returns the snapshot taken before the change, or `None` if
/// there was nothing to do.
pub fn apply(ctx: &Ctx, plan: &Plan, runner: &dyn Runner) -> Result<Option<Manifest>> {
    apply_ops(ctx, &plan.ops, &plan.label(), runner)
}

/// [`apply`] for ops that do not come from a plan of settings.
pub(crate) fn apply_ops(
    ctx: &Ctx,
    ops: &[Op],
    label: &str,
    runner: &dyn Runner,
) -> Result<Option<Manifest>> {
    if ops.is_empty() {
        return Ok(None);
    }
    for op in ops {
        validate(op)?;
    }
    let manifest = snapshot::create(ctx, ops, label)?;
    for op in ops {
        if let Err(err) = run_op(ctx, op, runner).and_then(|()| verify(ctx, op, runner)) {
            // Best effort: the original error matters more than a restore error.
            let _ = snapshot::restore(ctx, &manifest, runner);
            return Err(Error::RolledBack {
                reason: err.to_string(),
                snapshot: manifest.id,
            });
        }
    }
    Ok(Some(manifest))
}

/// Check an op that can fail without an error.
fn verify(ctx: &Ctx, op: &Op, runner: &dyn Runner) -> Result<()> {
    if runner.simulated() {
        return Ok(());
    }
    match op {
        Op::SetZram { device } => zram::verify(ctx, device),
        // systemd skips a unit whose conditions are not met, and does not call
        // that a failure.
        Op::SetService { service, .. } if !planner::is_noop(ctx, op)? => {
            let status = ctx.backend()?.service(ctx, *service)?;
            Err(Error::Service(format!(
                "{0} is {1}; `systemctl status {0}` may say why",
                status.name,
                planner::describe_service(status.enabled(), status.running)
            )))
        }
        _ => Ok(()),
    }
}

pub(crate) fn run_op(ctx: &Ctx, op: &Op, runner: &dyn Runner) -> Result<()> {
    match op {
        Op::WriteFile { path, contents } => {
            write_atomic(&ctx.path(path), contents.as_bytes()).map_err(|e| Error::io(path, e))
        }
        Op::RemoveFile { path } => {
            remove_if_exists(&ctx.path(path)).map_err(|e| Error::io(path, e))
        }
        // Kernel files cannot be replaced by rename; write in place.
        Op::WriteKernelParam { path, value } => {
            fs::write(ctx.path(path), value).map_err(|e| Error::io(path, e))
        }
        Op::SetService {
            service,
            enabled,
            running,
        } => ctx
            .backend()?
            .set_service(runner, *service, *enabled, *running),
        Op::SetZram { device } => ctx.backend()?.restart_zram(ctx, runner, device.is_some()),
    }
}

/// Write through a temporary file and rename, so a crash never leaves a
/// half-written config file.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("path has no parent folder"))?;
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("path has no file name"))?;
    let tmp = dir.join(format!(".{}.tunecraft-tmp", name.to_string_lossy()));
    {
        let mut file = File::create(&tmp)?;
        file.write_all(data)?;
        file.set_permissions(Permissions::from_mode(0o644))?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

pub(crate) fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
