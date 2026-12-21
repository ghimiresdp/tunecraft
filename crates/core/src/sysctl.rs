//! Reading sysctl config files. Shared by backends: systemd-sysctl and
//! procps `sysctl --system` (used by OpenRC and others) read the same format
//! from the same folders, so only the folder list differs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ctx::Ctx;
use crate::error::Result;

/// `vm.swappiness` -> `/proc/sys/vm/swappiness`.
pub fn proc_path(key: &str) -> PathBuf {
    PathBuf::from("/proc/sys").join(key.replace('.', "/"))
}

/// Config files may write `vm/swappiness` and prefix a key with `-` to ignore
/// errors; both mean `vm.swappiness`.
///
/// Note: this does not handle dots inside names (like VLAN interface names in
/// `net.ipv4.conf.eth0/100.rp_filter`); none of the current modules need it.
pub fn normalize_key(raw: &str) -> String {
    raw.trim().trim_start_matches('-').replace('/', ".")
}

pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            Some((normalize_key(key), value.trim().to_owned()))
        })
        .collect()
}

/// All `*.conf` files in the given folders, sorted by file name. A name found
/// in an earlier folder hides the same name in later folders.
pub fn config_d_sources(ctx: &Ctx, dirs: &[&str]) -> Result<Vec<PathBuf>> {
    let mut by_name: BTreeMap<String, PathBuf> = BTreeMap::new();
    for dir in dirs {
        for name in ctx.read_dir_names(dir)? {
            if name.ends_with(".conf") {
                by_name
                    .entry(name.clone())
                    .or_insert_with(|| Path::new(dir).join(&name));
            }
        }
    }
    Ok(by_name.into_values().collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Persisted {
    pub value: String,
    pub source: PathBuf,
}

/// The value each key will have after boot, and which file sets it.
pub fn persisted(ctx: &Ctx, sources: &[PathBuf]) -> Result<BTreeMap<String, Persisted>> {
    let mut values = BTreeMap::new();
    for source in sources {
        let Some(text) = ctx.read(source)? else {
            continue;
        };
        for (key, value) in parse(&text) {
            values.insert(
                key,
                Persisted {
                    value,
                    source: source.clone(),
                },
            );
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_comments_and_prefixes() {
        let text = "# comment\n; also comment\n\nvm.swappiness=10\n-vm/dirty_ratio = 15 \n";
        assert_eq!(
            parse(text),
            vec![
                ("vm.swappiness".into(), "10".into()),
                ("vm.dirty_ratio".into(), "15".into()),
            ]
        );
    }

    #[test]
    fn proc_path_maps_dots() {
        assert_eq!(
            proc_path("vm.page-cluster"),
            PathBuf::from("/proc/sys/vm/page-cluster")
        );
    }
}
