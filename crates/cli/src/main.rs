mod uninstall;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use anstyle::{AnsiColor, Style};
use anyhow::{Context, Result, bail};
use clap::builder::PossibleValuesParser;
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::json;
use tunecraft_core::{
    about::About,
    ctx::Ctx,
    executor::{self, HostRunner, RecordingRunner, Runner},
    model::{Op, SettingState, Value},
    modules::Registry,
    planner::{self, Plan},
    snapshot,
    state::State,
    undo_all,
};
use tunecraft_tui::Theme;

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

    /// Use colours: `auto` only on a terminal (and not with NO_COLOR set).
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto")]
    color: Color,

    /// Colour theme of the terminal UI, instead of the one in
    /// ~/.config/tunecraft/config.toml.
    #[arg(long, value_name = "NAME", value_parser = PossibleValuesParser::new(Theme::names()))]
    theme: Option<String>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Color {
    Auto,
    Always,
    Never,
}

#[derive(Subcommand)]
enum Command {
    /// Open the terminal UI (the default with no command).
    Tui,
    /// Show every setting, or the settings of one module.
    Status { module: Option<String> },
    /// Show one setting in detail.
    Get { key: String },
    /// Change settings, e.g. `tune set memory.swappiness=180`.
    Set {
        #[arg(required = true, value_name = "KEY=VALUE")]
        assignments: Vec<String>,
        /// Show the plan without applying it.
        #[arg(long)]
        dry_run: bool,
        /// Apply without asking.
        #[arg(short, long)]
        yes: bool,
    },
    /// Apply all managed settings again, fixing anything that drifted.
    Apply {
        #[arg(long)]
        dry_run: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Restore a snapshot (the latest if no id is given).
    Revert {
        id: Option<String>,
        /// Undo everything, back to the values from before Tunecraft.
        #[arg(long, conflicts_with = "id")]
        all: bool,
        /// Show what would be restored, as a diff, without restoring it.
        #[arg(long)]
        dry_run: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// List snapshots.
    Snapshots,
    /// Show the system (distro, kernel, init, swap, zram) and Tunecraft's
    /// version and backend.
    #[command(visible_alias = "about")]
    Info,
    /// Remove Tunecraft. Your settings stay as they are unless you pass
    /// --revert.
    Uninstall {
        /// Also restore the values from before Tunecraft and delete all
        /// snapshots.
        #[arg(long)]
        revert: bool,
        /// Show what would be restored and deleted, without doing it.
        #[arg(long)]
        dry_run: bool,
        /// Uninstall without asking.
        #[arg(short, long)]
        yes: bool,
    },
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
    match cli.color {
        Color::Auto => anstream::ColorChoice::Auto,
        Color::Always => anstream::ColorChoice::Always,
        Color::Never => anstream::ColorChoice::Never,
    }
    .write_global();
    let ctx = match &cli.root {
        Some(root) => Ctx::new(root)?,
        None => Ctx::host()?,
    };
    let registry = Registry::builtin();
    let json = cli.json;

    match cli.command.unwrap_or(Command::Tui) {
        Command::Tui => {
            let no_color = match cli.color {
                Color::Auto => std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
                Color::Always => false,
                Color::Never => true,
            };
            let theme = Theme::choose(cli.theme.as_deref(), no_color)?;
            tunecraft_tui::run(&ctx, &registry, theme)
        }
        Command::Status { module } => status(&ctx, &registry, module.as_deref(), json),
        Command::Get { key } => get(&ctx, &registry, &key, json),
        Command::Set {
            assignments,
            dry_run,
            yes,
        } => {
            let changes = assignments
                .iter()
                .map(|a| planner::parse_assignment(&registry, a))
                .collect::<Result<Vec<_>, _>>()?;
            let plan = planner::plan(&ctx, &registry, &State::load(&ctx)?, &changes)?;
            execute(&ctx, &plan, dry_run, yes, json)
        }
        Command::Apply { dry_run, yes } => {
            let plan = planner::plan(&ctx, &registry, &State::load(&ctx)?, &[])?;
            execute(&ctx, &plan, dry_run, yes, json)
        }
        Command::Revert {
            all: true,
            dry_run,
            yes,
            ..
        } => revert_all(&ctx, dry_run, yes, json),
        Command::Revert {
            id, dry_run, yes, ..
        } => revert(&ctx, id, dry_run, yes, json),
        Command::Snapshots => snapshots(&ctx, json),
        Command::Info => info(&ctx, json),
        Command::Uninstall {
            revert,
            dry_run,
            yes,
        } => uninstall::run(&ctx, revert, dry_run, yes, json),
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

fn execute(ctx: &Ctx, plan: &Plan, dry_run: bool, yes: bool, json: bool) -> Result<()> {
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

/// Runs programs on the host; only prints them with `--root`.
fn runner(ctx: &Ctx) -> Box<dyn Runner> {
    if ctx.is_host() {
        Box::new(HostRunner)
    } else {
        Box::new(RecordingRunner {
            echo: true,
            ..Default::default()
        })
    }
}

fn print_notes(plan: &Plan) {
    for note in &plan.notes {
        println!("Note: {note}");
    }
}

fn revert(ctx: &Ctx, id: Option<String>, dry_run: bool, yes: bool, json: bool) -> Result<()> {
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

fn revert_all(ctx: &Ctx, dry_run: bool, yes: bool, json: bool) -> Result<()> {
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

fn snapshots(ctx: &Ctx, json: bool) -> Result<()> {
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

fn info(ctx: &Ctx, json: bool) -> Result<()> {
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

/// Print each op as `planner::describe` words it, indented, with its diff
/// lines coloured: removed red, added green, hunk headers cyan.
fn print_ops(ctx: &Ctx, ops: &[Op]) -> Result<()> {
    for op in ops {
        for line in planner::describe(ctx, op)?.lines() {
            let style = diff_style(line);
            anstream::println!("  {style}{line}{style:#}");
        }
    }
    Ok(())
}

fn diff_style(line: &str) -> Style {
    // `describe` always names the two sides `a/...` and `b/...`, which tells
    // a file header apart from a removed line that starts with `--`.
    if line.starts_with("--- a/") || line.starts_with("+++ b/") {
        Style::new().bold()
    } else if line.starts_with("@@") {
        AnsiColor::Cyan.on_default()
    } else if line.starts_with('-') {
        AnsiColor::Red.on_default()
    } else if line.starts_with('+') {
        AnsiColor::Green.on_default()
    } else {
        Style::new()
    }
}

fn require_root(ctx: &Ctx) -> Result<()> {
    if ctx.is_host() && !rustix::process::geteuid().is_root() {
        bail!("changing system settings needs root; run the same command with sudo");
    }
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("not asking for confirmation without a terminal; pass --yes");
    }
    eprint!("{question} [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

fn show(value: &Option<Value>) -> String {
    value.as_ref().map_or_else(|| "-".into(), Value::to_string)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_style_colours_only_diff_lines() {
        let red = AnsiColor::Red.on_default();
        let green = AnsiColor::Green.on_default();
        assert_eq!(
            diff_style("--- a/etc/sysctl.d/99-tunecraft.conf"),
            Style::new().bold()
        );
        assert_eq!(
            diff_style("+++ b/etc/sysctl.d/99-tunecraft.conf"),
            Style::new().bold()
        );
        assert_eq!(diff_style("@@ -1,3 +1,3 @@"), AnsiColor::Cyan.on_default());
        assert_eq!(diff_style("-vm.swappiness = 60"), red);
        assert_eq!(diff_style("+vm.swappiness = 180"), green);
        // A removed line that itself starts with `--` is still a removal.
        assert_eq!(diff_style("--- not a header"), red);
        assert_eq!(diff_style(" vm.page-cluster = 0"), Style::new());
        assert_eq!(
            diff_style("set /proc/sys/vm/swappiness 60 -> 180 (now)"),
            Style::new()
        );
    }
}
