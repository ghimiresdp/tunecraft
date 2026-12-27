//! What every command that changes the system needs before it runs: root, a
//! yes from the user, and something to run programs with.

use std::io::{self, IsTerminal, Write};

use anyhow::{Result, bail};
use tunecraft_core::{
    ctx::Ctx,
    executor::{HostRunner, RecordingRunner, Runner},
};

/// Runs programs on the host; only prints them with `--root`.
pub fn runner(ctx: &Ctx) -> Box<dyn Runner> {
    if ctx.is_host() {
        Box::new(HostRunner)
    } else {
        Box::new(RecordingRunner {
            echo: true,
            ..Default::default()
        })
    }
}

pub fn require_root(ctx: &Ctx) -> Result<()> {
    if ctx.is_host() && !rustix::process::geteuid().is_root() {
        bail!("changing system settings needs root; run the same command with sudo");
    }
    Ok(())
}

pub fn confirm(question: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("not asking for confirmation without a terminal; pass --yes");
    }
    eprint!("{question} [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}
