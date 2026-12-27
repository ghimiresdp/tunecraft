//! Tests of undoing every change at once, against fake roots.

mod common;

use std::cell::Cell;
use std::fs;

use common::{plan_set, sandbox};
use tunecraft_core::{
    Error,
    ctx::Ctx,
    executor::{self, RecordingRunner, Runner},
    model::{Op, Program, Service},
    snapshot::{self, SNAPSHOT_DIR},
    state::STATE_FILE,
    undo_all, zram,
};

const SYSCTL_FILE: &str = "/etc/sysctl.d/99-tunecraft.conf";
const SWAPPINESS: &str = "/proc/sys/vm/swappiness";

fn set(ctx: &Ctx, assignments: &[&str]) {
    let runner = RecordingRunner::default();
    executor::apply(ctx, &plan_set(ctx, assignments), &runner).unwrap();
}

fn value(ctx: &Ctx, path: &str) -> String {
    ctx.read_trimmed(path).unwrap().unwrap()
}

#[test]
fn restores_every_change_in_one_step() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let pressure = "/proc/sys/vm/vfs_cache_pressure";
    let before = (value(&ctx, SWAPPINESS), value(&ctx, pressure));
    set(&ctx, &["memory.swappiness=150"]);
    set(&ctx, &["zram.size=2G"]);
    set(
        &ctx,
        &["memory.swappiness=170", "memory.vfs_cache_pressure=42"],
    );

    let plan = undo_all::plan(&ctx).unwrap();
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);
    undo_all::apply(&ctx, &plan, &RecordingRunner::default()).unwrap();
    assert_eq!((value(&ctx, SWAPPINESS), value(&ctx, pressure)), before);
    for file in [SYSCTL_FILE, zram::DROP_IN, STATE_FILE] {
        assert!(!ctx.exists(file), "{file}");
    }
    assert!(undo_all::plan(&ctx).unwrap().ops.is_empty());

    undo_all::remove_data(&ctx).unwrap();
    assert!(!ctx.exists("/etc/tunecraft"));
    assert!(!ctx.exists("/var/lib/tunecraft"));
    // Nothing left to delete is fine too.
    undo_all::remove_data(&ctx).unwrap();
}

#[test]
fn restores_what_reverting_only_the_first_change_left_behind() {
    let (_dir, ctx) = sandbox("fedora-zram");
    set(&ctx, &["memory.swappiness=150"]);
    set(&ctx, &["zram.size=2G"]);
    let first = snapshot::list(&ctx).unwrap().remove(0);
    snapshot::revert(&ctx, &first.id, &RecordingRunner::default()).unwrap();
    assert!(ctx.exists(zram::DROP_IN));

    let plan = undo_all::plan(&ctx).unwrap();
    undo_all::apply(&ctx, &plan, &RecordingRunner::default()).unwrap();
    assert!(!ctx.exists(zram::DROP_IN));
}

#[test]
fn restarts_zram_if_only_the_kernels_default_algorithm_changed() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let algorithms = ctx.path("/sys/block/zram0/comp_algorithm");
    fs::write(
        ctx.path("/usr/lib/systemd/zram-generator.conf"),
        "[zram0]\n",
    )
    .unwrap();
    let is_restart = |op: &Op| matches!(op, Op::SetZram { .. });
    // Start from the device that this config makes, with the kernel's default.
    fs::write(&algorithms, "[lzo-rle] lz4 zstd").unwrap();
    let device = zram::Config::read(&ctx).unwrap().device(&ctx).unwrap();
    let mib = device.unwrap().size_mib.unwrap();
    let size = (mib * 1024 * 1024).to_string();
    fs::write(ctx.path("/sys/block/zram0/disksize"), size).unwrap();

    set(&ctx, &["zram.algorithm=zstd"]);
    assert!(!undo_all::plan(&ctx).unwrap().ops.iter().any(is_restart));
    fs::write(&algorithms, "lzo-rle lz4 [zstd]").unwrap();
    assert!(undo_all::plan(&ctx).unwrap().ops.iter().any(is_restart));
}

#[test]
fn turns_a_service_back_on() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    set(&ctx, &["fstrim.enabled=off"]);
    // The recording runner does not disable it, so do that here.
    let link = "/etc/systemd/system/timers.target.wants/fstrim.timer";
    fs::remove_file(ctx.path(link)).unwrap();

    let on = Op::SetService {
        service: Service::Fstrim,
        enabled: true,
        running: true,
    };
    assert!(undo_all::plan(&ctx).unwrap().ops.contains(&on));

    // A masked timer cannot be turned on, but the rest is still restored.
    fs::write(ctx.path("/etc/systemd/system/fstrim.timer"), "").unwrap();
    let plan = undo_all::plan(&ctx).unwrap();
    assert!(!plan.ops.contains(&on));
    assert!(plan.notes[0].contains("masked"), "{:?}", plan.notes);
    assert!(plan.ops.contains(&Op::RemoveFile {
        path: STATE_FILE.into()
    }));
}

