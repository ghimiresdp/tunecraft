//! fstrim: tells SSDs which blocks are free, on a schedule.

use std::collections::BTreeMap;

use super::Module;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::{
    Availability, Intent, Kind, Recommendation, Service, ServiceStatus, SettingSpec, SettingState,
    Support, Value,
};
use crate::state::State;

pub struct Fstrim;

const ENABLED: &str = "fstrim.enabled";

const SPECS: &[SettingSpec] = &[SettingSpec {
    key: ENABLED,
    title: "Periodic TRIM",
    help: "Tells SSDs and virtual disks which blocks are free, so they stay fast and wear \
           less. Runs fstrim on every mounted file system that supports it, normally once a \
           week. Deleted files can no longer be recovered after a run.",
    kind: Kind::Bool,
}];

impl Module for Fstrim {
    fn id(&self) -> &'static str {
        "fstrim"
    }

    fn title(&self) -> &'static str {
        "fstrim"
    }

    fn specs(&self) -> &'static [SettingSpec] {
        SPECS
    }

    fn detect(&self, ctx: &Ctx) -> Support {
        let Ok(backend) = ctx.backend() else {
            return Support::Unsupported("only systemd's fstrim.timer is supported so far".into());
        };
        // The timer has a condition that keeps it from running in one.
        if ctx.exists("/run/systemd/container") {
            return Support::Unsupported("in a container, TRIM is up to the host".into());
        }
        match backend.service(ctx, Service::Fstrim) {
            Err(err) => Support::Unsupported(err.to_string()),
            Ok(status) => match (status.availability, status.blocker()) {
                (Availability::Missing, _) => Support::NeedsPackage("util-linux".into()),
                (_, Some(why)) => Support::Unsupported(why),
                (_, None) => Support::Supported,
            },
        }
    }

    fn read(&self, ctx: &Ctx, state: &State) -> Result<Vec<SettingState>> {
        let status = match ctx.backend() {
            Ok(backend) => Some(backend.service(ctx, Service::Fstrim)?),
            Err(_) => None,
        };
        // A container sees the disks of its host.
        let disk = match self.detect(ctx) {
            Support::Supported => trim_disk(ctx)?,
            _ => None,
        };
        Ok(vec![setting(status, disk, state.get(ENABLED))])
    }

    fn intents(&self, _ctx: &Ctx, managed: &BTreeMap<String, Value>) -> Result<Vec<Intent>> {
        managed
            .iter()
            .map(|(key, value)| match (key.as_str(), value) {
                (ENABLED, Value::Bool(enabled)) => Ok(Intent::Service {
                    service: Service::Fstrim,
                    enabled: *enabled,
                }),
                // Only from a state file that was edited by hand.
                (ENABLED, _) => Err(Error::InvalidValue {
                    key: key.clone(),
                    reason: format!("{value} is not a valid {}", Kind::Bool.name()),
                }),
                _ => Err(Error::UnknownSetting(key.clone())),
            })
            .collect()
    }
}

fn setting(
    status: Option<ServiceStatus>,
    trim_disk: Option<String>,
    wanted: Option<&Value>,
) -> SettingState {
    // Without the timer there is nothing that could be on or off.
    let status = status.filter(|s| s.availability != Availability::Missing);
    let mut conflicts = Vec::new();
    if let (Some(status), Some(Value::Bool(wanted))) = (&status, wanted) {
        let name = status.name;
        let pick = |on: &'static str, off| if *wanted { on } else { off };
        if let Some(why) = status.blocker().filter(|_| *wanted) {
            conflicts.push(why);
        } else if status.enabled() != *wanted {
            conflicts.push(format!(
                "{name} is {}; `sudo tune apply` {} it",
                pick("disabled", "enabled"),
                pick("enables", "disables"),
            ));
        } else if status.running == Some(!wanted) {
            conflicts.push(format!(
                "{name} is {}; `sudo tune apply` {} it",
                pick("stopped until the next boot", "running until the next boot"),
                pick("starts", "stops"),
            ));
        }
    }
    SettingState {
        key: ENABLED.to_owned(),
        current: status.as_ref().and_then(|s| s.running).map(Value::Bool),
        persisted: status.as_ref().map(|s| Value::Bool(s.enabled())),
        persisted_source: status.and_then(|s| s.enabled_by),
        // Differs between distros: most turn it on, Arch does not.
        default: None,
        recommended: trim_disk.map(|disk| Recommendation {
            value: Value::Bool(true),
            reason: format!("{disk} supports TRIM"),
        }),
        managed: wanted.is_some(),
        conflicts,
    }
}

/// A disk that supports TRIM. Skips devices that live in memory or sit on top
/// of a disk.
fn trim_disk(ctx: &Ctx) -> Result<Option<String>> {
    const VIRTUAL: &[&str] = &["dm-", "loop", "md", "ram", "zram"];
    for name in ctx.read_dir_names("/sys/block")? {
        let limit = ctx.read_trimmed(format!("/sys/block/{name}/queue/discard_max_bytes"))?;
        if !VIRTUAL.iter().any(|prefix| name.starts_with(prefix))
            && limit.is_some_and(|bytes| bytes != "0")
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The end-to-end tests cannot cover this: a fake root has no running
    /// services.
    #[test]
    fn compares_what_runs_now_with_the_managed_value() {
        let read = |enabled: bool, running, wanted| {
            let status = ServiceStatus {
                name: "fstrim.timer",
                availability: Availability::Available,
                enabled_by: enabled.then(|| "/etc/fstrim.timer".into()),
                running: Some(running),
            };
            setting(Some(status), None, Some(&Value::Bool(wanted)))
        };
        for on in [true, false] {
            assert_eq!(read(on, on, on).current, Some(Value::Bool(on)));
            assert!(read(on, on, on).conflicts.is_empty());
            assert_eq!(read(on, !on, on).current, Some(Value::Bool(!on)));
        }
        let conflict =
            |enabled, running, wanted| read(enabled, running, wanted).conflicts.remove(0);
        assert!(conflict(true, false, true).contains("stopped until the next boot"));
        assert!(conflict(false, true, false).contains("running until the next boot"));
        assert!(conflict(false, false, true).contains("is disabled; `sudo tune apply` enables"));
        assert!(conflict(true, true, false).contains("is enabled; `sudo tune apply` disables"));
    }
}
