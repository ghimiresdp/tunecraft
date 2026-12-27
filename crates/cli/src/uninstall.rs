//! `tune uninstall`: removes the program, and with `--revert` also everything
//! it changed.

use std::fs;
use std::path::{Path, PathBuf};

use anstyle::{AnsiColor, Style};
use anyhow::{Context, Result, bail};
use rustix::fs::{Access, access};
use serde_json::json;
use tunecraft_core::{
    ctx::Ctx,
    snapshot::{self, SNAPSHOT_DIR},
    state::State,
    undo_all,
};

const WARNING: Style = AnsiColor::Yellow.on_default().bold();

/// The running `tune`, to delete it. `None` with a fake root, which must never
/// remove the real program.
fn program(ctx: &Ctx) -> Result<Option<PathBuf>> {
    if !ctx.is_host() {
        return Ok(None);
    }
    let exe = std::env::current_exe().context("cannot tell where `tune` is installed")?;
    if installed_by_cargo(&exe) {
        bail!(
            "`tune` was installed by cargo; use `cargo uninstall tunecraft` instead.\n\
             That does not restore your settings. To put the old values back, first run\n\
             `sudo {} revert --all`.",
            exe.display()
        );
    }
    Ok(Some(exe))
}

/// Cargo installs to `<root>/bin/tune` and keeps a list in
/// `<root>/.crates.toml`, which would be wrong if we deleted the file.
fn installed_by_cargo(exe: &Path) -> bool {
    exe.ancestors()
        .nth(2)
        .and_then(|root| fs::read_to_string(root.join(".crates.toml")).ok())
        .is_some_and(|list| list.contains("\"tunecraft "))
}

pub fn run(ctx: &Ctx, revert: bool, dry_run: bool, yes: bool, json: bool) -> Result<()> {
    let program = program(ctx)?;
    let settings = State::load(ctx)?.settings;
    let snapshots = snapshot::list(ctx)?.len();
    let has_snapshots = ctx.exists(SNAPSHOT_DIR);
    let restore = revert.then(|| undo_all::plan(ctx)).transpose()?;

    let mut delete = Vec::new();
    if revert && has_snapshots {
        delete.push(Path::new(SNAPSHOT_DIR));
    }
    delete.extend(program.as_deref());

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "restore": restore,
                "kept_settings": if revert { json!({}) } else { json!(settings) },
                "delete": delete,
            }))?
        );
    } else {
        if let Some(restore) = &restore {
            if restore.ops.is_empty() {
                println!("No settings to restore.");
            } else {
                println!("Restore the settings from before Tunecraft:");
                crate::output::print_ops(ctx, &restore.ops)?;
            }
            for note in &restore.notes {
                println!("Note: {note}");
            }
        }
        if !delete.is_empty() {
            println!("Delete:");
            for path in &delete {
                if *path == Path::new(SNAPSHOT_DIR) {
                    println!("  {} (snapshots: {snapshots})", path.display());
                } else {
                    println!("  {}", path.display());
                }
            }
        }
    }

    // On stderr, so that they are also seen with --json or --yes.
    if revert {
        if has_snapshots {
            warn("this deletes all snapshots, so `tune revert` cannot undo it.");
        }
    } else if !settings.is_empty() {
        warn("your settings are NOT restored. These stay active, also after a reboot:");
        for (key, value) in &settings {
            eprintln!("  {key} = {value}");
        }
        eprintln!("To restore the old values too, use `tune uninstall --revert`. It needs the");
        eprintln!("snapshots in {SNAPSHOT_DIR}, which are kept for now.");
    } else if has_snapshots {
        warn(&format!(
            "the snapshots in {SNAPSHOT_DIR} are kept. `tune uninstall --revert` deletes them,\n\
             and restores anything that is still changed."
        ));
    }

    let restores = restore.as_ref().is_some_and(|r| !r.ops.is_empty());
    if dry_run || (!restores && delete.is_empty()) {
        after(ctx);
        return Ok(());
    }

    // Check this first, not after half of the work is done.
    if restores || (revert && has_snapshots) {
        crate::host::require_root(ctx)?;
    }
    if let Some(file) = &program
        && let Some(dir) = file.parent()
        && access(dir, Access::WRITE_OK).is_err()
    {
        bail!(
            "deleting {} needs root; run the same command with sudo",
            file.display()
        );
    }
    if !yes && !crate::host::confirm("Uninstall Tunecraft?")? {
        eprintln!("Not uninstalled.");
        return Ok(());
    }

    if let Some(restore) = &restore {
        undo_all::apply(ctx, restore, crate::host::runner(ctx).as_ref())
            .context("nothing was uninstalled")?;
        undo_all::remove_data(ctx)?;
    }
    if let Some(file) = &program {
        fs::remove_file(file).with_context(|| format!("cannot delete {}", file.display()))?;
        eprintln!("Tunecraft is uninstalled.");
    }
    after(ctx);
    Ok(())
}

/// What stays behind.
fn after(ctx: &Ctx) {
    if !ctx.is_host() {
        eprintln!("With --root, `tune` itself is not removed.");
    }
    eprintln!("The theme you saved, if any, stays in ~/.config/tunecraft.");
}

fn warn(message: &str) {
    anstream::eprintln!("{WARNING}Warning:{WARNING:#} {message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_whether_cargo_installed_it() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bin/tune");
        assert!(!installed_by_cargo(&exe));

        let list = dir.path().join(".crates.toml");
        let entry = |name: &str| format!("[v1]\n\"{name} 0.2.0 (registry+x)\" = [\"tune\"]\n");
        fs::write(&list, entry("other")).unwrap();
        assert!(!installed_by_cargo(&exe));
        fs::write(&list, entry("tunecraft")).unwrap();
        assert!(installed_by_cargo(&exe));
    }

    #[test]
    fn never_removes_the_program_for_a_fake_root() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::new(dir.path()).unwrap();
        assert_eq!(program(&ctx).unwrap(), None);
    }
}
