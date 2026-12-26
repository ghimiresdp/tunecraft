//! The zram swap device, and the zram-generator config that sets it up.
//!
//! zram-generator (systemd) reads one main config file plus drop-ins, and
//! creates `/dev/zram0` from the `[zram0]` section at boot. Tunecraft writes
//! only its own drop-in, so a config file written by hand stays as it is.
//! See zram-generator.conf(5).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::about::{self, parse_swaps};
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::format_size;

/// The drop-in Tunecraft owns. Drop-ins are read in the order of their names,
/// whatever folder they are in, and the last one wins.
pub const DROP_IN: &str = "/etc/systemd/zram-generator.conf.d/99-tunecraft.conf";

pub const SWAP_DEVICE: &str = "/dev/zram0";
const SYSFS: &str = "/sys/block/zram0";

/// Later folders win over earlier ones.
const CONFIG_DIRS: [&str; 4] = [
    "/usr/lib/systemd",
    "/usr/local/lib/systemd",
    "/etc/systemd",
    "/run/systemd",
];

pub const DEFAULT_PRIORITY: i64 = 100;

/// A zram swap device. `None` in a field means "not known", for example the
/// algorithm when the config leaves it to the kernel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZramDevice {
    pub size_mib: Option<u64>,
    pub algorithm: Option<String>,
    pub priority: Option<i64>,
}

impl fmt::Display for ZramDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.size_mib {
            Some(mib) => f.write_str(&format_size(mib))?,
            None => f.write_str("size from the config")?,
        }
        if let Some(algorithm) = &self.algorithm {
            write!(f, " {algorithm}")?;
        }
        if let Some(priority) = self.priority {
            write!(f, ", priority {priority}")?;
        }
        Ok(())
    }
}

/// How a device, or its absence, is called in plans and errors.
pub fn describe(device: &Option<ZramDevice>) -> String {
    device
        .as_ref()
        .map_or_else(|| "off".into(), ZramDevice::to_string)
}

/// The running device; `None` if there is none or it has no size yet.
pub fn live(ctx: &Ctx) -> Result<Option<ZramDevice>> {
    let bytes: u64 = ctx
        .read_trimmed(format!("{SYSFS}/disksize"))?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if bytes == 0 {
        return Ok(None);
    }
    let priority = parse_swaps(&ctx.read("/proc/swaps")?.unwrap_or_default())
        .into_iter()
        .find(|swap| swap.device == SWAP_DEVICE)
        .and_then(|swap| swap.priority);
    Ok(Some(ZramDevice {
        size_mib: Some(round_mib(bytes as f64 / MIB)),
        algorithm: algorithms(ctx)?
            .into_iter()
            .find_map(|a| Some(a.strip_prefix('[')?.strip_suffix(']')?.to_owned())),
        priority,
    }))
}

/// What the kernel lists as `lzo-rle [lz4] zstd`, brackets included.
fn algorithms(ctx: &Ctx) -> Result<Vec<String>> {
    Ok(ctx
        .read(format!("{SYSFS}/comp_algorithm"))?
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect())
}

/// Whether the running device is what is wanted. Fields that are not known in
/// `wanted` do not count.
pub fn matches(live: &Option<ZramDevice>, wanted: &Option<ZramDevice>) -> bool {
    fn same<T: PartialEq>(live: &Option<T>, wanted: &Option<T>) -> bool {
        wanted.is_none() || live == wanted
    }
    match (live, wanted) {
        (None, None) => true,
        (Some(live), Some(wanted)) => {
            same(&live.size_mib, &wanted.size_mib)
                && same(&live.algorithm, &wanted.algorithm)
                && same(&live.priority, &wanted.priority)
        }
        _ => false,
    }
}

/// Fail if the running device is not what is wanted. Needed because
/// zram-generator only logs a warning when the kernel refuses an algorithm.
pub fn verify(ctx: &Ctx, wanted: &Option<ZramDevice>) -> Result<()> {
    let live = live(ctx)?;
    if matches(&live, wanted) {
        return Ok(());
    }
    let mut why = format!(
        "zram0 is {} after the restart, not {}",
        describe(&live),
        describe(wanted)
    );
    if let (Some(live), Some(wanted)) = (&live, wanted)
        && wanted.algorithm.is_some()
        && live.algorithm != wanted.algorithm
    {
        let offered = algorithms(ctx)?.join(" ").replace(['[', ']'], "");
        why.push_str(&format!("; this kernel offers {offered}"));
    }
    Err(Error::Zram(why))
}

