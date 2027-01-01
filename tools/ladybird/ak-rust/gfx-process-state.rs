// In-process owner for the pinned LibGfx RustProcessState path identity.
// Exactly one instance belongs to each native probe executable; not a
// compositor resource ID and never transported across a process boundary.
use core::sync::atomic::{AtomicU64, Ordering};

static NEXT_PATH_IDENTITY: AtomicU64 = AtomicU64::new(1);

#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_next_path_identity() -> u64 {
    NEXT_PATH_IDENTITY
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .expect("native path identity exhausted")
}

// Native process-local owner for the matching upstream RustProcessState.cpp
// structural epoch counter. Same relaxed, monotonically increasing sequence;
// exhaustion fails closed. This is NOT a peer identity or authorization.
static NEXT_STRUCTURAL_EPOCH: AtomicU64 = AtomicU64::new(1);

#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_next_structural_epoch() -> u64 {
    NEXT_STRUCTURAL_EPOCH
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .expect("native visual structural epoch exhausted")
}

// Font identity, observer and recent-font ownership ported from the pinned
// upstream LibGfx/RustProcessState.cpp. These are process-local references,
// never a font resource identity or alternate IPC transport.
use core::ffi::c_void;
use core::sync::atomic::AtomicPtr;
use std::sync::Mutex;
static NEXT_FONT: AtomicU64 = AtomicU64::new(1);
static NEXT_FACE: AtomicU64 = AtomicU64::new(1);
fn next(counter: &AtomicU64) -> u64 {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
        .expect("font identity exhausted")
}
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_next_font_id() -> u64 {
    next(&NEXT_FONT)
}
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_next_typeface_id() -> u64 {
    next(&NEXT_FACE)
}
pub(crate) type Observer = extern "C" fn(u64);
static OBSERVER: Mutex<Option<Observer>> = Mutex::new(None);
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_set_typeface_destruction_observer(observer: Observer) {
    *OBSERVER.lock().unwrap() = Some(observer);
}
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_typeface_destroyed(id: u64) {
    let observer = *OBSERVER.lock().unwrap();
    if let Some(observer) = observer {
        observer(id);
    }
}
// Upstream RustProcessState::RecentFonts, exact bounded 256-entry ownership.
#[derive(Clone, Copy)]
struct HeldFont(*const c_void);
// SAFETY: these are owned references to immutable, Send+Sync upstream Font.
unsafe impl Send for HeldFont {}
struct Recent {
    fonts: [HeldFont; 256],
    next: usize,
}
static RECENT: Mutex<Recent> = Mutex::new(Recent {
    fonts: [HeldFont(std::ptr::null()); 256],
    next: 0,
});
/// Transfers the reference of an actual upstream Font to the recent-font ring.
/// Returns the displaced owned reference, if any, to the caller.
///
/// # Safety
/// `font` must be a live Arc-owned Font reference given up by the caller.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ladybird_gfx_process_keep_recent_font(
    font: *const c_void,
) -> *const c_void {
    let mut state = RECENT.lock().unwrap();
    let index = state.next;
    let old = std::mem::replace(&mut state.fonts[index], HeldFont(font));
    state.next = (index + 1) % state.fonts.len();
    old.0
}
// Only the mixed native fontsrv regression drains this ring explicitly;
// stdak owns the shared process state but never runs the font cascade probe.
#[cfg(feature = "font-cascade-probe")]
pub(crate) fn release_recent_fonts() {
    let fonts = {
        let mut state = RECENT.lock().unwrap();
        std::mem::replace(&mut state.fonts, [HeldFont(std::ptr::null()); 256])
    };
    for HeldFont(font) in fonts {
        if !font.is_null() {
            // SAFETY: each non-null entry owns the ref transferred to the ring.
            unsafe {
                libgfx_rust::font::font_rust_unref(font.cast::<libgfx_rust::font::FontFacts>());
            }
        }
    }
}
static DATABASE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_font_database() -> *const c_void {
    DATABASE.load(Ordering::Acquire)
}
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_install_font_database(database: *const c_void) {
    assert!(!database.is_null());
    assert!(
        DATABASE
            .compare_exchange(
                std::ptr::null_mut(),
                database.cast_mut(),
                Ordering::AcqRel,
                Ordering::Acquire
            )
            .is_ok()
    );
}
#[cfg(feature = "font-cascade-probe")]
pub(crate) fn clear_font_observer() {
    *OBSERVER.lock().unwrap() = None;
}

