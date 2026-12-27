//! `tune get`: one setting in detail.

use anyhow::{Context, Result};
use serde_json::json;
use tunecraft_core::{ctx::Ctx, model::SettingState, modules::Registry, state::State};

use crate::output::show;

pub fn run(ctx: &Ctx, registry: &Registry, key: &str, json: bool) -> Result<()> {
    let (module, spec) = registry.spec(key)?;
    let state = module
        .read(ctx, &State::load(ctx)?)?
        .into_iter()
        .find(|s| s.key == key)
        .context("module did not report this setting")?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "spec": spec, "state": state }))?
        );
        return Ok(());
    }
    print_setting(spec.title, spec.help, &state);
    Ok(())
}

fn print_setting(title: &str, help: &str, s: &SettingState) {
    println!("{} ({})", s.key, title);
    println!("  {help}");
    println!();
    println!("  current      {}", show(&s.current));
    match (&s.persisted, &s.persisted_source) {
        (value, Some(src)) => println!("  saved        {} (in {})", show(value), src.display()),
        (Some(value), None) => println!("  saved        {value}"),
        (None, None) => println!("  saved        - (no config file sets it)"),
    }
    println!("  default      {}", show(&s.default));
    if let Some(r) = &s.recommended {
        println!("  recommended  {}: {}", r.value, r.reason);
    }
    println!("  managed      {}", if s.managed { "yes" } else { "no" });
    for conflict in &s.conflicts {
        println!("  conflict     {conflict}");
    }
}
