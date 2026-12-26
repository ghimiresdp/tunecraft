//! End-to-end tests of the zram module against fake roots.

mod common;

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use common::{plan_set, sandbox};
use tunecraft_core::{
    Error,
    ctx::Ctx,
    executor::{self, RecordingRunner, Runner},
    model::{Op, Program, SettingState, Support, Value},
    modules::Registry,
    platform, snapshot,
    state::{STATE_FILE, State},
    zram::{self, Config, DROP_IN, ZramDevice},
};

const VENDOR: &str = "/usr/lib/systemd/zram-generator.conf";

/// Acts like systemd, zram-generator and the kernel: stopping the unit removes
/// the device, starting the swap creates it from the config on disk.
struct FakeSystemd<'a> {
    ctx: &'a Ctx,
    calls: RefCell<Vec<String>>,
    /// Like the kernel, which keeps its default for an unknown algorithm.
    algorithms: &'static [&'static str],
}

impl<'a> FakeSystemd<'a> {
    fn new(ctx: &'a Ctx) -> Self {
        Self {
            ctx,
            calls: RefCell::default(),
            algorithms: &["lzo-rle", "lz4", "zstd"],
        }
    }

    fn device(&self, bytes: u64, algorithm: &str, swap: Option<i64>) {
        let list: Vec<String> = self
            .algorithms
            .iter()
            .map(|a| {
                if *a == algorithm {
                    format!("[{a}]")
                } else {
                    (*a).to_owned()
                }
            })
            .collect();
        write(self.ctx, "/sys/block/zram0/disksize", &bytes.to_string());
        write(self.ctx, "/sys/block/zram0/comp_algorithm", &list.join(" "));
        swaps(
            self.ctx,
            &swap
                .map(|priority| format!("/dev/zram0 partition {} 0 {priority}\n", bytes / 1024 - 4))
                .unwrap_or_default(),
        );
    }
}

impl Runner for FakeSystemd<'_> {
    fn run(&self, program: Program, args: &[String]) -> tunecraft_core::Result<()> {
        self.calls
            .borrow_mut()
            .push(format!("{} {}", program.binary(), args.join(" ")));
        match args[0].as_str() {
            "stop" => self.device(0, "lzo-rle", None),
            "start" => {
                let device = Config::read(self.ctx)?.device(self.ctx)?.unwrap();
                let algorithm = device
                    .algorithm
                    .filter(|a| self.algorithms.contains(&a.as_str()))
                    .unwrap_or("lzo-rle".into());
                self.device(
                    device.size_mib.unwrap() * 1024 * 1024,
                    &algorithm,
                    device.priority,
                );
            }
            _ => {}
        }
        Ok(())
    }
}

