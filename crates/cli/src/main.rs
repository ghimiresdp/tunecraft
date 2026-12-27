mod apply;
mod get;
mod host;
mod info;
mod output;
mod revert;
mod snapshots;
mod status;
mod uninstall;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::builder::PossibleValuesParser;
use clap::{Parser, Subcommand, ValueEnum};
use tunecraft_core::{ctx::Ctx, modules::Registry, planner, state::State};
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
        Command::Status { module } => status::run(&ctx, &registry, module.as_deref(), json),
        Command::Get { key } => get::run(&ctx, &registry, &key, json),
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
            apply::run(&ctx, &plan, dry_run, yes, json)
        }
        Command::Apply { dry_run, yes } => {
            let plan = planner::plan(&ctx, &registry, &State::load(&ctx)?, &[])?;
            apply::run(&ctx, &plan, dry_run, yes, json)
        }
        Command::Revert {
            all: true,
            dry_run,
            yes,
            ..
        } => revert::run_all(&ctx, dry_run, yes, json),
        Command::Revert {
            id, dry_run, yes, ..
        } => revert::run(&ctx, id, dry_run, yes, json),
        Command::Snapshots => snapshots::run(&ctx, json),
        Command::Info => info::run(&ctx, json),
        Command::Uninstall {
            revert,
            dry_run,
            yes,
        } => uninstall::run(&ctx, revert, dry_run, yes, json),
    }
}
