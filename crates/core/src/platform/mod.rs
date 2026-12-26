//! Distro and init-system detection, and the backends that hide init-system
//! differences from modules.
//!
//! # Adding a backend for another init system
//!
//! 1. Create `platform/<name>.rs` with a type that implements [`Backend`].
//! 2. Decide, for each [`Intent`], how it is applied now and kept at boot.
//!    For OpenRC, for example: sysctl values still go to `/etc/sysctl.d/`
//!    (its `sysctl` service reads that folder, plus `/etc/sysctl.conf` last);
//!    sysfs values go to a `/etc/local.d/tunecraft.start` script; services map
//!    to `rc-update add|del` and `rc-service start|stop`.
//! 3. Return it from [`backend_for`].
//! 4. Allow any new paths it writes in `executor::WRITABLE_PREFIXES`.
//! 5. Add a fixture under `tests/fixtures/` and tests for its plans.
//!
//! Modules need no changes, except ones that are tied to one init system
//! (journald, systemd-oomd), which report [`crate::model::Support::Unsupported`].

mod systemd;

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;

pub use systemd::SystemdBackend;

use crate::ctx::{Ctx, rooted};
use crate::error::Result;
use crate::executor::Runner;
use crate::model::{Intent, Op, Service, ServiceStatus};

/// First line of every file Tunecraft owns.
pub const MANAGED_HEADER: &str = "# Managed by Tunecraft. Edit with `tune set`, not by hand.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InitSystem {
    Systemd,
    OpenRc,
    Runit,
    S6,
    Dinit,
    Unknown,
}

impl fmt::Display for InitSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InitSystem::Systemd => "systemd",
            InitSystem::OpenRc => "openrc",
            InitSystem::Runit => "runit",
            InitSystem::S6 => "s6",
            InitSystem::Dinit => "dinit",
            InitSystem::Unknown => "unknown",
        })
    }
}

/// What handles device events, which decides how per-device settings
/// (like the I/O scheduler) are kept for hot-plugged disks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceManager {
    /// systemd-udevd or eudev; both read `/etc/udev/rules.d`.
    Udev,
    Mdev,
    None,
}

impl fmt::Display for DeviceManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DeviceManager::Udev => "udev",
            DeviceManager::Mdev => "mdev",
            DeviceManager::None => "none",
        })
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OsRelease {
    pub id: String,
    pub id_like: Vec<String>,
    pub version_id: Option<String>,
    pub pretty_name: String,
}

impl OsRelease {
    pub fn parse(text: &str) -> Self {
        let mut os = OsRelease::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches('"').trim_matches('\'').to_owned();
            match key.trim() {
                "ID" => os.id = value,
                "ID_LIKE" => os.id_like = value.split_whitespace().map(str::to_owned).collect(),
                "VERSION_ID" => os.version_id = Some(value),
                "PRETTY_NAME" => os.pretty_name = value,
                _ => {}
            }
        }
        if os.pretty_name.is_empty() {
            os.pretty_name = os.id.clone();
        }
        os
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Platform {
    pub os: OsRelease,
    pub init: InitSystem,
    pub device_manager: DeviceManager,
}

impl Platform {
    pub fn detect(root: &Path) -> Self {
        let read = |p: &str| std::fs::read_to_string(rooted(root, Path::new(p))).ok();
        let exists = |p: &str| rooted(root, Path::new(p)).exists();

        let os = read("/etc/os-release")
            .or_else(|| read("/usr/lib/os-release"))
            .map(|text| OsRelease::parse(&text))
            .unwrap_or_default();

        let init = detect_init(&exists, read("/proc/1/comm").as_deref());

        let device_manager = if exists("/run/udev") {
            DeviceManager::Udev
        } else if exists("/sbin/mdev") {
            DeviceManager::Mdev
        } else {
            DeviceManager::None
        };

        Platform {
            os,
            init,
            device_manager,
        }
    }
}

fn detect_init(exists: &dyn Fn(&str) -> bool, pid1_comm: Option<&str>) -> InitSystem {
    // The same test sd_booted(3) uses.
    if exists("/run/systemd/system") {
        return InitSystem::Systemd;
    }
    if exists("/run/openrc") {
        return InitSystem::OpenRc;
    }
    match pid1_comm.map(str::trim) {
        Some("runit") => InitSystem::Runit,
        Some("s6-svscan") => InitSystem::S6,
        Some("dinit") => InitSystem::Dinit,
        _ => InitSystem::Unknown,
    }
}

/// Everything that differs between init systems lives behind this trait.
pub trait Backend: Send + Sync {
    fn name(&self) -> &'static str;

    /// Files that hold saved sysctl values, in the order they are applied:
    /// a later file wins.
    fn sysctl_sources(&self, ctx: &Ctx) -> Result<Vec<PathBuf>>;

    /// The sysctl file Tunecraft owns.
    fn sysctl_file(&self) -> &'static str;

    /// Turn the full list of intents into ops. Ops that would change nothing
    /// are dropped later by the planner, so a backend can always emit the
    /// complete set (for example, rewrite its whole sysctl file).
    fn lower(&self, ctx: &Ctx, intents: &[Intent]) -> Result<Vec<Op>>;

    /// Whether a service is installed, starts at boot and runs now.
    fn service(&self, ctx: &Ctx, service: Service) -> Result<ServiceStatus>;

    /// Make a service start at boot or not, and start or stop it now.
    fn set_service(
        &self,
        runner: &dyn Runner,
        service: Service,
        enabled: bool,
        running: bool,
    ) -> Result<()>;

    /// Remove the running zram device and, if `on`, create it again from the
    /// saved config.
    fn restart_zram(&self, ctx: &Ctx, runner: &dyn Runner, on: bool) -> Result<()>;
}

pub fn backend_for(init: InitSystem) -> Option<Box<dyn Backend>> {
    match init {
        InitSystem::Systemd => Some(Box::new(SystemdBackend)),
        // OpenRC, runit, s6 and dinit backends go here.
        _ => None,
    }
}

/// A file Tunecraft owns: written with a header when there is content,
/// removed when there is none.
pub(crate) fn managed_file(path: &str, lines: &[String]) -> Op {
    if lines.is_empty() {
        Op::RemoveFile { path: path.into() }
    } else {
        let mut contents = format!("{MANAGED_HEADER}\n");
        for line in lines {
            contents.push_str(line);
            contents.push('\n');
        }
        Op::WriteFile {
            path: path.into(),
            contents,
        }
    }
}
