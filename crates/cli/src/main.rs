use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::json;
use tunecraft_core::{
    ctx::Ctx,
    model::{SettingState, Value},
    modules::Registry,
    state::State,
};

#[derive(Parser)]
#[command(
    name = "tune",
    version,
    about = "Inspect and tune Linux system settings"
)]
struct Cli {
    /// Work on another root folder instead of `/`. Commands are only printed.
    #[arg(long, global = true, value_name = "PATH")]
    root: Option<PathBuf>,

    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the terminal UI (the default with no command).
    Tui,
    /// Show every setting, or the settings of one module.
    Status { module: Option<String> },
    /// Show one setting in detail.
    Get { key: String },
    /// Show the detected distro, init system and backend.
    Info,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let ctx = match &cli.root {
        Some(root) => Ctx::new(root)?,
        None => Ctx::host()?,
    };
    let registry = Registry::builtin();
    let json = cli.json;

    match cli.command.unwrap_or(Command::Tui) {
        Command::Tui => tunecraft_tui::run(&ctx, &registry),
        Command::Status { module } => status(&ctx, &registry, module.as_deref(), json),
        Command::Get { key } => get(&ctx, &registry, &key, json),
        Command::Info => info(&ctx, json),
    }
}

fn status(ctx: &Ctx, registry: &Registry, only: Option<&str>, json: bool) -> Result<()> {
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
                .filter(|r| s.current.as_ref() != Some(&r.value))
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

fn get(ctx: &Ctx, registry: &Registry, key: &str, json: bool) -> Result<()> {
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
    match &s.persisted_source {
        Some(src) => println!(
            "  saved        {} (in {})",
            show(&s.persisted),
            src.display()
        ),
        None => println!("  saved        - (no config file sets it)"),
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

fn info(ctx: &Ctx, json: bool) -> Result<()> {
    let platform = ctx.platform();
    let backend = ctx.backend().map(|b| b.name()).ok();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "platform": platform, "backend": backend }))?
        );
        return Ok(());
    }
    println!("system          {}", platform.os.pretty_name);
    println!("init            {}", platform.init);
    println!("device manager  {:?}", platform.device_manager);
    println!(
        "backend         {}",
        backend.unwrap_or("none: settings can be read but not changed")
    );
    if !ctx.is_host() {
        println!("root            {}", ctx.sysroot().display());
    }
    Ok(())
}

fn show(value: &Option<Value>) -> String {
    value.as_ref().map_or_else(|| "-".into(), Value::to_string)
}
