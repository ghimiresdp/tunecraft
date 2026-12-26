//! Tuning modules. Each one owns a group of settings under one key prefix.

pub mod fstrim;
pub mod memory;
pub mod zram;

use std::collections::BTreeMap;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::model::{Intent, SettingSpec, SettingState, Support, Value};
use crate::state::State;

pub trait Module: Send + Sync {
    /// Key prefix, e.g. `memory` for `memory.swappiness`.
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    fn specs(&self) -> &'static [SettingSpec];

    /// Whether the module can be used on this system.
    fn detect(&self, ctx: &Ctx) -> Support;

    /// Current, saved, default and recommended values of every setting.
    fn read(&self, ctx: &Ctx, state: &State) -> Result<Vec<SettingState>>;

    /// What has to be true for the given managed settings, independent of the
    /// init system. Receives every managed setting of this module, not only
    /// the ones that changed. Values are already checked against the spec.
    fn intents(&self, ctx: &Ctx, managed: &BTreeMap<String, Value>) -> Result<Vec<Intent>>;
}

pub struct Registry {
    modules: Vec<Box<dyn Module>>,
}

impl Registry {
    pub fn builtin() -> Self {
        Self {
            modules: vec![
                Box::new(memory::Memory),
                Box::new(zram::Zram),
                Box::new(fstrim::Fstrim),
            ],
        }
    }

    pub fn modules(&self) -> impl Iterator<Item = &dyn Module> {
        self.modules.iter().map(|m| m.as_ref())
    }

    pub fn module(&self, id: &str) -> Option<&dyn Module> {
        self.modules().find(|m| m.id() == id)
    }

    pub fn spec(&self, key: &str) -> Result<(&dyn Module, &'static SettingSpec)> {
        let unknown = || Error::UnknownSetting(key.to_owned());
        let (id, _) = key.split_once('.').ok_or_else(unknown)?;
        let module = self.module(id).ok_or_else(unknown)?;
        let spec = module
            .specs()
            .iter()
            .find(|s| s.key == key)
            .ok_or_else(unknown)?;
        Ok((module, spec))
    }
}
