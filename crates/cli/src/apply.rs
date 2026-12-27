//! `tune set` and `tune apply`: show a plan, then apply it.

use anyhow::Result;
use tunecraft_core::{ctx::Ctx, executor, planner::Plan};

use crate::host::{confirm, require_root, runner};
use crate::output::print_ops;

pub fn run(ctx: &Ctx, plan: &Plan, dry_run: bool, yes: bool, json: bool) -> Result<()> {
    if plan.is_empty() {
        if json {
            println!("{}", serde_json::to_string_pretty(plan)?);
        } else if plan.notes.is_empty() {
            println!("Nothing to do: the system already matches.");
        } else {
            print_notes(plan);
        }
        return Ok(());
    }
    if json {
        println!("{}", serde_json::to_string_pretty(plan)?);
    } else {
        println!("Plan:");
        print_ops(ctx, &plan.ops)?;
        print_notes(plan);
    }
    if dry_run {
        return Ok(());
    }
    require_root(ctx)?;
    if !yes && !confirm("Apply these changes?")? {
        eprintln!("Not applied.");
        return Ok(());
    }

    if let Some(snap) = executor::apply(ctx, plan, runner(ctx).as_ref())? {
        eprintln!("Applied. Undo with `tune revert {}`.", snap.id);
    }
    Ok(())
}

fn print_notes(plan: &Plan) {
    for note in &plan.notes {
        println!("Note: {note}");
    }
}