/// Why the device cannot be restarted now, if it cannot. Restarting moves
/// everything that is swapped to zram back into memory first.
pub fn restart_blocker(ctx: &Ctx) -> Result<Option<String>> {
    let used = parse_swaps(&ctx.read("/proc/swaps")?.unwrap_or_default())
        .into_iter()
        .find(|swap| swap.device == SWAP_DEVICE)
        .map_or(0, |swap| swap.used_kib);
    let meminfo = ctx.read("/proc/meminfo")?.unwrap_or_default();
    let Some(available) = about::meminfo_kib(&meminfo, "MemAvailable") else {
        return Ok(None);
    };
    // Leave a fifth free for the programs that keep running meanwhile.
    if used <= available / 5 * 4 {
        return Ok(None);
    }
    Ok(Some(format!(
        "{} is swapped to zram and would not fit in the {} of available memory",
        about::size(used),
        about::size(available)
    )))
}

/// Finish resetting the device after its unit was stopped. The unit does this
/// itself, but its write fails with "busy" when udev still has the device open
/// right after the swapoff, and `systemctl stop` does not report that. The
/// next start would then fail and leave the machine without swap.
pub fn finish_reset(ctx: &Ctx) -> Result<()> {
    const TRIES: u32 = 50;
    let reset = PathBuf::from(SYSFS).join("reset");
    for attempt in 1.. {
        if live(ctx)?.is_none() {
            return Ok(());
        }
        match std::fs::write(ctx.path(&reset), "1") {
            Ok(()) => {}
            Err(err) if attempt == TRIES => return Err(Error::io(reset, err)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
        if attempt > TRIES {
            break;
        }
    }
    Err(Error::Zram("zram0 could not be reset".into()))
}

/// An option of `[zram0]`, and the file it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub value: String,
    pub source: PathBuf,
}

/// The `[zram0]` section as zram-generator sees it, with every file merged.
#[derive(Debug, Default)]
pub struct Config {
    options: BTreeMap<String, Entry>,
    /// The last file with a `[zram0]` section. Even an empty section creates
    /// the device.
    pub section: Option<PathBuf>,
    /// `systemd.zram=` on the kernel command line, which beats every file.
    pub kernel: Option<bool>,
}

impl Config {
    pub fn read(ctx: &Ctx) -> Result<Self> {
        Self::merge(ctx, None)
    }

    /// The config as it will be once Tunecraft's drop-in has these contents.
    pub fn with_drop_in(ctx: &Ctx, contents: &str) -> Result<Self> {
        Self::merge(ctx, Some(contents))
    }

    fn merge(ctx: &Ctx, drop_in: Option<&str>) -> Result<Self> {
        let mut config = Config {
            kernel: kernel_option(&ctx.read("/proc/cmdline")?.unwrap_or_default()),
            ..Default::default()
        };
        for path in sources(ctx, drop_in.is_some())? {
            let text = match drop_in {
                Some(contents) if path == Path::new(DROP_IN) => contents.to_owned(),
                _ => ctx.read(&path)?.unwrap_or_default(),
            };
            config.add(&text, &path);
        }
        Ok(config)
    }

    fn add(&mut self, text: &str, source: &Path) {
        let mut inside = false;
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                inside = name.trim() == "zram0";
                if inside {
                    self.section = Some(source.to_owned());
                }
            } else if inside
                && !line.starts_with(['#', ';'])
                && let Some((key, value)) = line.split_once('=')
            {
                let key = match key.trim() {
                    "memory-limit" => "host-memory-limit", // Its old name.
                    key => key,
                };
                self.options.insert(
                    key.to_owned(),
                    Entry {
                        value: value.trim().to_owned(),
                        source: source.to_owned(),
                    },
                );
            }
        }
    }

    pub fn get(&self, option: &str) -> Option<&Entry> {
        self.options.get(option)
    }

    /// The option that decides the size. Two obsolete ones beat `zram-size`.
    pub fn size_entry(&self) -> Option<(&'static str, &Entry)> {
        ["zram-fraction", "max-zram-size", "zram-size"]
            .into_iter()
            .find_map(|option| Some((option, self.get(option)?)))
    }

    /// The main algorithm, without its parameters or any recompression ones.
    pub fn algorithm(&self) -> Option<&str> {
        let list = &self.get("compression-algorithm")?.value;
        let name = list.split_whitespace().next()?.split('(').next()?;
        (!name.is_empty()).then_some(name)
    }

    /// Whether the device becomes swap, not a file system.
    pub fn is_swap(&self) -> bool {
        self.get("mount-point").is_none() && self.get("fs-type").is_none_or(|e| e.value == "swap")
    }

    /// The device this config creates on this machine; `None` if none.
    pub fn device(&self, ctx: &Ctx) -> Result<Option<ZramDevice>> {
        if !self.kernel.unwrap_or(self.section.is_some()) {
            return Ok(None);
        }
        let ram = ram_mib(ctx)?;
        if let (Some(limit), Some(ram)) = (self.get("host-memory-limit"), ram)
            && limit.value.parse::<u64>().is_ok_and(|limit| limit < ram)
        {
            return Ok(None);
        }
        let size = self.size(ram);
        if size.is_some_and(|mib| mib * MIB < 1.0) {
            return Ok(None);
        }
        Ok(Some(ZramDevice {
            size_mib: size.map(round_mib),
            algorithm: self.algorithm().map(str::to_owned),
            priority: match self.get("swap-priority") {
                // With -1 the kernel picks a priority itself.
                Some(entry) => entry.value.parse().ok().filter(|p| *p >= 0),
                None => Some(DEFAULT_PRIORITY),
            },
        }))
    }

    /// In MiB; `None` if it cannot be worked out.
    fn size(&self, ram: Option<u64>) -> Option<f64> {
        let fraction = self.get("zram-fraction");
        let max = self.get("max-zram-size");
        if fraction.is_some() || max.is_some() {
            let fraction = fraction.map_or(Some(0.5), |e| e.value.parse().ok())?;
            let size = (fraction * ram? as f64).floor();
            return match max.map(|e| e.value.as_str()) {
                None | Some("none") => Some(size),
                Some(max) => Some(size.min(max.parse().ok()?)),
            };
        }
        match self.get("zram-size") {
            Some(entry) => eval(&entry.value, ram).filter(|size| *size >= 0.0),
            None => default_size(ram?),
        }
    }
}