fn write(ctx: &Ctx, path: &str, contents: &str) {
    let path = ctx.path(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn swaps(ctx: &Ctx, lines: &str) {
    write(
        ctx,
        "/proc/swaps",
        &format!("Filename Type Size Used Priority\n{lines}"),
    );
}

fn read_setting(ctx: &Ctx, key: &str) -> SettingState {
    let state = State::load(ctx).unwrap();
    let registry = Registry::builtin();
    let module = registry.module("zram").unwrap();
    let mut settings = module.read(ctx, &state).unwrap();
    settings.remove(settings.iter().position(|s| s.key == key).unwrap())
}

fn detect(ctx: &Ctx) -> Support {
    Registry::builtin().module("zram").unwrap().detect(ctx)
}

fn text(value: &str) -> Option<Value> {
    Some(Value::Str(value.into()))
}

fn device(size_mib: u64, algorithm: &str, priority: i64) -> Option<ZramDevice> {
    Some(ZramDevice {
        size_mib: Some(size_mib),
        algorithm: Some(algorithm.into()),
        priority: Some(priority),
    })
}

fn restarts_zram(op: &Op) -> bool {
    matches!(op, Op::SetZram { .. })
}

#[test]
fn reads_the_running_device_and_the_vendor_config() {
    let (_dir, ctx) = sandbox("fedora-zram");
    assert_eq!(detect(&ctx), Support::Supported);

    let size = read_setting(&ctx, "zram.size");
    assert_eq!(size.current, text("8G"));
    assert_eq!(size.persisted, text("8G"), "min(ram, 8192) is worked out");
    assert_eq!(size.persisted_source, Some(PathBuf::from(VENDOR)));
    assert_eq!(size.default, text("4G"));
    assert!(size.recommended.is_none());

    let algorithm = read_setting(&ctx, "zram.algorithm");
    assert_eq!(algorithm.current, text("lzo-rle"));
    assert_eq!(algorithm.persisted, None);

    let priority = read_setting(&ctx, "zram.priority");
    assert_eq!(priority.current, Some(Value::Int(100)));
    assert!(priority.recommended.is_none());
}

#[test]
fn plan_writes_a_drop_in_and_restarts_the_device() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let plan = plan_set(&ctx, &["zram.size=4096M", "zram.algorithm=zstd"]);
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);
    assert_eq!(
        plan.ops,
        vec![
            Op::WriteFile {
                path: DROP_IN.into(),
                contents: format!(
                    "{}\n[zram0]\nzram-size = 4096\ncompression-algorithm = zstd\n",
                    platform::MANAGED_HEADER
                ),
            },
            Op::SetZram {
                device: device(4096, "zstd", 100),
            },
            Op::WriteFile {
                path: STATE_FILE.into(),
                contents: "[settings]\n\"zram.algorithm\" = \"zstd\"\n\"zram.size\" = \"4G\"\n"
                    .into(),
            },
        ]
    );
    for op in &plan.ops {
        executor::validate(op).unwrap();
    }
}

#[test]
fn apply_is_idempotent_and_revert_restores_the_device() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let systemd = FakeSystemd::new(&ctx);
    let before = zram::live(&ctx).unwrap();
    assert_eq!(before, device(8192, "lzo-rle", 100));

    let plan = plan_set(&ctx, &["zram.size=4G", "zram.priority=200"]);
    let snap = executor::apply(&ctx, &plan, &systemd).unwrap().unwrap();
    assert_eq!(
        systemd.calls.take(),
        [
            "systemctl stop systemd-zram-setup@zram0.service",
            "systemctl daemon-reload",
            "systemctl reset-failed systemd-zram-setup@zram0.service dev-zram0.swap",
            "systemctl start dev-zram0.swap",
        ]
    );
    assert_eq!(zram::live(&ctx).unwrap(), device(4096, "lzo-rle", 200));
    let size = read_setting(&ctx, "zram.size");
    assert_eq!(size.persisted_source, Some(PathBuf::from(DROP_IN)));
    assert!(size.managed && size.conflicts.is_empty(), "{size:?}");

    assert!(plan_set(&ctx, &[]).is_empty());
    let other = plan_set(&ctx, &["memory.swappiness=180"]);
    assert!(!other.ops.iter().any(restarts_zram), "{:?}", other.ops);

    snapshot::revert(&ctx, &snap.id, &systemd).unwrap().unwrap();
    assert_eq!(zram::live(&ctx).unwrap(), before);
    assert!(!ctx.exists(DROP_IN));
    assert!(
        snapshot::revert(&ctx, &snap.id, &systemd)
            .unwrap()
            .is_none()
    );

    // The revert can be undone too.
    let undo = snapshot::list(&ctx).unwrap().pop().unwrap();
    snapshot::revert(&ctx, &undo.id, &systemd).unwrap().unwrap();
    assert_eq!(zram::live(&ctx).unwrap(), device(4096, "lzo-rle", 200));
}

#[test]
fn turns_zram_off_and_on_again() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let systemd = FakeSystemd::new(&ctx);

    executor::apply(&ctx, &plan_set(&ctx, &["zram.size=off"]), &systemd).unwrap();
    assert_eq!(
        systemd.calls.take(),
        [
            "systemctl stop systemd-zram-setup@zram0.service",
            "systemctl daemon-reload",
        ]
    );
    assert_eq!(zram::live(&ctx).unwrap(), None);
    let size = read_setting(&ctx, "zram.size");
    assert_eq!((size.current, size.persisted), (text("off"), text("off")));
    assert!(size.conflicts.is_empty(), "{:?}", size.conflicts);
    assert!(plan_set(&ctx, &[]).is_empty());

    executor::apply(&ctx, &plan_set(&ctx, &["zram.size=2G"]), &systemd).unwrap();
    assert_eq!(zram::live(&ctx).unwrap(), device(2048, "lzo-rle", 100));
}

