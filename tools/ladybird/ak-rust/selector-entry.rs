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


// Read the actual navigated tab's raw HTML from its mounted 9P file.
// The boot shell creates this trusted test-only mount and navigation.
#[unsafe(no_mangle)]
extern "C" fn r9_fetched_document_probe(multi: bool) -> i32 {
    let mut entropy = [0u8; 16];
    if !r9_native::secure_random(&mut entropy) {
        return 0;
    }
    let fd = r9_native::open(c"/proc/tabs/1/html", r9_native::OREAD);
    assert!(fd >= 0, "open navigated tab HTML");
    let mut html = Vec::new();
    let mut chunk = [0; 113];
    loop {
        let n = r9_native::read(fd, &mut chunk);
        assert!(n >= 0, "read navigated tab HTML");
        if n == 0 {
            break;
        }
        assert!(html.len() + n as usize <= 4096, "bounded trusted fixture");
        html.extend_from_slice(&chunk[..n as usize]);
    }
    assert_eq!(r9_native::close(fd), 0);
    let html = std::str::from_utf8(&html).expect("UTF-8 fixture page");
    crate::html_tree_probe::run_fetched_document_fixture(html, multi);
    1
}
