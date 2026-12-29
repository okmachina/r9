//! Single-process C/C++ exit registry, adapted from translated APE atexit
//! and exit. Callbacks are removed before invocation. This same registry
//! must be used by the integrated C++ startup; never link a second one.

use core::ffi::c_void;

#[derive(Clone, Copy)]
enum Entry {
    C(unsafe extern "C" fn()),
    Cxa { callback: unsafe extern "C" fn(*mut c_void), arg: *mut c_void, dso: *mut c_void },
}

impl Entry {
    fn matches(self, dso: *mut c_void) -> bool {
        if dso.is_null() {
            return true;
        }
        match self {
            Self::C(_) => false,
            Self::Cxa { dso: handle, .. } => handle == dso,
        }
    }

    unsafe fn invoke(self) {
        // SAFETY: C/C++ caller supplied the function pointer and arg.
        match self {
            Self::C(callback) => unsafe { callback() },
            Self::Cxa { callback, arg, .. } => unsafe { callback(arg) },
        }
    }
}

const LIMIT: usize = 128;

struct Registry {
    entries: [Option<Entry>; LIMIT],
    len: usize,
}
impl Registry {
    const fn new() -> Self {
        Self { entries: [None; LIMIT], len: 0 }
    }

    fn push(&mut self, entry: Entry) -> bool {
        if self.len == LIMIT {
            return false;
        }
        self.entries[self.len] = Some(entry);
        self.len += 1;
        true
    }

    // Remove one latest matching entry, preserving order of remaining
    // registrations. Newly registered callbacks are later than all
    // previous callbacks, even after selective DSO finalization.
    fn pop(&mut self, dso: *mut c_void) -> Option<Entry> {
        let i = self.entries[..self.len]
            .iter()
            .rposition(|entry| entry.is_some_and(|entry| entry.matches(dso)))?;
        let entry = self.entries[i].take();
        self.entries.copy_within(i + 1..self.len, i);
        self.len -= 1;
        self.entries[self.len] = None;
        entry
    }
}

#[cfg(any(target_os = "none", target_os = "r9"))]
mod native {
    use super::{Entry, Registry};
    use crate::native::{EINVAL, ENOMEM, set_errno};
    use core::ffi::{c_int, c_void};
    use core::ptr;

    static mut EXIT: Registry = Registry::new();

    fn register(entry: Entry) -> c_int {
        // SAFETY: single-threaded ABI. No callback may run while borrowed.
        let registry = &raw mut EXIT;
        if unsafe { (*registry).push(entry) } {
            0
        } else {
            set_errno(ENOMEM);
            -1
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn atexit(callback: Option<unsafe extern "C" fn()>) -> c_int {
        match callback {
            Some(callback) => register(Entry::C(callback)),
            None => {
                set_errno(EINVAL);
                -1
            }
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn __cxa_atexit(
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        arg: *mut c_void,
        dso: *mut c_void,
    ) -> c_int {
        match callback {
            Some(callback) => register(Entry::Cxa { callback, arg, dso }),
            None => {
                set_errno(EINVAL);
                -1
            }
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn __cxa_finalize(dso: *mut c_void) {
        loop {
            // SAFETY: one C thread; no borrow survives callback invocation.
            let registry = &raw mut EXIT;
            let entry = unsafe { (*registry).pop(dso) };
            let Some(entry) = entry else { break };
            // SAFETY: entry was registered with a valid callable.
            unsafe { entry.invoke() };
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn exit(status: c_int) -> ! {
        __cxa_finalize(ptr::null_mut());
        crate::native::_Exit(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;

    unsafe extern "C" fn c() {}
    unsafe extern "C" fn cxa(_: *mut c_void) {}

    #[test]
    fn selective_dso_and_lifo_after_holes_and_registration() {
        let dso1 = ptr::without_provenance_mut(1);
        let dso2 = ptr::without_provenance_mut(2);
        let mut r = Registry::new();
        assert!(r.push(Entry::C(c)));
        assert!(r.push(Entry::Cxa { callback: cxa, arg: ptr::null_mut(), dso: dso1 }));
        assert!(r.push(Entry::Cxa { callback: cxa, arg: ptr::null_mut(), dso: dso2 }));
        assert!(matches!(r.pop(dso1), Some(Entry::Cxa { dso, .. }) if dso == dso1));
        assert!(r.pop(dso1).is_none());
        assert!(r.push(Entry::C(c)));
        // SAFETY: dummy callbacks do nothing and don't dereference arg.
        unsafe { r.pop(ptr::null_mut()).unwrap().invoke() };
        assert!(matches!(r.pop(ptr::null_mut()), Some(Entry::Cxa { dso, .. }) if dso == dso2));
        assert!(matches!(r.pop(ptr::null_mut()), Some(Entry::C(_))));
        assert!(r.pop(ptr::null_mut()).is_none());
    }

    #[test]
    fn full_registry_refuses_without_corrupting_order() {
        let mut r = Registry::new();
        for _ in 0..LIMIT {
            assert!(r.push(Entry::C(c)));
        }
        assert!(!r.push(Entry::C(c)));
        for _ in 0..LIMIT {
            assert!(r.pop(ptr::null_mut()).is_some());
        }
        assert!(r.pop(ptr::null_mut()).is_none());
    }
}
