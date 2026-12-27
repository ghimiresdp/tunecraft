//! Core of Tunecraft: the settings model, tuning modules, init-system backends,
//! the planner and the executor.
//!
//! The flow is always the same, whichever frontend (CLI, TUI, later a GUI)
//! drives it:
//!
//! 1. [`modules::Module::read`] reports each setting's running value, saved
//!    value, default and recommendation.
//! 2. [`planner::plan`] merges requested changes into the managed
//!    [`state::State`], asks every module for init-neutral [`model::Intent`]s,
//!    and lets the [`platform::Backend`] for the detected init system turn them
//!    into concrete [`model::Op`]s. Ops that would change nothing are dropped.
//! 3. [`executor::apply`] validates the ops, takes a [`snapshot`], and runs them.
//!
//! Modules never touch the filesystem or call init tools directly. That keeps
//! them testable against a fake root ([`ctx::Ctx`]) and keeps every
//! init-system difference inside a backend.

pub mod about;
pub mod ctx;
pub mod error;
pub mod executor;
pub mod model;
pub mod modules;
pub mod planner;
pub mod platform;
pub mod snapshot;
pub mod state;
pub mod sysctl;
pub mod undo_all;
pub mod zram;

pub use error::{Error, Result};