// The pinned TextLayout.cpp bridge asks the Unicode property database for
// cursive Script_Extensions and Default_Ignorable_Code_Point. Use the same
// seven script names over the compiled ICU4X property data used by stdak;
// no guessed Unicode tables. This mixed fixture admits only ASCII text.
#[cfg(feature = "font-cascade-probe")]
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_code_point_has_cursive_script_extension(code_point: u32) -> bool {
    use icu_properties::{props::Script, script::ScriptWithExtensions};
    let data = ScriptWithExtensions::new();
    [
        Script::Arabic,
        Script::HanifiRohingya,
        Script::Mandaic,
        Script::Mongolian,
        Script::Nko,
        Script::PhagsPa,
        Script::Syriac,
    ]
    .into_iter()
    .any(|script| data.has_script32(code_point, script))
}

#[cfg(feature = "font-cascade-probe")]
#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_code_point_is_default_ignorable(code_point: u32) -> bool {
    use icu_properties::{CodePointSetData, props::DefaultIgnorableCodePoint};
    CodePointSetData::new::<DefaultIgnorableCodePoint>().contains32(code_point)
}

#[cfg(feature = "font-cascade-probe")]
#[repr(C)]
pub struct UnicodeTextMappingOutput {
    context: *mut c_void,
    allocate_text: unsafe extern "C" fn(*mut c_void, usize) -> *mut u16,
    append_edit: unsafe extern "C" fn(*mut c_void, usize, usize, usize, usize),
}

// The upstream ABI supports locale-aware Unicode case mapping. For this
// intentionally ASCII-only fixture implement locale-free ASCII mapping;
// reject every other input rather than silently producing wrong glyphs.
#[cfg(feature = "font-cascade-probe")]
#[unsafe(no_mangle)]
/// # Safety
/// The input and output callbacks are the live synchronous upstream shaping ABI.
pub unsafe extern "C" fn ladybird_gfx_apply_case_mapping(
    text: *const u16,
    length: usize,
    mapping: u8,
    _locale: *const u16,
    locale_length: usize,
    output: UnicodeTextMappingOutput,
) {
    assert!(locale_length == 0 && mapping <= 1 && length <= 4096);
    if length == 0 {
        return;
    }
    assert!(!text.is_null());
    // SAFETY: caller lends length live UTF-16 units.
    let text = unsafe { ak::slice_from_raw_parts(text, length) };
    assert!(text.iter().all(|&c| c <= 0x7f));
    // SAFETY: callback lends exactly length writable output units.
    let mapped = unsafe { (output.allocate_text)(output.context, length) };
    assert!(!mapped.is_null());
    let map = |unit: u16| {
        let ch = unit as u8;
        u16::from(if mapping == 0 {
            ch.to_ascii_lowercase()
        } else {
            ch.to_ascii_uppercase()
        })
    };
    {
        // SAFETY: callback lent a writable span; release the mutable borrow
        // before another callback mutably borrows the same context.
        let mapped = unsafe { ak::slice_from_raw_parts_mut(mapped, length) };
        for (&unit, slot) in text.iter().zip(mapped) {
            *slot = map(unit);
        }
    }
    for (index, &unit) in text.iter().enumerate() {
        if map(unit) != unit {
            // SAFETY: this edit is within the exact source/mapped ranges.
            unsafe { (output.append_edit)(output.context, index, 1, index, 1) };
        }
    }
}
