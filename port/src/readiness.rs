//! r9 read-readiness subscriptions. This is new device integration, not
//! a port of a Plan 9 syscall. A waiter owns its own Rendez; mutations
//! publish a change before waking all registered waiters. Local files
//! do not poll or read; the current external NIC is explicitly polled
//! by WAITREAD elsewhere, only to advance its native packet input.
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::dat::Rendez;
use crate::error::EINUSE;
use crate::mcslock::{Lock, LockNode};

const MAX_WAITERS: usize = 64;

struct Waiter {
    changed: AtomicBool,
    rendez: Rendez,
}

type Waiters = Lock<[Option<Arc<Waiter>>; MAX_WAITERS]>;
#[cfg(not(test))]
static WAITERS: Waiters = Lock::new("read readiness", [const { None }; MAX_WAITERS]);
#[cfg(test)]
std::thread_local! {
    static WAITERS: Waiters = const { Lock::new("read readiness", [const { None }; MAX_WAITERS]) };
}

fn with_waiters<R>(f: impl FnOnce(&Waiters) -> R) -> R {
    core::cfg_select! {
        test => WAITERS.with(f),
        _ => f(&WAITERS),
    }
}

/// Register before the first scan. Each scan resets the notification flag
/// before inspecting device state; a concurrent change then either appears
/// in the scan or prevents the following sleep from blocking.
pub(crate) struct Watch(Arc<Waiter>);

impl Watch {
    pub(crate) fn new() -> crate::Result<Self> {
        let waiter = Arc::new(Waiter { changed: AtomicBool::new(false), rendez: Rendez::new() });
        with_waiters(|waiters| {
            let node = LockNode::new();
            let mut entries = waiters.ilock(&node);
            let slot = entries.iter_mut().find(|s| s.is_none()).ok_or(EINUSE)?;
            *slot = Some(waiter.clone());
            Ok(Self(waiter))
        })
    }

    pub(crate) fn begin_scan(&self) {
        self.0.changed.store(false, Ordering::Release);
    }

    pub(crate) fn changed(&self) -> bool {
        self.0.changed.load(Ordering::Acquire)
    }

    pub(crate) fn rendez(&self) -> &Rendez {
        &self.0.rendez
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        with_waiters(|waiters| {
            let node = LockNode::new();
            let mut entries = waiters.ilock(&node);
            let slot = entries
                .iter_mut()
                .find(|s| s.as_ref().is_some_and(|w| Arc::ptr_eq(w, &self.0)))
                .expect("registered read waiter");
            *slot = None;
        });
    }
}

/// Called after publishing data or closure under the queue lock, before
/// a writer can sleep for flow control. The bounded broadcast is intentionally
/// simple on r9's uniprocessor; the predicate takes no registry/device lock.
pub(crate) fn notify() {
    let wake = |waiters: &Waiters| {
        let node = LockNode::new();
        let entries = waiters.ilock(&node);
        for waiter in entries.iter().flatten() {
            waiter.changed.store(true, Ordering::Release);
            waiter.rendez.wakeup();
        }
    };
    // Host tests can drop their device queues during TLS teardown,
    // when no process is waiting and the registry may be destroyed.
    #[cfg(test)]
    let _ = WAITERS.try_with(wake);
    #[cfg(not(test))]
    wake(&WAITERS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_precedes_scan_and_notifications_stay_latched() {
        let a = Watch::new().unwrap();
        let b = Watch::new().unwrap();
        a.begin_scan();
        b.begin_scan();
        notify();
        assert!(a.changed() && b.changed());
        a.begin_scan();
        assert!(!a.changed() && b.changed());
        notify();
        assert!(a.changed());
    }

    #[test]
    fn bounded_registration_releases_slots() {
        let mut all = alloc::vec::Vec::new();
        for _ in 0..MAX_WAITERS {
            all.push(Watch::new().unwrap());
        }
        assert!(Watch::new().is_err());
        all.pop();
        assert!(Watch::new().is_ok());
    }
}
