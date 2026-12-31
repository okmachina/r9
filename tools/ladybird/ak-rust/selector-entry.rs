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

// A separate entropy-gated native proof of actual longhand selection/rollback.
#[unsafe(no_mangle)]
extern "C" fn r9_cascade_match_probe() -> i32 {
    let mut entropy = [0u8; 16];
    if !r9_native::secure_random(&mut entropy) {
        return 0;
    }
    crate::html_tree_probe::run_cascade_fixture();
    crate::css::computed_values::run_full_group_layout_fixture();
    crate::css::computed_values::verify_complete_default_group_allocation();
    crate::css::custom_properties::verify_native_custom_property_store();
    crate::css::style::custom_property_cascade::verify_native_custom_property_reads();
    crate::css::computed_values::verify_native_group_value_facts();
    crate::css::computed_values::verify_native_shared_style_sets();
    crate::css::computed_values::verify_native_upstream_style_writer_tests();
    crate::html_tree_probe::run_inheritance_fixture();
    1
}