#[test]
fn removes_its_files_and_says_so_if_snapshots_are_missing() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    set(&ctx, &["memory.swappiness=150"]);
    fs::remove_dir_all(ctx.path(SNAPSHOT_DIR)).unwrap();

    let plan = undo_all::plan(&ctx).unwrap();
    assert_eq!(plan.ops.len(), 2, "{:?}", plan.ops);
    assert!(plan.notes[0].contains("missing"), "{:?}", plan.notes);
}

#[test]
fn does_nothing_without_changes_or_without_a_backend() {
    for fixture in ["ubuntu-zram", "fedora-zram", "alpine-openrc"] {
        let (_dir, ctx) = sandbox(fixture);
        let plan = undo_all::plan(&ctx).unwrap();
        assert!(plan.ops.is_empty() && plan.notes.is_empty(), "{plan:?}");
        undo_all::remove_data(&ctx).unwrap();
    }
}

#[test]
fn keeps_files_of_others_in_its_folder() {
    let (_dir, ctx) = sandbox("ubuntu-zram");
    let own = ctx.path("/etc/tunecraft/notes.txt");
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, "mine").unwrap();
    undo_all::remove_data(&ctx).unwrap();
    assert!(own.exists());
}

/// Fails once it is told to.
struct Failing(Cell<bool>);

impl Runner for Failing {
    fn run(&self, _: Program, _: &[String]) -> tunecraft_core::Result<()> {
        if self.0.replace(false) {
            return Err(Error::Service("no".into()));
        }
        Ok(())
    }

    fn simulated(&self) -> bool {
        true
    }
}

#[test]
fn a_failed_restore_is_rolled_back() {
    let (_dir, ctx) = sandbox("fedora-zram");
    set(&ctx, &["memory.swappiness=150", "zram.size=2G"]);
    let mut plan = undo_all::plan(&ctx).unwrap();
    // The fake device never changes, so ask for a restart here.
    if !plan.ops.iter().any(|op| matches!(op, Op::SetZram { .. })) {
        plan.ops.push(Op::SetZram { device: None });
    }
    let err = undo_all::apply(&ctx, &plan, &Failing(Cell::new(true))).unwrap_err();
    assert!(matches!(err, Error::RolledBack { .. }), "{err}");
    assert_eq!(value(&ctx, SWAPPINESS), "150");
    for file in [SYSCTL_FILE, zram::DROP_IN, STATE_FILE] {
        assert!(ctx.exists(file), "{file}");
    }
    // The old values are still known, so it can be tried again.
    undo_all::apply(&ctx, &plan, &RecordingRunner::default()).unwrap();
    assert_eq!(value(&ctx, SWAPPINESS), "60");
}

#[test]
fn can_be_undone_and_done_again() {
    let (_dir, ctx) = sandbox("fedora-zram");
    set(&ctx, &["memory.swappiness=150"]);
    set(&ctx, &["memory.swappiness=170", "zram.size=2G"]);
    let runner = RecordingRunner::default();
    let undo_all = || undo_all::apply(&ctx, &undo_all::plan(&ctx).unwrap(), &runner).unwrap();

    for _ in 0..2 {
        let before = undo_all().unwrap();
        assert_eq!(value(&ctx, SWAPPINESS), "60");
        assert!(!ctx.exists(zram::DROP_IN));
        assert!(undo_all().is_none());

        snapshot::revert(&ctx, &before.id, &runner).unwrap();
        assert_eq!(value(&ctx, SWAPPINESS), "170");
        assert!(ctx.exists(zram::DROP_IN));
    }
}

#[test]
fn does_not_go_back_further_than_the_last_time() {
    let (_dir, ctx) = sandbox("fedora-zram");
    let runner = RecordingRunner::default();
    set(&ctx, &["memory.swappiness=150"]);
    undo_all::apply(&ctx, &undo_all::plan(&ctx).unwrap(), &runner).unwrap();

    // Changed by hand, without Tunecraft.
    fs::write(ctx.path(SWAPPINESS), "10").unwrap();
    assert!(undo_all::plan(&ctx).unwrap().ops.is_empty());
    set(&ctx, &["memory.swappiness=170"]);
    undo_all::apply(&ctx, &undo_all::plan(&ctx).unwrap(), &runner).unwrap();
    assert_eq!(value(&ctx, SWAPPINESS), "10");
}
