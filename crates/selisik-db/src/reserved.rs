use crate::{Error, Result, TabId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// Connections that belong to a tab, so that a transaction can stay open.
pub(crate) struct Reserved<C> {
    max: usize,
    tabs: Mutex<HashMap<TabId, Arc<AsyncMutex<C>>>>,
}

impl<C> Reserved<C> {
    pub fn new(max: usize) -> Self {
        Self {
            max,
            tabs: Mutex::default(),
        }
    }

    fn tabs(&self) -> MutexGuard<'_, HashMap<TabId, Arc<AsyncMutex<C>>>> {
        self.tabs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check(&self, tabs: &HashMap<TabId, Arc<AsyncMutex<C>>>, tab: TabId) -> Result<()> {
        if tabs.contains_key(&tab) {
            return Err(Error::AlreadyReserved);
        }
        if tabs.len() >= self.max {
            return Err(Error::MaxReserved);
        }
        Ok(())
    }

    pub async fn add(&self, tab: TabId, open: impl Future<Output = Result<C>>) -> Result<()> {
        self.check(&self.tabs(), tab)?;
        let connection = open.await?;
        let mut tabs = self.tabs();
        // Another tab may have been faster.
        self.check(&tabs, tab)?;
        tabs.insert(tab, Arc::new(AsyncMutex::new(connection)));
        Ok(())
    }

    pub fn has(&self, tab: TabId) -> bool {
        self.tabs().contains_key(&tab)
    }

    /// The tab's connection, once nothing else uses it.
    pub async fn get(&self, tab: Option<TabId>) -> Option<OwnedMutexGuard<C>> {
        let connection = self.tabs().get(&tab?).cloned()?;
        Some(connection.lock_owned().await)
    }

    pub async fn remove(&self, tab: TabId) -> Option<OwnedMutexGuard<C>> {
        let connection = self.tabs().remove(&tab)?;
        Some(connection.lock_owned().await)
    }

    pub fn clear(&self) {
        self.tabs().clear();
    }
}
