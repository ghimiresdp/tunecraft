use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::{Backend, managed_file};
use crate::ctx::Ctx;
use crate::error::Result;
use crate::executor::Runner;
use crate::model::{Availability, Intent, Op, Program, Service, ServiceStatus};
use crate::sysctl;
use crate::zram;

/// Searched in this order; a file in an earlier folder hides a file with the
/// same name in a later one (see sysctl.d(5)).
const SYSCTL_DIRS: &[&str] = &[
    "/etc/sysctl.d",
    "/run/sysctl.d",
    "/usr/local/lib/sysctl.d",
    "/usr/lib/sysctl.d",
    "/lib/sysctl.d",
];

/// Where units are looked for; an earlier folder wins (see systemd.unit(5)).
const UNIT_DIRS: &[&str] = &[
    "/etc/systemd/system",
    "/run/systemd/system",
    "/usr/local/lib/systemd/system",
    "/usr/lib/systemd/system",
    "/lib/systemd/system",
];

/// `99-` plus a name after `sysctl` so it sorts after Ubuntu's `99-sysctl.conf`.
pub const SYSCTL_FILE: &str = "/etc/sysctl.d/99-tunecraft.conf";
pub const TMPFILES_FILE: &str = "/etc/tmpfiles.d/tunecraft.conf";

const ZRAM_SETUP: &str = "systemd-zram-setup@zram0.service";
const ZRAM_SWAP: &str = "dev-zram0.swap";

pub struct SystemdBackend;

impl Backend for SystemdBackend {
    fn name(&self) -> &'static str {
        "systemd"
    }

    fn sysctl_sources(&self, ctx: &Ctx) -> Result<Vec<PathBuf>> {
        sysctl::config_d_sources(ctx, SYSCTL_DIRS)
    }

    fn sysctl_file(&self) -> &'static str {
        SYSCTL_FILE
    }

    fn lower(&self, ctx: &Ctx, intents: &[Intent]) -> Result<Vec<Op>> {
        let mut sysctl_lines = Vec::new();
        let mut tmpfiles_lines = Vec::new();
        let mut zram_lines = Vec::new();
        let mut runtime = Vec::new();
        let mut services = Vec::new();

        for intent in intents {
            match intent {
                Intent::Sysctl { key, value } => {
                    sysctl_lines.push(format!("{key} = {value}"));
                    runtime.push(Op::WriteKernelParam {
                        path: sysctl::proc_path(key),
                        value: value.clone(),
                    });
                }
                Intent::Sysfs { path, value } => {
                    // systemd-tmpfiles writes these at every boot.
                    tmpfiles_lines.push(format!("w {} - - - - {value}", path.display()));
                    runtime.push(Op::WriteKernelParam {
                        path: path.clone(),
                        value: value.clone(),
                    });
                }
                Intent::Service { service, enabled } => services.push(Op::SetService {
                    service: *service,
                    enabled: *enabled,
                    running: *enabled,
                }),
                Intent::Zram {
                    size_mib,
                    algorithm,
                    priority,
                } => {
                    zram_lines.push("[zram0]".to_owned());
                    if let Some(mib) = size_mib {
                        zram_lines.push(format!("zram-size = {mib}"));
                    }
                    if let Some(name) = algorithm {
                        zram_lines.push(format!("compression-algorithm = {name}"));
                    }
                    if let Some(number) = priority {
                        zram_lines.push(format!("swap-priority = {number}"));
                    }
                }
            }
        }

        let mut ops = vec![
            managed_file(SYSCTL_FILE, &sysctl_lines),
            managed_file(TMPFILES_FILE, &tmpfiles_lines),
        ];
        if !zram_lines.is_empty() || ctx.exists(zram::DROP_IN) {
            let file = managed_file(zram::DROP_IN, &zram_lines);
            let contents = match &file {
                Op::WriteFile { contents, .. } => contents,
                _ => "",
            };
            // Other files can still override ours, so ask the whole config.
            let device = zram::Config::with_drop_in(ctx, contents)?.device(ctx)?;
            ops.push(file);
            runtime.push(Op::SetZram { device });
        }
        ops.extend(runtime);
        ops.extend(services);
        Ok(ops)
    }

    fn service(&self, ctx: &Ctx, service: Service) -> Result<ServiceStatus> {
        let name = unit_name(service);
        let mut availability = Availability::Missing;
        for dir in UNIT_DIRS {
            if let Some(unit) = ctx.read(format!("{dir}/{name}"))? {
                // `systemctl mask` links the unit to /dev/null. An empty file
                // masks it too.
                availability = if unit.is_empty() {
                    Availability::Masked
                } else {
                    Availability::Available
                };
                break;
            }
        }
        Ok(ServiceStatus {
            name,
            availability,
            // Masking or removing a unit leaves the link that enabled it.
            enabled_by: match availability {
                Availability::Available => enabled_by(ctx, name)?,
                _ => None,
            },
            running: is_active(ctx, name),
        })
    }

    fn set_service(
        &self,
        runner: &dyn Runner,
        service: Service,
        enabled: bool,
        running: bool,
    ) -> Result<()> {
        let unit = unit_name(service);
        let at_boot = if enabled { "enable" } else { "disable" };
        // Without --quiet, these list the links they change.
        if enabled == running {
            return systemctl(runner, &["--quiet", at_boot, "--now", unit]);
        }
        systemctl(runner, &["--quiet", at_boot, unit])?;
        systemctl(runner, &[if running { "start" } else { "stop" }, unit])
    }

    fn restart_zram(&self, ctx: &Ctx, runner: &dyn Runner, on: bool) -> Result<()> {
        let systemctl = |args: &[&str]| systemctl(runner, args);
        // The swap needs this unit, so systemd stops the swap first.
        systemctl(&["stop", ZRAM_SETUP])?;
        if !runner.simulated() {
            zram::finish_reset(ctx)?;
        }
        // Runs zram-generator again, which reads the new config.
        systemctl(&["daemon-reload"])?;
        if on {
            // systemd refuses a sixth start within ten seconds, which is easy
            // to reach by trying out values. This only clears that count (and
            // an earlier failure), so it does not matter if it fails.
            let _ = systemctl(&["reset-failed", ZRAM_SETUP, ZRAM_SWAP]);
            systemctl(&["start", ZRAM_SWAP])?;
        }
        Ok(())
    }
}

