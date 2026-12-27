//! `tune snapshots`: list snapshots, newest first.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use tunecraft_core::{ctx::Ctx, snapshot};

pub fn run(ctx: &Ctx, json: bool) -> Result<()> {
    let all = snapshot::list(ctx)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if all.is_empty() {
        println!("No snapshots yet.");
    }
    for snap in all.iter().rev() {
        println!(
            "{:<14} {:>10}  {}",
            snap.id,
            age(snap.created_unix),
            snap.label
        );
    }
    Ok(())
}

fn age(created_unix: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(created_unix);
    let secs = now.saturating_sub(created_unix);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}
