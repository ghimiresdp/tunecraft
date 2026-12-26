//! zram: compressed swap in memory, set up through systemd's zram-generator.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::Module;
use crate::about::{self, ZramProvider, parse_swaps};
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::{
    Intent, Kind, Recommendation, SettingSpec, SettingState, Support, Value, format_size,
    parse_size,
};
use crate::platform::InitSystem;
use crate::state::State;
use crate::zram::{self, Config, DROP_IN, Entry, SWAP_DEVICE};

pub struct Zram;

const SIZE: &str = "zram.size";
const ALGORITHM: &str = "zram.algorithm";
const PRIORITY: &str = "zram.priority";

const SPECS: &[SettingSpec] = &[
    SettingSpec {
        key: SIZE,
        title: "Size",
        help: "How much data can be swapped to zram, before compression. It uses memory only \
               for what is swapped, usually a third to a half of it. `off` removes the device.",
        kind: Kind::Size {
            min_mib: 64,
            max_mib: 1024 * 1024,
        },
    },
    SettingSpec {
        key: ALGORITHM,
        title: "Compression",
        help: "lz4 and lzo-rle are the fastest; zstd fits more into the same memory but uses \
               more CPU. If zram is off and has no size here, setting this turns it on.",
        kind: Kind::Choice {
            options: &["lzo-rle", "lzo", "lz4", "lz4hc", "zstd", "deflate", "842"],
        },
    },
    SettingSpec {
        key: PRIORITY,
        title: "Swap priority",
        help: "Swap with a higher priority is used first. Keep zram above any swap on a disk, \
               which is much slower. If zram is off and has no size here, setting this turns \
               it on.",
        kind: Kind::Int { min: 0, max: 32767 },
    },
];

impl Module for Zram {
    fn id(&self) -> &'static str {
        "zram"
    }

    fn title(&self) -> &'static str {
        "zram"
    }

    fn specs(&self) -> &'static [SettingSpec] {
        SPECS
    }

    fn detect(&self, ctx: &Ctx) -> Support {
        let providers = about::zram_providers(ctx);
        if !providers.contains(&ZramProvider::ZramGenerator) {
            return if let Some(other) = providers.first() {
                Support::ManagedElsewhere(other.to_string())
            } else if ctx.platform().init != InitSystem::Systemd {
                Support::Unsupported("zram is set up through systemd's zram-generator".into())
            } else {
                Support::NeedsPackage(generator_package(ctx).into())
            };
        }
        match Config::read(ctx) {
            Err(err) => Support::Unsupported(err.to_string()),
            Ok(config) if config.kernel == Some(false) => {
                Support::Unsupported("systemd.zram=0 on the kernel command line".into())
            }
            Ok(config) if !config.is_swap() => {
                Support::Unsupported("zram0 is configured as a file system, not swap".into())
            }
            Ok(_) => Support::Supported,
        }
    }

    fn read(&self, ctx: &Ctx, state: &State) -> Result<Vec<SettingState>> {
        let live = zram::live(ctx)?;
        // Other tools have their own config files, which we do not read.
        let config = if about::zram_providers(ctx).contains(&ZramProvider::ZramGenerator) {
            Config::read(ctx)?
        } else {
            Config::default()
        };
        let saved = config.device(ctx)?;

        let size = {
            let entry = config.size_entry().map(|(_, entry)| entry);
            Reading {
                current: Some(size_value(live.as_ref().map_or(Some(0), |d| d.size_mib))),
                persisted: config.section.is_some().then(|| match (&saved, entry) {
                    (None, _) => size_value(Some(0)),
                    (Some(device), entry) => match (device.size_mib, entry) {
                        (None, Some(entry)) => Value::Str(entry.value.clone()),
                        (size, _) => size_value(size),
                    },
                }),
                source: entry.map(|e| &e.source).or(config.section.as_ref()),
                default: zram::default_size_mib(ctx)?.map(|mib| size_value(Some(mib))),
                recommended: recommend_size(ctx, live.as_ref().and_then(|d| d.size_mib))?,
                winner: config.size_entry(),
            }
        };
        let algorithm = {
            let entry = config.get("compression-algorithm");
            Reading {
                current: live
                    .as_ref()
                    .and_then(|d| d.algorithm.clone())
                    .map(Value::Str),
                persisted: config.algorithm().map(|a| Value::Str(a.to_owned())),
                source: entry.map(|e| &e.source),
                // The kernel's own default, which is set when it is built.
                default: None,
                recommended: None,
                winner: entry.map(|e| ("compression-algorithm", e)),
            }
        };
        let priority = {
            let entry = config.get("swap-priority");
            let current = live.as_ref().and_then(|d| d.priority);
            Reading {
                current: current.map(Value::Int),
                persisted: entry.and_then(|e| e.value.parse().ok()).map(Value::Int),
                source: entry.map(|e| &e.source),
                default: Some(Value::Int(zram::DEFAULT_PRIORITY)),
                recommended: recommend_priority(ctx, current)?,
                winner: entry.map(|e| ("swap-priority", e)),
            }
        };
        Ok(vec![
            size.state(SIZE, state),
            algorithm.state(ALGORITHM, state),
            priority.state(PRIORITY, state),
        ])
    }

    fn intents(&self, _ctx: &Ctx, managed: &BTreeMap<String, Value>) -> Result<Vec<Intent>> {
        let mut size_mib = None;
        let mut algorithm = None;
        let mut priority = None;
        for (key, value) in managed {
            let spec = SPECS
                .iter()
                .find(|spec| spec.key == key)
                .ok_or_else(|| Error::UnknownSetting(key.clone()))?;
            // These end up in a config file, so do not trust a state file that
            // was edited or copied from elsewhere.
            let invalid = |reason| Error::InvalidValue {
                key: key.clone(),
                reason,
            };
            spec.kind.check(value).map_err(invalid)?;
            match (spec.key, value) {
                (SIZE, Value::Str(size)) => size_mib = Some(parse_size(size).map_err(invalid)?),
                (ALGORITHM, Value::Str(name)) => algorithm = Some(name.clone()),
                (PRIORITY, Value::Int(number)) => priority = Some(*number),
                _ => return Err(Error::UnknownSetting(key.clone())),
            }
        }
        Ok(vec![Intent::Zram {
            size_mib,
            algorithm,
            priority,
        }])
    }
}

