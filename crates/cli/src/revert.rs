//! `tune revert`: restore one snapshot, or with `--all` everything from
//! before Tunecraft.

use anyhow::{Context, Result};
use serde_json::json;
use tunecraft_core::{ctx::Ctx, snapshot, undo_all};

use crate::host::{confirm, require_root, runner};
use crate::output::print_ops;

pub fn run(ctx: &Ctx, id: Option<String>, dry_run: bool, yes: bool, json: bool) -> Result<()> {
    let target = match id {
        Some(id) => snapshot::load(ctx, &id)?,
        None => snapshot::list(ctx)?
            .pop()
            .context("there are no snapshots to revert to")?,
    };
    let ops = snapshot::restore_ops(ctx, &target)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "snapshot": target, "ops": ops }))?
        );
    } else if ops.is_empty() {
        println!(
            "Nothing to restore: the system already matches snapshot {}.",
            target.id
        );
    } else {
        println!("Snapshot {} ({}) restores:", target.id, target.label);
        print_ops(ctx, &ops)?;
    }
    if dry_run || ops.is_empty() {
        return Ok(());
    }
    require_root(ctx)?;
    if !yes && !confirm("Revert?")? {
        eprintln!("Not reverted.");
        return Ok(());
    }
    if let Some(before) = snapshot::revert(ctx, &target.id, runner(ctx).as_ref())? {
        eprintln!(
            "Reverted. The state before this revert is snapshot {}.",
            before.id
        );
    }
    Ok(())
}

pub fn run_all(ctx: &Ctx, dry_run: bool, yes: bool, json: bool) -> Result<()> {
    let undo = undo_all::plan(ctx)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&undo)?);
    } else {
        if undo.ops.is_empty() {
            println!("Nothing to restore.");
        } else {
            println!("Restore the settings from before Tunecraft:");
            print_ops(ctx, &undo.ops)?;
        }
        for note in &undo.notes {
            println!("Note: {note}");
        }
    }
    if dry_run || undo.ops.is_empty() {
        return Ok(());
    }
    require_root(ctx)?;
    if !yes && !confirm("Revert everything?")? {
        eprintln!("Not reverted.");
        return Ok(());
    }
    if let Some(before) = undo_all::apply(ctx, &undo, runner(ctx).as_ref())? {
        eprintln!(
            "Reverted everything. Undo with `tune revert {}`.",
            before.id
        );
    }
    Ok(())
}
