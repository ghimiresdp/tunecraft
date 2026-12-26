//! End-to-end tests of the fstrim module, and of turning services on and off,
//! against fake roots.

mod common;

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use common::{plan_set, sandbox};
use tunecraft_core::{
    Error,
    ctx::Ctx,
    executor::{self, RecordingRunner, Runner},
    model::{Op, Program, Service, SettingState, Support, Value},
    modules::Registry,
    planner, snapshot,
    state::{STATE_FILE, State},
};

const UNIT: &str = "/usr/lib/systemd/system/fstrim.timer";
const MASK: &str = "/etc/systemd/system/fstrim.timer";
const LINK: &str = "/etc/systemd/system/timers.target.wants/fstrim.timer";

/// Adds and removes the link that enables the timer, as `systemctl` does.
struct FakeSystemd<'a> {
    ctx: &'a Ctx,
    calls: RefCell<Vec<String>>,
    /// Return success without doing anything.
    ignores: bool,
}

impl<'a> FakeSystemd<'a> {
    fn new(ctx: &'a Ctx) -> Self {
        Self {
            ctx,
            calls: RefCell::default(),
            ignores: false,
        }
    }
}

impl Runner for FakeSystemd<'_> {
    fn run(&self, program: Program, args: &[String]) -> tunecraft_core::Result<()> {
        self.calls
            .borrow_mut()
            .push(format!("{} {}", program.binary(), args.join(" ")));
        let does = |verb: &str| !self.ignores && args.iter().any(|arg| arg == verb);
        if does("enable") {
            write(self.ctx, LINK, "");
        } else if does("disable") && self.ctx.exists(LINK) {
            fs::remove_file(self.ctx.path(LINK)).unwrap();
        }
        Ok(())
    }
}

fn write(ctx: &Ctx, path: &str, contents: &str) {
    let path = ctx.path(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn remove(ctx: &Ctx, path: &str) {
    fs::remove_file(ctx.path(path)).unwrap();
}

fn read_setting(ctx: &Ctx) -> SettingState {
    let state = State::load(ctx).unwrap();
    let registry = Registry::builtin();
    let module = registry.module("fstrim").unwrap();
    module.read(ctx, &state).unwrap().remove(0)
}

fn detect(ctx: &Ctx) -> Support {
    Registry::builtin().module("fstrim").unwrap().detect(ctx)
}

fn set(on: bool) -> Op {
    Op::SetService {
        service: Service::Fstrim,
        enabled: on,
        running: on,
    }
}

#[test]
fn reads_whether_the_timer_is_enabled() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    assert_eq!(detect(&ctx), Support::Supported);
    let s = read_setting(&ctx);
    assert_eq!(s.persisted, Some(Value::Bool(true)));
    assert_eq!(s.persisted_source, Some(PathBuf::from(LINK)));
    // Files do not tell whether a timer runs.
    assert_eq!(s.current, None);

    remove(&ctx, LINK);
    let s = read_setting(&ctx);
    assert_eq!(s.persisted, Some(Value::Bool(false)));
    assert_eq!(s.persisted_source, None);

    // Only until the next boot, so it is not saved.
    write(
        &ctx,
        "/run/systemd/system/timers.target.wants/fstrim.timer",
        "",
    );
    assert_eq!(read_setting(&ctx).persisted, Some(Value::Bool(false)));
}

#[test]
fn a_link_counts_even_if_its_target_is_not_in_the_fake_root() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    remove(&ctx, LINK);
    std::os::unix::fs::symlink("/nonexistent/fstrim.timer", ctx.path(LINK)).unwrap();
    assert_eq!(read_setting(&ctx).persisted, Some(Value::Bool(true)));
}

#[test]
fn recommends_trim_only_if_a_disk_supports_it() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let recommended = read_setting(&ctx).recommended.unwrap();
    assert_eq!(recommended.value, Value::Bool(true));
    assert!(recommended.reason.contains("nvme0n1"), "not loop0");

    write(&ctx, "/sys/block/nvme0n1/queue/discard_max_bytes", "0\n");
    assert!(read_setting(&ctx).recommended.is_none());
}

