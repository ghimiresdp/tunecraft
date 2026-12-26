//! What Tunecraft knows about the system it runs on, and about itself.
//!
//! Gathered once through [`Ctx`], so it describes the `--root` folder when one
//! is given. [`About::sections`] gives the same labelled lines to every
//! frontend; the struct itself is what `--json` prints.

use std::fmt;
use std::path::PathBuf;

use serde::Serialize;

use crate::ctx::Ctx;
use crate::platform::{DeviceManager, InitSystem};
use crate::snapshot::SNAPSHOT_DIR;
use crate::state::STATE_FILE;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize)]
pub struct About {
    pub system: SystemInfo,
    pub tunecraft: TunecraftInfo,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemInfo {
    pub os: String,
    pub kernel: Option<String>,
    pub arch: Option<String>,
    pub init: InitSystem,
    pub device_manager: DeviceManager,
    pub memory_kib: Option<u64>,
    pub swaps: Vec<Swap>,
    /// Installed tools that set up zram swap. More than one can be installed;
    /// they may then fight over `/dev/zram0`.
    pub zram_providers: Vec<ZramProvider>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TunecraftInfo {
    pub version: &'static str,
    /// `None` when the init system has no backend: settings are read-only.
    pub backend: Option<&'static str>,
    /// The `--root` folder, when not working on `/`.
    pub root: Option<PathBuf>,
    /// System paths, inside `root` when there is one.
    pub state_file: &'static str,
    pub snapshot_dir: &'static str,
}

/// One line of `/proc/swaps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Swap {
    pub device: String,
    /// `partition` or `file`, as the kernel reports it.
    pub kind: String,
    pub size_kib: u64,
    pub used_kib: u64,
    pub priority: Option<i64>,
}

impl Swap {
    pub fn is_zram(&self) -> bool {
        self.device.starts_with("/dev/zram")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ZramProvider {
    /// systemd's zram-generator (Fedora, Arch, recent Ubuntu).
    ZramGenerator,
    /// Debian's zram-tools (`zramswap`).
    ZramTools,
    /// Ubuntu's older zram-config package.
    ZramConfig,
    SystemdSwap,
    /// Gentoo's zram-init.
    ZramInit,
    /// Void's zramen.
    Zramen,
}

impl fmt::Display for ZramProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ZramProvider::ZramGenerator => "zram-generator",
            ZramProvider::ZramTools => "zram-tools",
            ZramProvider::ZramConfig => "zram-config",
            ZramProvider::SystemdSwap => "systemd-swap",
            ZramProvider::ZramInit => "zram-init",
            ZramProvider::Zramen => "zramen",
        })
    }
}

/// A file each tool installs, checked in this order.
const ZRAM_PROVIDERS: &[(ZramProvider, &[&str])] = &[
    (
        ZramProvider::ZramGenerator,
        &[
            "/usr/lib/systemd/system-generators/zram-generator",
            "/lib/systemd/system-generators/zram-generator",
        ],
    ),
    (
        ZramProvider::ZramTools,
        &["/usr/sbin/zramswap", "/sbin/zramswap"],
    ),
    (
        ZramProvider::ZramConfig,
        &["/usr/bin/init-zram-swapping", "/bin/init-zram-swapping"],
    ),
    (
        ZramProvider::SystemdSwap,
        &["/usr/bin/systemd-swap", "/etc/systemd/swap.conf"],
    ),
    (
        ZramProvider::ZramInit,
        &["/usr/sbin/zram-init", "/sbin/zram-init"],
    ),
    (ZramProvider::Zramen, &["/usr/bin/zramen"]),
];

/// The installed tools that set up zram swap.
pub fn zram_providers(ctx: &Ctx) -> Vec<ZramProvider> {
    ZRAM_PROVIDERS
        .iter()
        .filter(|(_, paths)| paths.iter().any(|p| ctx.exists(p)))
        .map(|(provider, _)| *provider)
        .collect()
}

/// A titled group of `(label, value)` lines, ready to print.
pub struct Section {
    pub title: &'static str,
    pub fields: Vec<(&'static str, String)>,
}

impl About {
    /// Read everything. Missing files leave a field empty instead of failing,
    /// so this works on partial roots and restricted systems.
    pub fn gather(ctx: &Ctx) -> Self {
        let platform = ctx.platform();
        let read = |path: &str| ctx.read_trimmed(path).ok().flatten();

        // `kernel.arch` exists since Linux 6.1; the binary's own target is a
        // safe answer on the host, but says nothing about another root.
        let arch = read("/proc/sys/kernel/arch")
            .or_else(|| ctx.is_host().then(|| std::env::consts::ARCH.to_owned()));

        let system = SystemInfo {
            os: platform.os.pretty_name.clone(),
            kernel: read("/proc/sys/kernel/osrelease"),
            arch,
            init: platform.init,
            device_manager: platform.device_manager,
            memory_kib: read("/proc/meminfo").and_then(|text| meminfo_kib(&text, "MemTotal")),
            swaps: read("/proc/swaps").map_or_else(Vec::new, |text| parse_swaps(&text)),
            zram_providers: zram_providers(ctx),
        };

        let tunecraft = TunecraftInfo {
            version: VERSION,
            backend: ctx.backend().map(|b| b.name()).ok(),
            root: (!ctx.is_host()).then(|| ctx.sysroot().to_owned()),
            state_file: STATE_FILE,
            snapshot_dir: SNAPSHOT_DIR,
        };

        About { system, tunecraft }
    }

