//! Snapshots shared between the server and independently linked native plugins.
//!
//! Each library has its own `ArcSwap` reader registry. A writer in another library
//! cannot see those readers, even during `load_full`. Keep the synchronization
//! in the shared object and acquire a strong reference before releasing it.

use std::ops::Deref;
use std::sync::{Arc, PoisonError, RwLock};

/// A replaceable shared reference. Readers own their snapshot across suspension.
pub type SharedArc<T> = SnapshotCell<Arc<T>>;

/// A replaceable shared reference that can also be absent.
pub type SharedArcOption<T> = SnapshotCell<Option<Arc<T>>>;

#[derive(Debug, Default)]
pub struct SnapshotCell<P>(RwLock<P>);

/// Retains the pointer dereference semantics of the native API without a lock guard.
#[derive(Debug)]
pub struct Snapshot<P>(P);

impl<P> Deref for Snapshot<P> {
    type Target = P;

    fn deref(&self) -> &P {
        &self.0
    }
}

impl<P> From<P> for SnapshotCell<P> {
    fn from(value: P) -> Self {
        Self::new(value)
    }
}

impl<P> SnapshotCell<P> {
    #[must_use]
    pub const fn new(value: P) -> Self {
        Self(RwLock::new(value))
    }

    pub fn store(&self, value: P) {
        // Destructors may re-enter the server. Release the lock before dropping the old value.
        let old = {
            let mut slot = self.0.write().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *slot, value)
        };
        drop(old);
    }
}

impl<P: Clone> SnapshotCell<P> {
    #[must_use]
    pub fn load(&self) -> Snapshot<P> {
        Snapshot(self.load_full())
    }

    #[must_use]
    pub fn load_full(&self) -> P {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl<T> SharedArcOption<T> {
    #[must_use]
    pub const fn empty() -> Self {
        Self::new(None)
    }
}

impl<T> SharedArc<T> {
    #[must_use]
    pub fn from_pointee(value: T) -> Self {
        Self::new(Arc::new(value))
    }

    /// Publish an update and return the replaced snapshot. As with `ArcSwap`, a
    /// competing publication may cause the closure to run again. No lock is
    /// held while computing the update, including callbacks into plugins.
    pub fn rcu<R: Into<Arc<T>>>(&self, mut update: impl FnMut(&Arc<T>) -> R) -> Arc<T> {
        loop {
            let current = self.load_full();
            let next = update(&current).into();
            let mut slot = self.0.write().unwrap_or_else(PoisonError::into_inner);
            if Arc::ptr_eq(&slot, &current) {
                return std::mem::replace(&mut *slot, next);
            }
            drop(slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reentrant_publication_retries_without_losing_an_update() {
        let cell = SharedArc::from_pointee(vec![1]);
        let first = cell.load();
        let replaced = cell.rcu(|current| {
            if current.len() == 1 {
                cell.store(Arc::new(vec![1, 2]));
            }
            let mut next = (**current).clone();
            next.push(3);
            next
        });
        assert_eq!(first.as_slice(), &[1]);
        assert_eq!(replaced.as_slice(), &[1, 2]);
        assert_eq!(cell.load().as_slice(), &[1, 2, 3]);
    }
}
