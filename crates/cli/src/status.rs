//! `tune status`: every setting, or the settings of one module, as a table.

use anyhow::{Result, bail};
use serde_json::json;
use tunecraft_core::{ctx::Ctx, modules::Registry, state::State};

use crate::output::show;

pub fn run(ctx: &Ctx, registry: &Registry, only: Option<&str>, json: bool) -> Result<()> {
    if let Some(id) = only
        && registry.module(id).is_none()
    {
        bail!("unknown module `{id}`");
    }
    let state = State::load(ctx)?;
    let mut report = Vec::new();
    for module in registry
        .modules()
        .filter(|m| only.is_none_or(|id| m.id() == id))
    {
        let support = module.detect(ctx);
        let settings = module.read(ctx, &state)?;
        report.push((module, support, settings));
    }

    if json {
        let value: Vec<_> = report
            .iter()
            .map(|(m, support, settings)| {
                json!({ "id": m.id(), "title": m.title(), "support": support, "settings": settings })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }

    for (module, support, settings) in &report {
        println!("{} ({support})", module.title());
        println!(
            "  {:<32} {:>8} {:>8} {:>8} {:>12}",
            "SETTING", "CURRENT", "SAVED", "DEFAULT", "RECOMMENDED"
        );
        for s in settings {
            let mark = match (s.managed, s.conflicts.is_empty()) {
                (_, false) => '!',
                (true, true) => '*',
                (false, true) => ' ',
            };
            let recommended = s
                .recommended
                .as_ref()
                .filter(|r| s.current.as_ref().or(s.persisted.as_ref()) != Some(&r.value))
                .map(|r| r.value.to_string())
                .unwrap_or_default();
            println!(
                "{mark} {:<32} {:>8} {:>8} {:>8} {:>12}",
                s.key,
                show(&s.current),
                show(&s.persisted),
                show(&s.default),
                recommended
            );
        }
        println!();
    }
    println!("* managed by Tunecraft   ! conflict (see `tune get <key>`)");
    println!("SAVED is the value after reboot; - means no config file sets it.");
    Ok(())
}