    pub fn sections(&self) -> [Section; 2] {
        let s = &self.system;
        let t = &self.tunecraft;
        let or_unknown = |v: &Option<String>| v.clone().unwrap_or_else(|| "unknown".into());

        let swap = if s.swaps.is_empty() {
            "none".into()
        } else {
            s.swaps
                .iter()
                .map(|sw| {
                    let kind = if sw.is_zram() { "zram" } else { &sw.kind };
                    format!("{} ({kind}, {})", sw.device, size(sw.size_kib))
                })
                .collect::<Vec<_>>()
                .join(", ")
        };

        let zram_on = s.swaps.iter().any(Swap::is_zram);
        let providers = s
            .zram_providers
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let zram = match (zram_on, providers.is_empty()) {
            (true, false) => providers,
            (true, true) => "unknown (zram swap is on, set up by no known tool)".into(),
            (false, false) => format!("{providers} (installed, no zram swap is on)"),
            (false, true) => "none".into(),
        };

        let mut tunecraft = vec![
            ("Version", t.version.to_owned()),
            (
                "Backend",
                t.backend
                    .unwrap_or("none: settings can be read but not changed")
                    .to_owned(),
            ),
        ];
        if let Some(root) = &t.root {
            tunecraft.push(("Root", root.display().to_string()));
        }
        tunecraft.push(("State file", t.state_file.to_owned()));
        tunecraft.push(("Snapshots", t.snapshot_dir.to_owned()));

        [
            Section {
                title: "System",
                fields: vec![
                    ("OS", s.os.clone()),
                    ("Kernel", or_unknown(&s.kernel)),
                    ("Architecture", or_unknown(&s.arch)),
                    ("Init system", s.init.to_string()),
                    ("Device manager", s.device_manager.to_string()),
                    (
                        "Memory",
                        s.memory_kib.map_or_else(|| "unknown".into(), size),
                    ),
                    ("Swap", swap),
                    ("zram provider", zram),
                ],
            },
            Section {
                title: "Tunecraft",
                fields: tunecraft,
            },
        ]
    }
}

/// A field of `/proc/meminfo`, such as `MemTotal`.
pub(crate) fn meminfo_kib(meminfo: &str, field: &str) -> Option<u64> {
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix(field)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

pub(crate) fn parse_swaps(text: &str) -> Vec<Swap> {
    text.lines()
        .skip(1) // Header.
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            Some(Swap {
                device: cols.next()?.to_owned(),
                kind: cols.next()?.to_owned(),
                size_kib: cols.next()?.parse().ok()?,
                used_kib: cols.next()?.parse().ok()?,
                priority: cols.next().and_then(|c| c.parse().ok()),
            })
        })
        .collect()
}

/// `33554428` KiB -> `32.0 GiB`.
pub fn size(kib: u64) -> String {
    const UNITS: &[&str] = &["KiB", "MiB", "GiB", "TiB"];
    let mut value = kib as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{kib} KiB")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_swaps() {
        let text = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n\
                    /dev/zram0                              partition\t8388604\t\t0\t\t100\n\
                    /swap.img                               file\t\t2097148\t\t0\t\t-2\n";
        let swaps = parse_swaps(text);
        assert_eq!(swaps.len(), 2);
        assert!(swaps[0].is_zram());
        assert_eq!(swaps[1].kind, "file");
        assert_eq!(swaps[1].size_kib, 2_097_148);
        assert_eq!(swaps[1].priority, Some(-2));
    }

    #[test]
    fn reads_meminfo_fields() {
        let text = "MemTotal:       32122204 kB\nMemFree:         7379748 kB\n";
        assert_eq!(meminfo_kib(text, "MemTotal"), Some(32_122_204));
        assert_eq!(meminfo_kib(text, "MemFree"), Some(7_379_748));
        assert_eq!(meminfo_kib(text, "Mem"), None);
    }

    #[test]
    fn formats_sizes() {
        assert_eq!(size(512), "512 KiB");
        assert_eq!(size(8_388_604), "8.0 GiB");
        assert_eq!(size(32_122_204), "30.6 GiB");
    }
}
