//! Process-local, non-wrapping epoch allocation for native scoped owners.
//! The owner mutex remains the synchronization boundary for session state.
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_epoch() -> Result<u64, String> {
    reserve(&NEXT_EPOCH)
}

fn reserve(next: &AtomicU64) -> Result<u64, String> {
    // try_update is the direct replacement for fetch_update, stable since
    // Rust 1.95 (below our 1.97.1 MSRV). No change to ordering or overflow.
    next.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| "native owner epoch exhausted".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, sync::Arc, thread};

    #[test]
    fn starts_at_one_and_returns_previous_value() {
        let n = AtomicU64::new(1);
        assert_eq!(reserve(&n).unwrap(), 1);
        assert_eq!(reserve(&n).unwrap(), 2);
        assert_eq!(n.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn exhaustion_is_terminal_and_never_wraps() {
        let n = AtomicU64::new(u64::MAX - 1);
        assert_eq!(reserve(&n).unwrap(), u64::MAX - 1);
        for _ in 0..3 {
            assert_eq!(reserve(&n).unwrap_err(), "native owner epoch exhausted");
            assert_eq!(n.load(Ordering::Relaxed), u64::MAX);
        }
    }

    #[test]
    fn concurrent_reservations_are_unique() {
        let n = Arc::new(AtomicU64::new(1));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let n = Arc::clone(&n);
                thread::spawn(move || (0..1000).map(|_| reserve(&n).unwrap()).collect::<Vec<_>>())
            })
            .collect();
        let epochs: BTreeSet<_> = handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect();
        assert_eq!(epochs.len(), 8000);
        assert_eq!(epochs.first(), Some(&1));
        assert_eq!(epochs.last(), Some(&8000));
        assert_eq!(n.load(Ordering::Relaxed), 8001);
    }

    #[test]
    fn public_allocator_advances_monotonically() {
        let first = next_epoch().unwrap();
        let second = next_epoch().unwrap();
        assert!(first > 0 && second > first);
    }
}
