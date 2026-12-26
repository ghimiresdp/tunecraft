use std::path::PathBuf;

use super::{Backend, managed_file};
use crate::ctx::Ctx;
use crate::error::Result;
use crate::executor::Runner;
use crate::model::{Intent, Op, Program, Service};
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
        let mut commands = Vec::new();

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
                Intent::Service { service, enabled } => {
                    let unit = unit_name(*service);
                    if is_enabled(ctx, unit)? != *enabled {
                        let verb = if *enabled { "enable" } else { "disable" };
                        commands.push(Op::Run {
                            program: Program::Systemctl,
                            args: vec![verb.into(), "--now".into(), unit.into()],
                        });
                    }
                }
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
        ops.extend(commands);
        Ok(ops)
    }

    fn restart_zram(&self, ctx: &Ctx, runner: &dyn Runner, on: bool) -> Result<()> {
        let systemctl = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            runner.run(Program::Systemctl, &args)
        };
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

/// A unit counts as enabled if any `*.wants` folder in /etc links to it.
fn is_enabled(ctx: &Ctx, unit: &str) -> Result<bool> {
    for dir in ctx.read_dir_names("/etc/systemd/system")? {
        if dir.ends_with(".wants") && ctx.exists(format!("/etc/systemd/system/{dir}/{unit}")) {
            return Ok(true);
        }
    }
    Ok(false)
}
