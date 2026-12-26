//! Data types shared by modules, backends, the planner and frontends.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::zram::ZramDevice;

/// A setting value. Kept small on purpose; sizes are strings like `8G`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Str(String),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bool(b) => f.write_str(if *b { "on" } else { "off" }),
            Value::Int(i) => write!(f, "{i}"),
            Value::Str(s) => f.write_str(s),
        }
    }
}

/// The type and allowed range of a setting.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Int {
        min: i64,
        max: i64,
    },
    Bool,
    Choice {
        options: &'static [&'static str],
    },
    /// An amount of memory such as `8G`, or `off`.
    Size {
        min_mib: u64,
        max_mib: u64,
    },
}

impl Kind {
    /// Parse user input (CLI argument, TUI field) into a checked value.
    pub fn parse(&self, raw: &str) -> Result<Value, String> {
        let raw = raw.trim();
        let value = match self {
            Kind::Int { .. } => Value::Int(
                raw.parse()
                    .map_err(|_| format!("`{raw}` is not a whole number"))?,
            ),
            Kind::Bool => match raw {
                "1" | "true" | "yes" | "on" => Value::Bool(true),
                "0" | "false" | "no" | "off" => Value::Bool(false),
                _ => return Err(format!("`{raw}` is not on/off")),
            },
            Kind::Choice { .. } => Value::Str(raw.to_owned()),
            Kind::Size { .. } => Value::Str(format_size(parse_size(raw)?)),
        };
        self.check(&value)?;
        Ok(value)
    }

    pub fn check(&self, value: &Value) -> Result<(), String> {
        match (self, value) {
            (Kind::Int { min, max }, Value::Int(i)) => {
                if (*min..=*max).contains(i) {
                    Ok(())
                } else {
                    Err(format!("{i} is outside {min}..={max}"))
                }
            }
            (Kind::Bool, Value::Bool(_)) => Ok(()),
            (Kind::Choice { options }, Value::Str(s)) => {
                if options.contains(&s.as_str()) {
                    Ok(())
                } else {
                    Err(format!("`{s}` is not one of: {}", options.join(", ")))
                }
            }
            (Kind::Size { min_mib, max_mib }, Value::Str(s)) => match parse_size(s)? {
                0 => Ok(()),
                mib if (*min_mib..=*max_mib).contains(&mib) => Ok(()),
                _ => Err(format!(
                    "{s} is outside {}..={}",
                    format_size(*min_mib),
                    format_size(*max_mib)
                )),
            },
            (kind, value) => Err(format!("{value} is not a valid {}", kind.name())),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Kind::Int { .. } => "number",
            Kind::Bool => "on/off value",
            Kind::Choice { .. } => "choice",
            Kind::Size { .. } => "size",
        }
    }
}

/// Parse `8G`, `512M`, `1.5 GiB` or `off` into MiB. A bare number is refused,
/// because config files and tools disagree on its unit.
pub fn parse_size(raw: &str) -> Result<u64, String> {
    let text = raw.trim().to_ascii_lowercase();
    if text == "off" || text == "0" {
        return Ok(0);
    }
    let split = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let bad = || format!("`{raw}` is not a size; use for example 8G, 512M or off");
    let number: f64 = number.parse().map_err(|_| bad())?;
    let mib = match unit.trim() {
        "m" | "mb" | "mib" => number,
        "g" | "gb" | "gib" => number * 1024.0,
        "t" | "tb" | "tib" => number * 1024.0 * 1024.0,
        "" => return Err(format!("`{raw}` needs a unit, for example {raw}M")),
        _ => return Err(bad()),
    };
    // Not 0, which would mean `off`.
    Ok((mib.round() as u64).max(1))
}

/// The shortest exact form: 8192 MiB -> `8G`, 1536 -> `1536M`, 0 -> `off`.
pub fn format_size(mib: u64) -> String {
    match mib {
        0 => "off".into(),
        mib if mib % 1024 == 0 => format!("{}G", mib / 1024),
        mib => format!("{mib}M"),
    }
}

/// Static description of one setting.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct SettingSpec {
    /// `<module>.<name>`, e.g. `memory.swappiness`.
    pub key: &'static str,
    pub title: &'static str,
    /// What it does and the trade-off, shown in the TUI and `tune get`.
    pub help: &'static str,
    pub kind: Kind,
}

#[derive(Debug, Clone, Serialize)]
pub struct Recommendation {
    pub value: Value,
    pub reason: String,
}

/// What a module found out about one setting on this system.
#[derive(Debug, Clone, Serialize)]
pub struct SettingState {
    pub key: String,
    /// The value the kernel or service is using right now.
    pub current: Option<Value>,
    /// The value that will apply after a reboot, if any config file sets it.
    pub persisted: Option<Value>,
    /// The file that sets `persisted`.
    pub persisted_source: Option<PathBuf>,
    /// Kernel or distro default.
    pub default: Option<Value>,
    pub recommended: Option<Recommendation>,
    /// Whether Tunecraft manages this setting (it is in the state file).
    pub managed: bool,
    /// Reasons the managed value is not what is running or saved.
    pub conflicts: Vec<String>,
}

