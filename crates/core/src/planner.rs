//! Turns requested changes into a list of ops, and describes them for people.

use serde::Serialize;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::{Op, Support, Value};
use crate::modules::Registry;
use crate::state::{STATE_FILE, State};
use crate::zram;

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub key: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub changes: Vec<Change>,
    /// Only ops that change something.
    pub ops: Vec<Op>,
    /// What the user should know about the plan, e.g. why a part of it has to
    /// wait for the next boot.
    pub notes: Vec<String>,
    /// The managed state after the plan is applied.
    pub state: State,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Short description, stored with the snapshot.
    pub fn label(&self) -> String {
        if self.changes.is_empty() {
            return "reapply managed settings".into();
        }
        let parts: Vec<String> = self
            .changes
            .iter()
            .map(|c| format!("{}={}", c.key, c.value))
            .collect();
        format!("set {}", parts.join(" "))
    }
}

/// Parse `key=value`, checking the key and value against the setting's spec.
pub fn parse_assignment(registry: &Registry, raw: &str) -> Result<Change> {
    let (key, value) = raw
        .split_once('=')
        .ok_or_else(|| Error::BadAssignment(raw.to_owned()))?;
    let key = key.trim();
    let (_, spec) = registry.spec(key)?;
    let value = spec
        .kind
        .parse(value)
        .map_err(|reason| Error::InvalidValue {
            key: key.to_owned(),
            reason,
        })?;
    Ok(Change {
        key: key.to_owned(),
        value,
    })
}

/// Plan the given changes on top of the current managed state. With no
/// changes, the plan re-applies the managed state and fixes any drift.
pub fn plan(ctx: &Ctx, registry: &Registry, current: &State, changes: &[Change]) -> Result<Plan> {
    let backend = ctx.backend()?;

    let mut state = current.clone();
    for change in changes {
        let (module, spec) = registry.spec(&change.key)?;
        spec.kind
            .check(&change.value)
            .map_err(|reason| Error::InvalidValue {
                key: change.key.clone(),
                reason,
            })?;
        match module.detect(ctx) {
            Support::Supported => {}
            other => {
                return Err(Error::Unsupported {
                    module: module.id().to_owned(),
                    reason: other.to_string(),
                });
            }
        }
        state
            .settings
            .insert(change.key.clone(), change.value.clone());
    }

    let mut intents = Vec::new();
    for module in registry.modules() {
        let managed = state.for_module(module.id());
        if !managed.is_empty() {
            intents.extend(module.intents(ctx, &managed)?);
        }
    }

    let mut ops = backend.lower(ctx, &intents)?;
    ops.push(if state.settings.is_empty() {
        Op::RemoveFile {
            path: STATE_FILE.into(),
        }
    } else {
        Op::WriteFile {
            path: STATE_FILE.into(),
            contents: state.to_toml()?,
        }
    });

    let mut needed = Vec::with_capacity(ops.len());
    for op in ops {
        if !is_noop(ctx, &op)? {
            needed.push(op);
        }
    }

    // Do not fail here: the setting can still be saved, and a busy zram must
    // not get in the way of changing something else.
    let mut notes = Vec::new();
    let restarts_zram = |op: &Op| matches!(op, Op::SetZram { .. });
    if needed.iter().any(restarts_zram)
        && let Some(why) = zram::restart_blocker(ctx)?
    {
        needed.retain(|op| !restarts_zram(op));
        notes.push(format!(
            "zram is not restarted now: {why}. Its saved settings apply at the next boot, or with `sudo tune apply` once more memory is free."
        ));
    }

    // Nor may a service that was masked or removed later.
    let mut ops = Vec::with_capacity(needed.len());
    for op in needed {
        match service_blocker(ctx, &op)? {
            Some(why) => notes.push(why),
            None => ops.push(op),
        }
    }

    Ok(Plan {
        changes: changes.to_vec(),
        ops,
        notes,
        state,
    })
}

/// Whether the op would leave the system as it is.
pub(crate) fn is_noop(ctx: &Ctx, op: &Op) -> Result<bool> {
    Ok(match op {
        Op::WriteFile { path, contents } => ctx.read(path)?.as_deref() == Some(contents.as_str()),
        Op::RemoveFile { path } => !ctx.exists(path),
        Op::WriteKernelParam { path, value } => {
            ctx.read_trimmed(path)?.as_deref() == Some(value.trim())
        }
        Op::SetService {
            service,
            enabled,
            running,
        } => ctx
            .backend()?
            .service(ctx, *service)?
            .matches(*enabled, *running),
        Op::SetZram { device } => zram::matches(&zram::live(ctx)?, device),
    })
}

/// Why the op cannot turn a service on, if it wants to and cannot.
pub(crate) fn service_blocker(ctx: &Ctx, op: &Op) -> Result<Option<String>> {
    match op {
        Op::SetService {
            service,
            enabled,
            running,
        } if *enabled || *running => Ok(ctx.backend()?.service(ctx, *service)?.blocker()),
        _ => Ok(None),
    }
}

/// `on` or `off`, or how now and the next boot differ.
pub(crate) fn describe_service(enabled: bool, running: Option<bool>) -> &'static str {
    match (enabled, running.unwrap_or(enabled)) {
        (true, true) => "on",
        (false, false) => "off",
        (true, false) => "on at boot but stopped now",
        (false, true) => "off at boot but running now",
    }
}

/// A human-readable description of one op, with a diff for file changes.
pub fn describe(ctx: &Ctx, op: &Op) -> Result<String> {
    Ok(match op {
        Op::WriteFile { path, contents } => {
            let old = ctx.read(path)?.unwrap_or_default();
            let verb = if old.is_empty() { "create" } else { "update" };
            format!(
                "{verb} {}\n{}",
                path.display(),
                diff(&old, contents, &path.display().to_string())
            )
        }
        Op::RemoveFile { path } => {
            let old = ctx.read(path)?.unwrap_or_default();
            format!(
                "remove {}\n{}",
                path.display(),
                diff(&old, "", &path.display().to_string())
            )
        }
        Op::WriteKernelParam { path, value } => {
            let old = ctx.read_trimmed(path)?.unwrap_or_else(|| "?".into());
            format!("set {} {old} -> {value} (now)", path.display())
        }
        Op::SetService {
            service,
            enabled,
            running,
        } => {
            let old = ctx.backend()?.service(ctx, *service)?;
            format!(
                "set {} {} -> {}{}",
                old.name,
                describe_service(old.enabled(), old.running),
                describe_service(*enabled, Some(*running)),
                if enabled == running {
                    " (now and at boot)"
                } else {
                    ""
                }
            )
        }
        Op::SetZram { device } => format!(
            "restart zram0: {} -> {} (now)",
            zram::describe(&zram::live(ctx)?),
            zram::describe(device)
        ),
    })
}

fn diff(old: &str, new: &str, name: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(2)
        .header(&format!("a{name}"), &format!("b{name}"))
        .to_string()
}
