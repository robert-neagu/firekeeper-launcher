//! The registry of modules, filled at startup.

use std::sync::Arc;

use crate::{CatalogSource, Error, Result, Runner, SaveLocator, StorageBackend};

/// Every registered module, grouped by the trait it implements.
///
/// Modules keep their registration order. For save locators the order
/// matters: detection asks each one in turn and takes the first answer.
#[derive(Default)]
pub struct Registry {
    storage: Vec<Arc<dyn StorageBackend>>,
    locators: Vec<Arc<dyn SaveLocator>>,
    catalogs: Vec<Arc<dyn CatalogSource>>,
    runners: Vec<Arc<dyn Runner>>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a storage backend. Fails if its ID is taken.
    pub fn register_storage(&mut self, module: Arc<dyn StorageBackend>) -> Result<()> {
        insert(&mut self.storage, module, |m| m.id())
    }

    /// Registers a save locator. Fails if its ID is taken.
    pub fn register_locator(&mut self, module: Arc<dyn SaveLocator>) -> Result<()> {
        insert(&mut self.locators, module, |m| m.id())
    }

    /// Registers a catalog source. Fails if its ID is taken.
    pub fn register_catalog(&mut self, module: Arc<dyn CatalogSource>) -> Result<()> {
        insert(&mut self.catalogs, module, |m| m.id())
    }

    /// Registers a runner. Fails if its ID is taken.
    pub fn register_runner(&mut self, module: Arc<dyn Runner>) -> Result<()> {
        insert(&mut self.runners, module, |m| m.id())
    }

    /// The storage backend with this ID.
    pub fn storage(&self, id: &str) -> Option<Arc<dyn StorageBackend>> {
        find(&self.storage, id, |m| m.id())
    }

    /// The save locator with this ID.
    pub fn locator(&self, id: &str) -> Option<Arc<dyn SaveLocator>> {
        find(&self.locators, id, |m| m.id())
    }

    /// The catalog source with this ID.
    pub fn catalog(&self, id: &str) -> Option<Arc<dyn CatalogSource>> {
        find(&self.catalogs, id, |m| m.id())
    }

    /// The runner with this ID.
    pub fn runner(&self, id: &str) -> Option<Arc<dyn Runner>> {
        find(&self.runners, id, |m| m.id())
    }

    /// Every storage backend, in registration order.
    pub fn storages(&self) -> &[Arc<dyn StorageBackend>] {
        &self.storage
    }

    /// Every save locator, in registration order.
    pub fn locators(&self) -> &[Arc<dyn SaveLocator>] {
        &self.locators
    }

    /// Every catalog source, in registration order.
    pub fn catalogs(&self) -> &[Arc<dyn CatalogSource>] {
        &self.catalogs
    }

    /// Every runner, in registration order.
    pub fn runners(&self) -> &[Arc<dyn Runner>] {
        &self.runners
    }
}

fn insert<T: ?Sized>(
    list: &mut Vec<Arc<T>>,
    module: Arc<T>,
    id: impl Fn(&T) -> &'static str,
) -> Result<()> {
    let new_id = id(&module);
    if list.iter().any(|m| id(m) == new_id) {
        return Err(Error::DuplicateId(new_id.to_owned()));
    }
    list.push(module);
    Ok(())
}

fn find<T: ?Sized>(
    list: &[Arc<T>],
    wanted: &str,
    id: impl Fn(&T) -> &'static str,
) -> Option<Arc<T>> {
    list.iter().find(|m| id(m) == wanted).cloned()
}
