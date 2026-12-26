//! Saving an edit: directly when this process may write the files, otherwise
//! by handing the terminal to `sudo tune set`.

use std::io;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{Clear, ClearType, EnterAlternateScreen, enable_raw_mode};
use ratatui::{DefaultTerminal, Terminal};
use tunecraft_core::{
    ctx::Ctx,
    executor::{self, HostRunner, RecordingRunner, Runner},
    planner::Plan,
};

pub fn needs_sudo(ctx: &Ctx) -> bool {
    ctx.is_host() && !rustix::process::geteuid().is_root()
}

/// Apply as this user: root on the host, anyone on a `--root` folder.
pub fn in_process(ctx: &Ctx, plan: &Plan) -> Result<String, String> {
    let runner: Box<dyn Runner> = if ctx.is_host() {
        Box::new(HostRunner)
    } else {
        Box::new(RecordingRunner::default())
    };
    executor::apply(ctx, plan, runner.as_ref())
        .map(|_| saved(plan))
        .map_err(|e| e.to_string())
}

/// Leave the TUI, run `sudo tune set key=value --yes` so sudo can ask for the
/// password, and come back. The root process gets only the assignments and
/// plans again itself. The outer error means the terminal is unusable.
pub fn with_sudo(terminal: &mut DefaultTerminal, plan: &Plan) -> Result<Result<String, String>> {
    // Ctrl+C at the password prompt reaches this process too. Catching it
    // cancels only sudo; children still start with the default behaviour.
    signal_hook::flag::register(
        signal_hook::consts::SIGINT,
        Arc::new(AtomicBool::new(false)),
    )?;

    execute!(io::stdout(), DisableMouseCapture)?;
    ratatui::restore();
    terminal.show_cursor()?;

    let result = run_sudo(plan);
    if let Err(err) = &result {
        // Leave sudo's own messages on screen until they have been read.
        eprintln!("\n{err}. Press Enter to go back to Tunecraft.");
        let _ = io::stdin().read_line(&mut String::new());
    }

    enable_raw_mode()?;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        Clear(ClearType::All),
        EnableMouseCapture
    )?;
    // Empty buffers make the next draw repaint everything. `clear` would do
    // too, but it fails on terminals that do not report the cursor position.
    *terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    Ok(result)
}

fn run_sudo(plan: &Plan) -> Result<String, String> {
    let tune = std::env::current_exe().map_err(|e| format!("Cannot find the tune binary: {e}"))?;
    println!("Saving {} needs root.", assignments(plan).join(" "));
    let status = Command::new("sudo")
        .arg("--")
        .arg(tune)
        .arg("set")
        .args(assignments(plan))
        .arg("--yes")
        .status()
        .map_err(|e| format!("Not saved: could not run sudo: {e}"))?;
    if status.success() {
        Ok(saved(plan))
    } else {
        Err("Not saved: `sudo tune set` was cancelled or failed".into())
    }
}

fn assignments(plan: &Plan) -> Vec<String> {
    plan.changes
        .iter()
        .map(|c| format!("{}={}", c.key, c.value))
        .collect()
}

fn saved(plan: &Plan) -> String {
    let mut text = format!(
        "Saved {}. Undo with `tune revert`.",
        assignments(plan).join(" ")
    );
    for note in &plan.notes {
        text.push(' ');
        text.push_str(note);
    }
    text
}
