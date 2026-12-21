//! Virtual-memory sysctls: swappiness, cache pressure, dirty-page limits and
//! swap read-ahead.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::Module;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::{Intent, Kind, Recommendation, SettingSpec, SettingState, Support, Value};
use crate::state::State;
use crate::sysctl;

pub struct Memory;

const SPECS: &[SettingSpec] = &[
    SettingSpec {
        key: "memory.swappiness",
        title: "Swappiness",
        help: "How willing the kernel is to swap out program memory instead of dropping \
               file cache (0-200). Low values keep programs in RAM longer; high values \
               suit fast swap such as zram.",
        kind: Kind::Int { min: 0, max: 200 },
    },
    SettingSpec {
        key: "memory.vfs_cache_pressure",
        title: "VFS cache pressure",
        help: "How hard the kernel reclaims the cache of file and folder metadata. Below \
               100 keeps it longer (faster file browsing and builds); above 100 frees it \
               sooner.",
        kind: Kind::Int { min: 0, max: 1000 },
    },
    SettingSpec {
        key: "memory.dirty_background_ratio",
        title: "Background writeback threshold",
        help: "Percent of available memory that may hold unwritten (dirty) data before \
               the kernel starts writing it to disk in the background.",
        kind: Kind::Int { min: 0, max: 100 },
    },
    SettingSpec {
        key: "memory.dirty_ratio",
        title: "Dirty data limit",
        help: "Percent of available memory that may be dirty before programs that write \
               are made to wait. Lower gives smoother I/O and shorter stalls; higher gives \
               faster bursts of writes.",
        kind: Kind::Int { min: 0, max: 100 },
    },
    SettingSpec {
        key: "memory.page_cluster",
        title: "Swap read-ahead",
        help: "How many pages are read from swap at once, as a power of two (3 = 8 pages). \
               Use 0 with zram, where reading ahead brings no benefit.",
        kind: Kind::Int { min: 0, max: 10 },
    },
];

/// The sysctl behind each setting, and the kernel default.
fn sysctl_for(key: &str) -> Option<(&'static str, i64)> {
    Some(match key {
        "memory.swappiness" => ("vm.swappiness", 60),
        "memory.vfs_cache_pressure" => ("vm.vfs_cache_pressure", 100),
        "memory.dirty_background_ratio" => ("vm.dirty_background_ratio", 10),
        "memory.dirty_ratio" => ("vm.dirty_ratio", 20),
        "memory.page_cluster" => ("vm.page-cluster", 3),
        _ => return None,
    })
}

impl Module for Memory {
    fn id(&self) -> &'static str {
        "memory"
    }

    fn title(&self) -> &'static str {
        "Memory"
    }

    fn specs(&self) -> &'static [SettingSpec] {
        SPECS
    }

    fn detect(&self, ctx: &Ctx) -> Support {
        if ctx.exists("/proc/sys/vm") {
            Support::Supported
        } else {
            Support::Unsupported("/proc/sys/vm is missing".into())
        }
    }

    fn read(&self, ctx: &Ctx, state: &State) -> Result<Vec<SettingState>> {
        // Without a backend we cannot know which files are read at boot.
        let (persisted, own_file) = match ctx.backend() {
            Ok(backend) => (
                sysctl::persisted(ctx, &backend.sysctl_sources(ctx)?)?,
                Some(PathBuf::from(backend.sysctl_file())),
            ),
            Err(_) => (BTreeMap::new(), None),
        };
        let zram = zram_swap_active(ctx)?;

        SPECS
            .iter()
            .map(|spec| {
                let (name, default) = sysctl_for(spec.key).expect("every spec maps to a sysctl");
                let current = ctx
                    .read_trimmed(sysctl::proc_path(name))?
                    .and_then(|s| s.parse().ok())
                    .map(Value::Int);
                let saved = persisted.get(name);
                let wanted = state.get(spec.key);

                let mut conflicts = Vec::new();
                if let Some(wanted) = wanted {
                    if let Some(saved) = saved
                        && Some(&saved.source) != own_file.as_ref()
                    {
                        conflicts.push(format!(
                            "{} sets {name} = {} and is read after Tunecraft's file, so it wins at boot",
                            saved.source.display(),
                            saved.value
                        ));
                    }
                    if current.as_ref() != Some(wanted) {
                        conflicts.push(format!(
                            "running value is not the managed value {wanted}; something changed it after boot"
                        ));
                    }
                }

                Ok(SettingState {
                    key: spec.key.to_owned(),
                    current,
                    persisted: saved.and_then(|s| s.value.parse().ok()).map(Value::Int),
                    persisted_source: saved.map(|s| s.source.clone()),
                    default: Some(Value::Int(default)),
                    recommended: recommend(spec.key, zram),
                    managed: wanted.is_some(),
                    conflicts,
                })
            })
            .collect()
    }

    fn intents(&self, _ctx: &Ctx, managed: &BTreeMap<String, Value>) -> Result<Vec<Intent>> {
        managed
            .iter()
            .map(|(key, value)| {
                let (name, _) =
                    sysctl_for(key).ok_or_else(|| Error::UnknownSetting(key.clone()))?;
                Ok(Intent::Sysctl {
                    key: name.to_owned(),
                    value: value.to_string(),
                })
            })
            .collect()
    }
}

fn recommend(key: &str, zram: bool) -> Option<Recommendation> {
    let (value, reason) = match (key, zram) {
        ("memory.swappiness", true) => (
            180,
            "swap is on zram, which is far faster than a disk, so swapping earlier frees RAM cheaply",
        ),
        ("memory.page_cluster", true) => (
            0,
            "zram has no seek cost, so reading extra swap pages ahead only wastes memory",
        ),
        _ => return None,
    };
    Some(Recommendation {
        value: Value::Int(value),
        reason: reason.to_owned(),
    })
}

fn zram_swap_active(ctx: &Ctx) -> Result<bool> {
    Ok(ctx
        .read("/proc/swaps")?
        .is_some_and(|text| text.lines().skip(1).any(|l| l.starts_with("/dev/zram"))))
}