#[test]
fn rolls_back_when_the_kernel_refuses_the_algorithm() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let mut systemd = FakeSystemd::new(&ctx);
    systemd.algorithms = &["lzo-rle", "lz4"];

    let plan = plan_set(&ctx, &["zram.algorithm=zstd"]);
    let err = executor::apply(&ctx, &plan, &systemd).unwrap_err();
    assert!(matches!(err, Error::RolledBack { .. }), "{err}");
    assert!(
        err.to_string().contains("this kernel offers lzo-rle lz4"),
        "{err}"
    );
    assert_eq!(zram::live(&ctx).unwrap(), device(8192, "lzo-rle", 100));
    assert!(!ctx.exists(DROP_IN) && !ctx.exists(STATE_FILE));
}

#[test]
fn a_full_zram_is_not_restarted() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let systemd = FakeSystemd::new(&ctx);
    let first = executor::apply(&ctx, &plan_set(&ctx, &["zram.size=12G"]), &systemd)
        .unwrap()
        .unwrap();
    // 9 GiB in zram, 10 GiB available: too tight.
    swaps(&ctx, "/dev/zram0 partition 12582908 9437184 100\n");

    let plan = plan_set(&ctx, &["zram.size=4G"]);
    assert!(!plan.ops.iter().any(restarts_zram), "{:?}", plan.ops);
    assert!(plan.notes[0].contains("9.0 GiB"), "{:?}", plan.notes);
    systemd.calls.take();
    executor::apply(&ctx, &plan, &systemd).unwrap();
    assert!(systemd.calls.take().is_empty());

    // Saved for the next boot, and reported until then.
    let size = read_setting(&ctx, "zram.size");
    assert_eq!((size.current, size.persisted), (text("12G"), text("4G")));
    assert!(size.conflicts[0].contains("reboot"), "{:?}", size.conflicts);

    // Other settings can still be changed, and a revert that would have to
    // restart zram changes nothing.
    assert!(!plan_set(&ctx, &["memory.swappiness=180"]).is_empty());
    let err = snapshot::revert(&ctx, &first.id, &systemd).unwrap_err();
    assert!(matches!(err, Error::Zram(_)), "{err}");
    assert_eq!(read_setting(&ctx, "zram.size").persisted, text("4G"));
}

#[test]
fn keeps_a_hand_written_config_and_reports_what_overrides_it() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let own = "[zram0]\nzram-size = 6144\ncompression-algorithm = lz4\n";
    write(&ctx, "/etc/systemd/zram-generator.conf", own);
    let size = read_setting(&ctx, "zram.size");
    assert_eq!(size.persisted, text("6G"), "/etc hides /usr/lib");

    let systemd = FakeSystemd::new(&ctx);
    executor::apply(&ctx, &plan_set(&ctx, &["zram.size=4G"]), &systemd).unwrap();
    // Only the size changed; the rest still comes from the file.
    assert_eq!(zram::live(&ctx).unwrap(), device(4096, "lz4", 100));
    assert_eq!(
        ctx.read("/etc/systemd/zram-generator.conf")
            .unwrap()
            .as_deref(),
        Some(own)
    );

    let later = "/etc/systemd/zram-generator.conf.d/99-zz-local.conf";
    write(&ctx, later, "[zram0]\nzram-size = 4096\n");
    let conflicts = read_setting(&ctx, "zram.size").conflicts;
    assert!(conflicts[0].contains("99-zz-local.conf"), "{conflicts:?}");
    // It cannot win, so do not restart zram for it again and again.
    executor::apply(&ctx, &plan_set(&ctx, &["zram.size=3G"]), &systemd).unwrap();
    assert!(plan_set(&ctx, &[]).is_empty());

    write(&ctx, later, "[zram0]\nzram-fraction = 0.25\n");
    let size = read_setting(&ctx, "zram.size");
    assert_eq!(size.persisted, text("3971M"));
    assert!(
        size.conflicts[0].contains("obsolete zram-fraction"),
        "{:?}",
        size.conflicts
    );
}

