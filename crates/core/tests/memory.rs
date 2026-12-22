//! End-to-end tests of read -> plan -> apply -> revert against fake roots.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use tunecraft_core::{
    Error,
    ctx::Ctx,
    executor::{self, RecordingRunner},
    model::{Op, SettingState, Value},
    modules::Registry,
    planner::{self, Plan},
    platform::{self, InitSystem},
    snapshot,
    state::State,
};

const SYSCTL_FILE: &str = "/etc/sysctl.d/99-tunecraft.conf";

/// Copy a fixture into a temp dir so tests can change it.
fn sandbox(fixture: &str) -> (TempDir, Ctx) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    let dir = TempDir::new().unwrap();
    copy_dir(&src, dir.path());
    let ctx = Ctx::new(dir.path()).unwrap();
    (dir, ctx)
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn read_setting(ctx: &Ctx, key: &str) -> SettingState {
    let registry = Registry::builtin();
    let state = State::load(ctx).unwrap();
    registry
        .module("memory")
        .unwrap()
        .read(ctx, &state)
        .unwrap()
        .into_iter()
        .find(|s| s.key == key)
        .unwrap()
}

fn plan_set(ctx: &Ctx, assignments: &[&str]) -> Plan {
    let registry = Registry::builtin();
    let changes: Vec<_> = assignments
        .iter()
        .map(|a| planner::parse_assignment(&registry, a).unwrap())
        .collect();
    planner::plan(ctx, &registry, &State::load(ctx).unwrap(), &changes).unwrap()
}

#[test]
fn detects_ubuntu_with_systemd() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    assert_eq!(ctx.platform().init, InitSystem::Systemd);
    assert_eq!(ctx.platform().os.id, "ubuntu");
    assert_eq!(ctx.backend().unwrap().name(), "systemd");
}

#[test]
fn reads_current_saved_and_recommended_values() {
    let (_dir, ctx) = sandbox("ubuntu-zram");

    let swappiness = read_setting(&ctx, "memory.swappiness");
    assert_eq!(swappiness.current, Some(Value::Int(60)));
    assert_eq!(swappiness.persisted, None);
    assert_eq!(swappiness.recommended.unwrap().value, Value::Int(180));
    assert!(!swappiness.managed);

    let pressure = read_setting(&ctx, "memory.vfs_cache_pressure");
    assert_eq!(pressure.persisted, Some(Value::Int(50)));
    assert_eq!(
        pressure.persisted_source,
        Some(PathBuf::from("/etc/sysctl.d/99-zz-local.conf"))
    );
}

#[test]
fn plan_writes_sysctl_file_runtime_value_and_state() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let plan = plan_set(&ctx, &["memory.swappiness=180"]);

    assert_eq!(
        plan.ops,
        vec![
            Op::WriteFile {
                path: SYSCTL_FILE.into(),
                contents: format!("{}\nvm.swappiness = 180\n", platform::MANAGED_HEADER),
            },
            Op::WriteKernelParam {
                path: "/proc/sys/vm/swappiness".into(),
                value: "180".into(),
            },
            Op::WriteFile {
                path: "/etc/tunecraft/state.toml".into(),
                contents: "[settings]\n\"memory.swappiness\" = 180\n".into(),
            },
        ]
    );
}

#[test]
fn apply_is_idempotent_and_revert_restores_everything() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let runner = RecordingRunner::default();

    let plan = plan_set(&ctx, &["memory.swappiness=180", "memory.page_cluster=0"]);
    let snap = executor::apply(&ctx, &plan, &runner).unwrap().unwrap();

    let after = read_setting(&ctx, "memory.swappiness");
    assert_eq!(after.current, Some(Value::Int(180)));
    assert_eq!(after.persisted, Some(Value::Int(180)));
    assert!(after.managed);
    assert!(after.conflicts.is_empty(), "{:?}", after.conflicts);

    // Nothing left to do on a second run.
    assert!(plan_set(&ctx, &[]).is_empty());
    assert!(runner.calls.borrow().is_empty());

    snapshot::revert(&ctx, &snap.id).unwrap().unwrap();
    let reverted = read_setting(&ctx, "memory.swappiness");
    assert_eq!(reverted.current, Some(Value::Int(60)));
    assert_eq!(reverted.persisted, None);
    assert!(!reverted.managed);
    assert!(!ctx.exists(SYSCTL_FILE));

    // The revert took its own snapshot, so it can be undone too.
    assert_eq!(snapshot::list(&ctx).unwrap().len(), 2);
}