fn unit_name(service: Service) -> &'static str {
    match service {
        Service::Fstrim => "fstrim.timer",
        Service::Earlyoom => "earlyoom.service",
    }
}

fn systemctl(runner: &dyn Runner, args: &[&str]) -> Result<()> {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    runner.run(Program::Systemctl, &args)
}

/// The link that starts a unit at boot, in a folder such as
/// `timers.target.wants`. Links in /run are gone after a reboot.
fn enabled_by(ctx: &Ctx, unit: &str) -> Result<Option<PathBuf>> {
    for dir in UNIT_DIRS.iter().filter(|dir| !dir.starts_with("/run/")) {
        for name in ctx.read_dir_names(dir)? {
            let pulls_in = [".wants", ".requires", ".upholds"]
                .iter()
                .any(|suffix| name.ends_with(suffix));
            let links = format!("{dir}/{name}");
            // Listed, not opened: the target of a link is not important, and
            // in a fake root it can be missing.
            if pulls_in && ctx.read_dir_names(&links)?.iter().any(|link| link == unit) {
                return Ok(Some(PathBuf::from(links).join(unit)));
            }
        }
    }
    Ok(None)
}

/// Whether a unit runs now. No file tells this for a timer, so ask systemd,
/// which any user may. `None` in a fake root, or if systemd does not answer.
fn is_active(ctx: &Ctx, unit: &str) -> Option<bool> {
    if !ctx.is_host() {
        return None;
    }
    let status = Command::new(Program::Systemctl.binary())
        .args(["is-active", "--quiet", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    match status.code()? {
        0 => Some(true),
        3 | 4 => Some(false), // Not active, or no such unit.
        _ => None,
    }
}