#[test]
fn apply_is_idempotent_and_revert_restores_the_timer() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let systemd = FakeSystemd::new(&ctx);

    let plan = plan_set(&ctx, &["fstrim.enabled=off"]);
    assert_eq!(plan.ops[0], set(false));
    assert_eq!(
        planner::describe(&ctx, &plan.ops[0]).unwrap(),
        "set fstrim.timer on -> off (now and at boot)"
    );
    let snap = executor::apply(&ctx, &plan, &systemd).unwrap().unwrap();
    assert_eq!(
        systemd.calls.take(),
        ["systemctl --quiet disable --now fstrim.timer"]
    );
    let s = read_setting(&ctx);
    assert_eq!(s.persisted, Some(Value::Bool(false)));
    assert!(s.managed && s.conflicts.is_empty(), "{s:?}");
    assert!(plan_set(&ctx, &[]).is_empty());

    snapshot::revert(&ctx, &snap.id, &systemd).unwrap().unwrap();
    assert_eq!(
        systemd.calls.take(),
        ["systemctl --quiet enable --now fstrim.timer"]
    );
    assert_eq!(read_setting(&ctx).persisted, Some(Value::Bool(true)));
    assert!(!ctx.exists(STATE_FILE));
    assert!(
        snapshot::revert(&ctx, &snap.id, &systemd)
            .unwrap()
            .is_none()
    );

    // The revert can be undone too.
    let undo = snapshot::list(&ctx).unwrap().pop().unwrap();
    snapshot::revert(&ctx, &undo.id, &systemd).unwrap().unwrap();
    assert_eq!(read_setting(&ctx).persisted, Some(Value::Bool(false)));
}

#[test]
fn only_manages_a_timer_that_is_already_on() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let plan = plan_set(&ctx, &["fstrim.enabled=on"]);
    let [Op::WriteFile { path, contents }] = plan.ops.as_slice() else {
        panic!("{:?}", plan.ops);
    };
    assert_eq!(path, &PathBuf::from(STATE_FILE));
    assert_eq!(contents, "[settings]\n\"fstrim.enabled\" = true\n");
}

#[test]
fn fixes_a_timer_that_was_disabled_later() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let systemd = FakeSystemd::new(&ctx);
    executor::apply(&ctx, &plan_set(&ctx, &["fstrim.enabled=on"]), &systemd).unwrap();
    remove(&ctx, LINK);

    let conflicts = read_setting(&ctx).conflicts;
    assert!(conflicts[0].contains("is disabled"), "{conflicts:?}");
    let plan = plan_set(&ctx, &[]);
    assert_eq!(plan.ops, [set(true)]);
    executor::apply(&ctx, &plan, &systemd).unwrap();
    assert!(read_setting(&ctx).conflicts.is_empty());
}

#[test]
fn restores_a_timer_that_was_enabled_but_stopped() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let systemd = FakeSystemd::new(&ctx);
    remove(&ctx, LINK);
    write(
        &ctx,
        "/var/lib/tunecraft/snapshots/1/manifest.json",
        r#"{"id":"1","created_unix":1,"label":"set","files":[],"params":[],
            "services":[{"service":"fstrim","enabled":true,"running":false}]}"#,
    );
    let ops = snapshot::restore_ops(&ctx, &snapshot::load(&ctx, "1").unwrap()).unwrap();
    assert_eq!(
        planner::describe(&ctx, &ops[0]).unwrap(),
        "set fstrim.timer off -> on at boot but stopped now"
    );
    snapshot::revert(&ctx, "1", &systemd).unwrap().unwrap();
    assert_eq!(
        systemd.calls.take(),
        [
            "systemctl --quiet enable fstrim.timer",
            "systemctl stop fstrim.timer"
        ]
    );
}

