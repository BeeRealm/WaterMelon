//! Crossbeam's non-lock-free `AtomicCell` uses a static lock table. Independently
//! linked native plugins have their own tables, so the lock must travel with the
//! value. This also applies to under-aligned values such as `Option<i32>`.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// A cell shared by the server and native plugins, with an embedded lock.
#[derive(Debug, Default)]
pub struct SharedCell<T>(Mutex<T>);

impl<T> SharedCell<T> {
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self(Mutex::new(value))
    }

    fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn load(&self) -> T
    where
        T: Copy,
    {
        *self.lock()
    }

    pub fn store(&self, value: T) {
        // A replaced entity may re-enter the server from its destructor.
        drop(self.swap(value));
    }

    pub fn swap(&self, value: T) -> T {
        std::mem::replace(&mut *self.lock(), value)
    }

    pub fn take(&self) -> T
    where
        T: Default,
    {
        self.swap(T::default())
    }

    pub(crate) fn compare_exchange(&self, current: T, new: T) -> Result<T, T>
    where
        T: Copy + Eq,
    {
        let mut slot = self.lock();
        if *slot == current {
            Ok(std::mem::replace(&mut *slot, new))
        } else {
            Err(*slot)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SharedCell;
    use std::sync::{Arc, Weak};
    use uuid::Uuid;

    #[test]
    fn only_one_matching_vehicle_can_claim_the_pending_uuid() {
        let id = Some(Uuid::from_u128(1));
        let pending = SharedCell::new(id);
        assert_eq!(pending.compare_exchange(Some(Uuid::nil()), None), Err(id));
        std::thread::scope(|scope| {
            let other = scope.spawn(|| pending.compare_exchange(id, None));
            let claim = pending.compare_exchange(id, None);
            let other = other.join().unwrap();
            assert!(
                matches!((claim, other), (Ok(old), Err(None)) | (Err(None), Ok(old)) if old == id)
            );
        });
    }

    #[test]
    fn replaced_value_can_reenter_the_cell_on_drop() {
        struct Owner(Weak<SharedCell<Option<Owner>>>);
        impl Drop for Owner {
            fn drop(&mut self) {
                let cell = self.0.upgrade().unwrap();
                assert!(cell.0.try_lock().unwrap().is_none());
            }
        }

        let cell = Arc::new(SharedCell::new(None));
        cell.store(Some(Owner(Arc::downgrade(&cell))));
        cell.store(None);
    }
}