/// Whether a module can be used on this system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum Support {
    Supported,
    Unsupported(String),
    NeedsPackage(String),
    /// Another tool (TLP, power-profiles-daemon, ...) controls this area.
    /// Tunecraft shows it read-only instead of fighting over it.
    ManagedElsewhere(String),
}

impl fmt::Display for Support {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Support::Supported => f.write_str("supported"),
            Support::Unsupported(why) => write!(f, "unsupported: {why}"),
            Support::NeedsPackage(pkg) => write!(f, "needs package `{pkg}`"),
            Support::ManagedElsewhere(by) => write!(f, "managed by {by} (read-only)"),
        }
    }
}

/// A service known by its role, not by its unit or script name. Each backend
/// maps it to the real name for its init system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    /// Periodic TRIM of SSDs (`fstrim.timer` on systemd, a cron job elsewhere).
    Fstrim,
    Earlyoom,
}

/// What a backend found out about a service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus {
    /// Its real name, e.g. `fstrim.timer`.
    pub name: &'static str,
    pub availability: Availability,
    /// The file or link that starts it at boot, if one does.
    pub enabled_by: Option<PathBuf>,
    /// Whether it runs now; `None` if that is not known, as in a fake root.
    pub running: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// Not installed.
    Missing,
    /// Blocked by the administrator, so that nothing can start it.
    Masked,
}

impl ServiceStatus {
    pub fn enabled(&self) -> bool {
        self.enabled_by.is_some()
    }

    /// Whether it is already as wanted, as far as that is known.
    pub fn matches(&self, enabled: bool, running: bool) -> bool {
        self.enabled() == enabled && self.running.is_none_or(|now| now == running)
    }

    /// Why it cannot be turned on, if it cannot.
    pub fn blocker(&self) -> Option<String> {
        let name = self.name;
        match self.availability {
            Availability::Available => None,
            Availability::Missing => Some(format!("{name} is not installed")),
            Availability::Masked => Some(format!(
                "{name} is masked; `sudo systemctl unmask {name}` allows it again"
            )),
        }
    }
}

/// What a module wants, independent of the init system.
///
/// Modules return these; a [`crate::platform::Backend`] decides how each one is
/// applied now and how it is kept across reboots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// A kernel parameter under `/proc/sys`, e.g. `vm.swappiness`.
    Sysctl { key: String, value: String },
    /// A value under `/sys` that has to be written again at every boot.
    Sysfs { path: PathBuf, value: String },
    /// Enable and start, or disable and stop, a service.
    Service { service: Service, enabled: bool },
    /// The zram swap device. `None` leaves a value to the rest of the config;
    /// a size of 0 turns zram off.
    Zram {
        size_mib: Option<u64>,
        algorithm: Option<String>,
        priority: Option<i64>,
    },
}

/// A concrete step the executor runs. Plain data, so a plan can be shown,
/// serialized, validated and snapshotted before anything changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    WriteFile {
        path: PathBuf,
        contents: String,
    },
    RemoveFile {
        path: PathBuf,
    },
    /// Write a running value to `/proc/sys` or `/sys`. Lost at reboot.
    WriteKernelParam {
        path: PathBuf,
        value: String,
    },
    /// Enable or disable a service at boot, and start or stop it now.
    SetService {
        service: Service,
        enabled: bool,
        running: bool,
    },
    /// Restart the zram swap device with its saved config, or turn it off.
    /// `device` is what that config creates, to tell whether a restart is
    /// needed and whether it worked.
    SetZram {
        device: Option<ZramDevice>,
    },
}

impl Op {
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            Op::WriteFile { path, .. }
            | Op::RemoveFile { path }
            | Op::WriteKernelParam { path, .. } => Some(path),
            Op::SetService { .. } | Op::SetZram { .. } => None,
        }
    }
}

/// The only programs the executor may run. A closed list on purpose: the
/// future root helper must not run arbitrary commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Program {
    Systemctl,
    Udevadm,
    // Reserved for non-systemd backends:
    RcService,
    RcUpdate,
    Sv,
    Dinitctl,
}

impl Program {
    pub fn binary(self) -> &'static str {
        match self {
            Program::Systemctl => "systemctl",
            Program::Udevadm => "udevadm",
            Program::RcService => "rc-service",
            Program::RcUpdate => "rc-update",
            Program::Sv => "sv",
            Program::Dinitctl => "dinitctl",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_normalized() {
        let kind = Kind::Size {
            min_mib: 64,
            max_mib: 1024 * 1024,
        };
        let parse = |raw| kind.parse(raw).map(|value| value.to_string());
        for (raw, expected) in [
            ("8G", "8G"),
            ("8 gib", "8G"),
            ("8192M", "8G"),
            ("1.5g", "1536M"),
            ("1T", "1024G"),
            ("0", "off"),
            ("OFF", "off"),
        ] {
            assert_eq!(parse(raw).as_deref(), Ok(expected), "{raw}");
        }
        for raw in [
            "", "8192", "G", "8X", "-1G", "1.2.3G", "1M", "2T", "0.0001M",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
    }
}