#[test]
fn rolls_back_when_systemd_did_nothing() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    remove(&ctx, LINK);
    let mut systemd = FakeSystemd::new(&ctx);
    systemd.ignores = true;
    let plan = plan_set(&ctx, &["fstrim.enabled=on", "memory.swappiness=150"]);
    let err = executor::apply(&ctx, &plan, &systemd).unwrap_err();
    assert!(matches!(err, Error::RolledBack { .. }), "{err}");
    assert!(err.to_string().contains("fstrim.timer is off"), "{err}");
    assert!(!ctx.exists(STATE_FILE));
    assert_eq!(
        ctx.read_trimmed("/proc/sys/vm/swappiness")
            .unwrap()
            .as_deref(),
        Some("60")
    );
}

#[test]
fn a_masked_timer_is_left_alone() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let systemd = FakeSystemd::new(&ctx);
    let snap = executor::apply(&ctx, &plan_set(&ctx, &["fstrim.enabled=off"]), &systemd)
        .unwrap()
        .unwrap();
    executor::apply(&ctx, &plan_set(&ctx, &["fstrim.enabled=on"]), &systemd).unwrap();
    systemd.calls.take();

    // `systemctl mask` keeps the link that enabled it.
    std::os::unix::fs::symlink("/dev/null", ctx.path(MASK)).unwrap();
    assert!(ctx.exists(LINK));
    assert!(matches!(detect(&ctx), Support::Unsupported(why) if why.contains("unmask")));
    let s = read_setting(&ctx);
    assert_eq!(s.persisted, Some(Value::Bool(false)));
    assert!(s.conflicts[0].contains("is masked"), "{:?}", s.conflicts);

    // It does not get in the way of other settings.
    let plan = plan_set(&ctx, &["memory.swappiness=150"]);
    assert!(!plan.ops.contains(&set(true)), "{:?}", plan.ops);
    assert!(plan.notes[0].contains("is masked"), "{:?}", plan.notes);
    executor::apply(&ctx, &plan, &systemd).unwrap();

    // A revert that would have to turn it on changes nothing.
    let before = ctx.read(STATE_FILE).unwrap();
    let err = snapshot::revert(&ctx, &snap.id, &systemd).unwrap_err();
    assert!(matches!(err, Error::Service(_)), "{err}");
    assert_eq!(ctx.read(STATE_FILE).unwrap(), before);
    assert!(systemd.calls.take().is_empty());
}

#[test]
fn says_why_the_timer_cannot_be_changed() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    write(&ctx, "/run/systemd/container", "lxc\n");
    assert!(matches!(detect(&ctx), Support::Unsupported(why) if why.contains("container")));
    assert!(read_setting(&ctx).recommended.is_none());
    remove(&ctx, "/run/systemd/container");
    remove(&ctx, UNIT);
    assert_eq!(detect(&ctx), Support::NeedsPackage("util-linux".into()));
    assert_eq!(read_setting(&ctx).persisted, None);

    let (_dir, ctx) = sandbox("alpine-openrc");
    assert!(matches!(detect(&ctx), Support::Unsupported(_)));
    assert_eq!(read_setting(&ctx).persisted, None);
}

#[test]
fn a_fake_root_only_lists_the_command() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let runner = RecordingRunner::default();
    executor::apply(&ctx, &plan_set(&ctx, &["fstrim.enabled=off"]), &runner).unwrap();
    assert_eq!(runner.calls.borrow().len(), 1);
    assert!(ctx.exists(LINK));
}

#[test]
fn refuses_a_state_file_with_a_wrong_type() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    write(
        &ctx,
        STATE_FILE,
        "[settings]\n\"fstrim.enabled\" = \"yes\"\n",
    );
    let state = State::load(&ctx).unwrap();
    let err = planner::plan(&ctx, &Registry::builtin(), &state, &[]).unwrap_err();
    assert!(err.to_string().contains("on/off"), "{err}");
}
