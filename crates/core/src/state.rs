//! The managed state: every setting Tunecraft owns, and its wanted value.
//!
//! This file is the source of truth. The files Tunecraft writes (sysctl.d,
//! tmpfiles.d, ...) are rendered from it, which makes `tune apply`
//! idempotent and lets a profile be copied to another machine.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::Value;

pub const STATE_FILE: &str = "/etc/tunecraft/state.toml";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub settings: BTreeMap<String, Value>,
}

impl State {
    pub fn load(ctx: &Ctx) -> Result<Self> {
        match ctx.read(STATE_FILE)? {
            None => Ok(Self::default()),
            Some(text) => toml::from_str(&text).map_err(|e| Error::State(e.to_string())),
        }
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string(self).map_err(|e| Error::State(e.to_string()))
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.settings.get(key)
    }

    /// The managed settings of one module.
    pub fn for_module(&self, module: &str) -> BTreeMap<String, Value> {
        let prefix = format!("{module}.");
        self.settings
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }
}
