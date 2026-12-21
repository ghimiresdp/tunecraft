//! Data types shared by modules, backends, the planner and frontends.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A setting value. Kept small on purpose; sizes and lists can come later.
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
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Str(s) => f.write_str(s),
        }
    }
}

/// The type and allowed range of a setting.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Int { min: i64, max: i64 },
    Bool,
    Choice { options: &'static [&'static str] },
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
            (kind, value) => Err(format!("{value} is not a valid {}", kind.name())),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Kind::Int { .. } => "number",
            Kind::Bool => "on/off value",
            Kind::Choice { .. } => "choice",
        }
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
    Run {
        program: Program,
        args: Vec<String>,
    },
}

impl Op {
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            Op::WriteFile { path, .. }
            | Op::RemoveFile { path }
            | Op::WriteKernelParam { path, .. } => Some(path),
            Op::Run { .. } => None,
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