/// zram-generator's own default, `min(ram / 2, 4096)`.
fn default_size(ram: u64) -> Option<f64> {
    Some((ram as f64 / 2.0).min(4096.0))
}

/// The size a device gets when no option sets one.
pub fn default_size_mib(ctx: &Ctx) -> Result<Option<u64>> {
    Ok(ram_mib(ctx)?.and_then(default_size).map(round_mib))
}

/// Config files in the order they are read: the main one, then the drop-ins.
fn sources(ctx: &Ctx, with_drop_in: bool) -> Result<Vec<PathBuf>> {
    let main = CONFIG_DIRS
        .iter()
        .rev()
        .map(|dir| PathBuf::from(dir).join("zram-generator.conf"))
        .find(|path| ctx.exists(path));

    let mut drop_ins: BTreeMap<String, PathBuf> = BTreeMap::new();
    for dir in CONFIG_DIRS {
        let dir = PathBuf::from(dir).join("zram-generator.conf.d");
        for name in ctx.read_dir_names(&dir)? {
            if name.ends_with(".conf") && !name.starts_with('.') {
                drop_ins.insert(name.clone(), dir.join(name));
            }
        }
    }
    if with_drop_in {
        let own = PathBuf::from(DROP_IN);
        let name = own.file_name().expect("the drop-in has a name");
        drop_ins.insert(name.to_string_lossy().into_owned(), own.clone());
    }
    Ok(main.into_iter().chain(drop_ins.into_values()).collect())
}

/// `systemd.zram`, `systemd.zram=1` or `systemd.zram=0`; the last one counts.
fn kernel_option(cmdline: &str) -> Option<bool> {
    cmdline
        .split_whitespace()
        .filter_map(|arg| match arg.strip_prefix("systemd.zram")? {
            "" | "=1" | "=yes" | "=true" | "=on" => Some(true),
            "=0" | "=no" | "=false" | "=off" => Some(false),
            _ => None,
        })
        .next_back()
}

const MIB: f64 = 1024.0 * 1024.0;

fn round_mib(mib: f64) -> u64 {
    mib.round() as u64
}

/// Total memory in whole MiB, rounded down like zram-generator does.
pub fn ram_mib(ctx: &Ctx) -> Result<Option<u64>> {
    let meminfo = ctx.read("/proc/meminfo")?.unwrap_or_default();
    Ok(about::meminfo_kib(&meminfo, "MemTotal").map(|kib| kib / 1024))
}