/// What was found out about one setting, before comparing it to the state.
struct Reading<'a> {
    current: Option<Value>,
    persisted: Option<Value>,
    source: Option<&'a PathBuf>,
    default: Option<Value>,
    recommended: Option<Recommendation>,
    /// The option that decides the saved value.
    winner: Option<(&'static str, &'a Entry)>,
}

impl Reading<'_> {
    fn state(self, key: &str, state: &State) -> SettingState {
        let wanted = state.get(key);
        let mut conflicts = Vec::new();
        if let Some(wanted) = wanted {
            match self.winner {
                Some((option, entry)) if entry.source != Path::new(DROP_IN) => {
                    let (file, value) = (entry.source.display(), &entry.value);
                    conflicts.push(match option {
                        "zram-fraction" | "max-zram-size" => format!(
                            "{file} sets the obsolete {option} = {value}, which overrides zram-size"
                        ),
                        _ => format!(
                            "{file} sets {option} = {value} and is read after Tunecraft's file, so it wins"
                        ),
                    });
                }
                // Without a device there is no running value to compare.
                _ if self.current.as_ref().is_some_and(|now| now != wanted) => {
                    conflicts.push(format!(
                        "running value is not the managed value {wanted}; `sudo tune apply` or a reboot applies it"
                    ));
                }
                _ => {}
            }
        }
        SettingState {
            key: key.to_owned(),
            current: self.current,
            persisted: self.persisted,
            persisted_source: self.source.cloned(),
            default: self.default,
            recommended: self.recommended,
            managed: wanted.is_some(),
            conflicts,
        }
    }
}

fn size_value(mib: Option<u64>) -> Value {
    Value::Str(mib.map_or_else(|| "?".into(), format_size))
}

/// The package with zram-generator. Debian and Ubuntu use their own name.
fn generator_package(ctx: &Ctx) -> &'static str {
    let os = &ctx.platform().os;
    let debian = |id: &str| id == "debian" || id == "ubuntu";
    if debian(&os.id) || os.id_like.iter().any(|id| debian(id)) {
        "systemd-zram-generator"
    } else {
        "zram-generator"
    }
}

/// Only for clear cases: no swap at all, or a device so large that a full one
/// would not fit in memory. In between, the size is a matter of taste.
fn recommend_size(ctx: &Ctx, live_mib: Option<u64>) -> Result<Option<Recommendation>> {
    let Some(ram) = zram::ram_mib(ctx)? else {
        return Ok(None);
    };
    let has_swap = !parse_swaps(&ctx.read("/proc/swaps")?.unwrap_or_default()).is_empty();
    // Whole steps of 256 MiB, since MemTotal is never a round number.
    let step = |mib: u64| (mib / 256 * 256).max(256);
    let (mib, reason) = match live_mib {
        None if !has_swap => (
            step(ram.min(8192)),
            "this machine has no swap; Fedora's default is as much zram as memory, up to 8G",
        ),
        Some(live) if live > 2 * ram => (
            step(ram),
            "data compresses to about half its size, so more than twice the memory would not fit",
        ),
        _ => return Ok(None),
    };
    Ok(Some(Recommendation {
        value: Value::Str(format_size(mib)),
        reason: reason.to_owned(),
    }))
}

fn recommend_priority(ctx: &Ctx, current: Option<i64>) -> Result<Option<Recommendation>> {
    let swaps = parse_swaps(&ctx.read("/proc/swaps")?.unwrap_or_default());
    let other = swaps
        .iter()
        .filter(|swap| swap.device != SWAP_DEVICE && !swap.is_zram())
        .filter_map(|swap| Some((swap.priority?, &swap.device)))
        .max();
    let (Some(current), Some((highest, device))) = (current, other) else {
        return Ok(None);
    };
    if current > highest || highest >= 32767 {
        return Ok(None);
    }
    Ok(Some(Recommendation {
        value: Value::Int(zram::DEFAULT_PRIORITY.max(highest + 1)),
        reason: format!("{device} has priority {highest}, so it is used before or along with zram"),
    }))
}