#[test]
fn revert_preview_shows_the_old_contents_and_skips_what_is_unchanged() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let runner = RecordingRunner::default();
    executor::apply(&ctx, &plan_set(&ctx, &["memory.swappiness=180"]), &runner).unwrap();
    let second = executor::apply(&ctx, &plan_set(&ctx, &["memory.swappiness=100"]), &runner)
        .unwrap()
        .unwrap();

    // Reverting the second change brings back the file the first one wrote.
    let ops = snapshot::restore_ops(&ctx, &second).unwrap();
    assert_eq!(
        ops,
        vec![
            Op::WriteFile {
                path: SYSCTL_FILE.into(),
                contents: format!("{}\nvm.swappiness = 180\n", platform::MANAGED_HEADER),
            },
            Op::WriteFile {
                path: "/etc/tunecraft/state.toml".into(),
                contents: "[settings]\n\"memory.swappiness\" = 180\n".into(),
            },
            Op::WriteKernelParam {
                path: "/proc/sys/vm/swappiness".into(),
                value: "180".into(),
            },
        ]
    );
    let preview = planner::describe(&ctx, &ops[0]).unwrap();
    assert!(preview.contains("-vm.swappiness = 100"), "{preview}");
    assert!(preview.contains("+vm.swappiness = 180"), "{preview}");

    // Once reverted, the snapshot has nothing left to restore.
    snapshot::revert(&ctx, &second.id).unwrap().unwrap();
    assert!(snapshot::restore_ops(&ctx, &second).unwrap().is_empty());
    assert!(snapshot::revert(&ctx, &second.id).unwrap().is_none());
}

#[test]
fn reapply_fixes_drift() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let runner = RecordingRunner::default();
    executor::apply(&ctx, &plan_set(&ctx, &["memory.swappiness=180"]), &runner).unwrap();

    // Something else changes the running value.
    fs::write(ctx.path("/proc/sys/vm/swappiness"), "60").unwrap();
    assert!(!read_setting(&ctx, "memory.swappiness").conflicts.is_empty());

    let plan = plan_set(&ctx, &[]);
    assert_eq!(
        plan.ops,
        vec![Op::WriteKernelParam {
            path: "/proc/sys/vm/swappiness".into(),
            value: "180".into(),
        }]
    );
}

#[test]
fn reports_a_later_file_that_overrides_tunecraft() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let runner = RecordingRunner::default();
    executor::apply(
        &ctx,
        &plan_set(&ctx, &["memory.vfs_cache_pressure=100"]),
        &runner,
    )
    .unwrap();

    let state = read_setting(&ctx, "memory.vfs_cache_pressure");
    assert_eq!(state.persisted, Some(Value::Int(50)));
    assert!(
        state.conflicts[0].contains("99-zz-local.conf"),
        "{:?}",
        state.conflicts
    );
}

#[test]
fn rejects_values_outside_the_spec() {
    let registry = Registry::builtin();
    let err = planner::parse_assignment(&registry, "memory.swappiness=500").unwrap_err();
    assert!(matches!(err, Error::InvalidValue { .. }), "{err}");
    let err = planner::parse_assignment(&registry, "memory.nope=1").unwrap_err();
    assert!(matches!(err, Error::UnknownSetting(_)), "{err}");
}

#[test]
fn executor_refuses_paths_outside_the_allowlist() {
    for path in [
        "/etc/passwd",
        "/etc/sysctl.d/../shadow",
        "etc/sysctl.d/x.conf",
    ] {
        let op = Op::WriteFile {
            path: path.into(),
            contents: String::new(),
        };
        assert!(executor::validate(&op).is_err(), "{path} should be refused");
    }
    let op = Op::WriteKernelParam {
        path: "/etc/hostname".into(),
        value: "x".into(),
    };
    assert!(executor::validate(&op).is_err());
}

#[test]
fn openrc_is_detected_and_read_only_until_it_has_a_backend() {
    let (_dir, ctx) = sandbox("alpine-openrc");
    assert_eq!(ctx.platform().init, InitSystem::OpenRc);
    assert_eq!(ctx.platform().os.id, "alpine");

    // Reading still works.
    let swappiness = read_setting(&ctx, "memory.swappiness");
    assert_eq!(swappiness.current, Some(Value::Int(60)));
    assert!(swappiness.recommended.is_none(), "no zram in this fixture");

    // Planning needs a backend.
    let registry = Registry::builtin();
    let change = planner::parse_assignment(&registry, "memory.swappiness=10").unwrap();
    let err = planner::plan(&ctx, &registry, &State::default(), &[change]).unwrap_err();
    assert!(matches!(err, Error::NoBackend(_)), "{err}");
}
