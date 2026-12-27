//! `tune info`: the system and Tunecraft's version and backend.

use anyhow::Result;
use tunecraft_core::{about::About, ctx::Ctx};

pub fn run(ctx: &Ctx, json: bool) -> Result<()> {
    let about = About::gather(ctx);
    if json {
        println!("{}", serde_json::to_string_pretty(&about)?);
        return Ok(());
    }
    let sections = about.sections();
    let width = sections
        .iter()
        .flat_map(|s| s.fields.iter().map(|(label, _)| label.len()))
        .max()
        .unwrap_or(0);
    for (i, section) in sections.iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("{}", section.title);
        for (label, value) in &section.fields {
            println!("  {label:<width$}  {value}");
        }
    }
    Ok(())
}
