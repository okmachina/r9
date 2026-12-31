// Real HTML and CSS parse/match in one guest. Do not begin parsing until
// native entropy is ready; the restricted subject never answers unprovided
// dynamic state as false.
#[unsafe(no_mangle)]
extern "C" fn r9_selector_match_probe() -> i32 {
    let mut entropy = [0u8; 16];
    if !r9_native::secure_random(&mut entropy) {
        return 0;
    }
    crate::html_tree_probe::run_selector_fixture();
    1
}

// A separate entropy-gated native proof of inherited computed values
// resolved down the parsed DOM from actual cascade winners.
#[unsafe(no_mangle)]
extern "C" fn r9_inherited_match_probe() -> i32 {
    let mut entropy = [0u8; 16];
    if !r9_native::secure_random(&mut entropy) {
        return 0;
    }
    crate::html_tree_probe::run_inherited_fixture();
    1
}

// A separate entropy-gated native proof of actual longhand selection/rollback.
#[unsafe(no_mangle)]
extern "C" fn r9_cascade_match_probe() -> i32 {
    let mut entropy = [0u8; 16];
    if !r9_native::secure_random(&mut entropy) {
        return 0;
    }
    crate::html_tree_probe::run_cascade_fixture();
    1
}