/// Work out a size like `min(ram / 2, 4096)`. zram-generator accepts more
/// than this (variables set by a program, logarithms, SI suffixes); the result
/// is `None` for those, and callers show the expression instead.
fn eval(text: &str, ram: Option<u64>) -> Option<f64> {
    let mut parser = Parser { rest: text, ram };
    let value = parser.sum()?;
    (parser.rest.trim().is_empty() && value.is_finite()).then_some(value)
}

struct Parser<'a> {
    rest: &'a str,
    ram: Option<u64>,
}

impl Parser<'_> {
    /// Take the next character if it is one of these.
    fn take(&mut self, chars: &[char]) -> Option<char> {
        self.rest = self.rest.trim_start();
        let next = self.rest.chars().next().filter(|c| chars.contains(c))?;
        self.rest = &self.rest[next.len_utf8()..];
        Some(next)
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> &str {
        self.rest = self.rest.trim_start();
        let end = self.rest.find(|c| !keep(c)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        word
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(op) = self.take(&['+', '-']) {
            let right = self.product()?;
            value = if op == '+' {
                value + right
            } else {
                value - right
            };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.atom()?;
        while let Some(op) = self.take(&['*', '/', '%']) {
            let right = self.atom()?;
            value = match op {
                '*' => value * right,
                '/' => value / right,
                _ => value % right,
            };
        }
        Some(value)
    }

    fn atom(&mut self) -> Option<f64> {
        if self.take(&['(']).is_some() {
            let value = self.sum()?;
            self.take(&[')'])?;
            return Some(value);
        }
        let word = self.take_while(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
        if word.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return word.parse().ok();
        }
        if word == "ram" {
            return self.ram.map(|mib| mib as f64);
        }
        let pick = match word {
            "min" => f64::min,
            "max" => f64::max,
            _ => return None,
        };
        self.take(&['('])?;
        let mut value = self.sum()?;
        while self.take(&[',']).is_some() {
            value = pick(value, self.sum()?);
        }
        self.take(&[')'])?;
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works_out_size_expressions() {
        let eval = |text| eval(text, Some(16_000));
        assert_eq!(eval("8192"), Some(8192.0));
        assert_eq!(eval("ram / 2"), Some(8000.0));
        assert_eq!(eval("min(ram, 8192)"), Some(8192.0));
        assert_eq!(eval("ram * 0.25 + 96"), Some(4096.0));
        // The example in zram-generator.conf(5).
        assert_eq!(
            eval("min(min(ram, 4096) + max(ram - 4096, 0) / 2, 32 * 1024)"),
            Some(10_048.0)
        );
        // Not understood, so shown as written instead of guessed.
        for text in ["", "swap / 2", "log(ram)", "4K", "(ram", "ram 2", "1 / 0"] {
            assert_eq!(eval(text), None, "{text}");
        }
        assert_eq!(super::eval("ram / 2", None), None);
    }

    #[test]
    fn reads_the_kernel_option() {
        assert_eq!(kernel_option("quiet splash"), None);
        assert_eq!(kernel_option("quiet systemd.zram"), Some(true));
        assert_eq!(kernel_option("systemd.zram=1 systemd.zram=0"), Some(false));
        assert_eq!(kernel_option("systemd.zramx=0"), None);
    }

    #[test]
    fn merges_files_and_reads_only_the_first_device() {
        let mut config = Config::default();
        config.add(
            "set!x = echo 1\n[zram0]\n# zram-size = 1\nzram-size=ram\ncompression-algorithm = zstd(level=3) lz4\n\n[zram1]\nswap-priority = 7\n",
            "/a".as_ref(),
        );
        config.add("[zram0]\nzram-size = 2048\n", "/b".as_ref());
        assert_eq!(config.section, Some("/b".into()));
        assert_eq!(config.size_entry().unwrap().1.value, "2048");
        assert_eq!(config.algorithm(), Some("zstd"));
        assert_eq!(config.get("swap-priority"), None);
        assert!(config.is_swap());

        config.add("[zram0]\nzram-fraction = 0.5\n", "/c".as_ref());
        assert_eq!(config.size_entry().unwrap().0, "zram-fraction");
        assert_eq!(config.size(Some(1001)), Some(500.0));
    }
}
