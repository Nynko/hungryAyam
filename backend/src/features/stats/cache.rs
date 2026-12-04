use std::{
    future::Future,
    sync::{Arc, Mutex, MutexGuard},
};

use super::RestaurantTopOrders;

type Value = Arc<Vec<RestaurantTopOrders>>;

/// Keeps the statistics in memory until something changes them.
///
/// Changes are announced by the database, so nothing is kept unless the
/// listener (see `features::live`) is connected: without it, statistics are
/// recalculated every time rather than possibly outdated.
#[derive(Clone, Default)]
pub struct StatsCache(Arc<Inner>);

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    /// Held while calculating, so that simultaneous requests share one result.
    calculating: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct State {
    enabled: bool,
    /// Incremented by each invalidation.
    generation: u64,
    value: Option<Value>,
}

impl StatsCache {
    /// Start (or stop) keeping results. Always drops the current one.
    pub fn set_enabled(&self, enabled: bool) {
        self.state().enabled = enabled;
        self.invalidate();
    }

    pub fn invalidate(&self) {
        let mut state = self.state();
        state.generation += 1;
        state.value = None;
    }

    pub async fn get_or_calculate<E, F>(&self, calculate: impl FnOnce() -> F) -> Result<Value, E>
    where
        F: Future<Output = Result<Vec<RestaurantTopOrders>, E>>,
    {
        if let Some(value) = self.cached() {
            return Ok(value);
        }
        let _calculating = self.0.calculating.lock().await;
        // Another request may have just calculated it
        if let Some(value) = self.cached() {
            return Ok(value);
        }

        let generation = self.state().generation;
        let value = Arc::new(calculate().await?);
        let mut state = self.state();
        // If something changed in the meantime, the result may already be outdated
        if state.enabled && state.generation == generation {
            state.value = Some(value.clone());
        }
        Ok(value)
    }

    fn cached(&self) -> Option<Value> {
        self.state().value.clone()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().expect("stats cache lock poisoned")
    }
}
