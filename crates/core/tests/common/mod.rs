//! Helpers shared by the end-to-end tests.

use std::fs;
use std::path::Path;

use tempfile::TempDir;
use tunecraft_core::{
    ctx::Ctx,
    modules::Registry,
    planner::{self, Plan},
    state::State,
};

/// Copy a fixture into a temp dir so tests can change it.
pub fn sandbox(fixture: &str) -> (TempDir, Ctx) {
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

pub fn plan_set(ctx: &Ctx, assignments: &[&str]) -> Plan {
    let registry = Registry::builtin();
    let changes: Vec<_> = assignments
        .iter()
        .map(|a| planner::parse_assignment(&registry, a).unwrap())
        .collect();
    planner::plan(ctx, &registry, &State::load(ctx).unwrap(), &changes).unwrap()
}