#[test]
fn shows_a_size_it_cannot_work_out_as_written() {
    let (_dir, ctx) = sandbox("fedora-zram");
    write(&ctx, VENDOR, "[zram0]\nzram-size = log(ram) * 512\n");
    assert_eq!(
        read_setting(&ctx, "zram.size").persisted,
        text("log(ram) * 512")
    );
    // Without a size of our own, the result cannot be checked, but works.
    let plan = plan_set(&ctx, &["zram.priority=5"]);
    let unknown = ZramDevice {
        priority: Some(5),
        ..Default::default()
    };
    assert!(plan.ops.contains(&Op::SetZram {
        device: Some(unknown),
    }));

    // -1 lets the kernel choose, so there is no priority to expect.
    write(
        &ctx,
        VENDOR,
        "[zram0]\nzram-size = 8192\nswap-priority = -1\n",
    );
    let device = Config::read(&ctx).unwrap().device(&ctx).unwrap().unwrap();
    assert_eq!((device.size_mib, device.priority), (Some(8192), None));
}

#[test]
fn says_why_zram_cannot_be_changed() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let package = Support::NeedsPackage("systemd-zram-generator".into());
    assert_eq!(detect(&ctx), package);
    write(&ctx, "/usr/sbin/zramswap", "");
    assert_eq!(detect(&ctx), Support::ManagedElsewhere("zram-tools".into()));

    let (_dir, ctx) = sandbox("alpine-openrc");
    assert!(matches!(detect(&ctx), Support::Unsupported(_)));

    let (_dir, ctx) = sandbox("fedora-zram");
    write(&ctx, "/proc/cmdline", "quiet systemd.zram=0\n");
    assert!(matches!(detect(&ctx), Support::Unsupported(_)));
    assert_eq!(read_setting(&ctx, "zram.size").persisted, text("off"));
    write(&ctx, "/proc/cmdline", "quiet\n");
    write(&ctx, VENDOR, "[zram0]\nmount-point = /var/tmp\n");
    assert!(matches!(detect(&ctx), Support::Unsupported(_)));
}

#[test]
fn recommends_only_in_clear_cases() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let recommended = |key| read_setting(&ctx, key).recommended.map(|r| r.value);

    // As much as memory, when zram is larger than it could ever hold.
    write(&ctx, "/sys/block/zram0/disksize", "68719476736");
    assert_eq!(recommended("zram.size"), text("15872M"));

    // A disk swap that is used before zram.
    swaps(
        &ctx,
        "/dev/zram0 partition 8388604 0 100\n/dev/sda2 partition 8388604 0 150\n",
    );
    assert_eq!(recommended("zram.priority"), Some(Value::Int(151)));

    // No swap at all.
    write(&ctx, "/sys/block/zram0/disksize", "0");
    swaps(&ctx, "");
    assert_eq!(recommended("zram.size"), text("8G"));
    // Swap on a disk only: that may be on purpose.
    swaps(&ctx, "/dev/sda2 partition 8388604 0 -2\n");
    assert_eq!(recommended("zram.size"), None);
}

#[test]
fn a_fake_root_only_lists_the_commands() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let runner = RecordingRunner::default();
    executor::apply(&ctx, &plan_set(&ctx, &["zram.size=4G"]), &runner).unwrap();
    assert_eq!(runner.calls.borrow().len(), 4);
    assert_eq!(read_setting(&ctx, "zram.size").persisted, text("4G"));
}

#[test]
fn reads_snapshots_from_before_zram() {
    let (_dir, ctx) = sandbox("fedora-zram");
    write(
        &ctx,
        "/var/lib/tunecraft/snapshots/1/manifest.json",
        r#"{"id":"1","created_unix":1,"label":"set","files":[],"params":[]}"#,
    );
    assert!(snapshot::load(&ctx, "1").unwrap().zram.is_none());
}
