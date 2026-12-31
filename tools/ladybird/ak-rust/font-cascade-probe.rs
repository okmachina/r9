// Trusted fixture in the actual fontsrv process. No font data, handles or
// metrics are exported through any new IPC mechanism. The existing classic
// font service file contract and separate guest client remain unchanged.
use libgfx_rust::font::{FfiFontRequest, FontCascadeListBuilder, FrozenFontListRef};
use libgfx_rust::font_data::FontData;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
static DESTROYED: AtomicU64 = AtomicU64::new(0);
extern "C" fn destroyed(id: u64) {
    DESTROYED.store(id, Ordering::Release);
}
fn near(actual: f32, reference: f32) {
    assert!(
        (actual - reference).abs() < 0.03,
        "metric {actual} vs {reference}"
    );
}
pub(crate) fn run() {
    let mut entropy = [0u8; 16];
    if !r9_native::secure_random(&mut entropy) {
        println!(
            "r9 actual LibGfx Font and FrozenFontListRef: unseeded rejected before font construction"
        );
        return;
    }
    crate::gfx_process_state::ladybird_gfx_process_set_typeface_destruction_observer(destroyed);
    let data = FontData::unpack(crate::font_unpack_probe::FIRA).expect("pinned font unpack");
    assert_eq!(&data.bytes()[..4], &[0, 1, 0, 0]);
    assert!(data.typeface(99, None).is_err());
    let face = data.typeface(0, None).expect("actual HarfBuzz face");
    assert_eq!(face.facts().units_per_em, 2000);
    let id = face.facts().id.0;
    let weak = Arc::downgrade(&face);
    let font = face.font_for(&FfiFontRequest::at_size(12.0));
    let same = face.font_for(&FfiFontRequest::at_size(12.0));
    assert_eq!(font.id(), same.id());
    let larger = face.font_for(&FfiFontRequest::at_size(18.0));
    assert_ne!(larger.id(), font.id());
    let m = &font.facts().metrics;
    near(font.facts().pixel_size, 16.0);
    near(m.ascent, 1980.0 * 16.0 / 2000.0);
    near(m.descent, 644.0 * 16.0 / 2000.0);
    near(m.x_height, 1053.0 * 16.0 / 2000.0);
    near(m.cap_height, 1377.0 * 16.0 / 2000.0);
    near(m.advance_of_ascii_zero, 1200.0 * 16.0 / 2000.0);
    near(
        larger.facts().metrics.advance_of_ascii_zero,
        1200.0 * 24.0 / 2000.0,
    );
    assert!(font.glyph_id_for_code_point(u32::from('A')) > 0);
    let mut builder = FontCascadeListBuilder::default();
    builder.add(font.clone(), &[]);
    builder.set_last_resort_font(font.clone());
    let list = builder.build();
    assert_eq!(list.first_available_font().id(), font.id());
    let weak_list = Arc::downgrade(&list);
    let retained = FrozenFontListRef::new(list);
    let copied = retained.clone();
    assert_eq!(copied.as_raw(), retained.as_raw());
    let font_id = font.id();
    drop(retained);
    drop(font);
    drop(same);
    drop(larger);
    drop(face);
    drop(data);
    assert_eq!(copied.list().unwrap().first_available_font().id(), font_id);
    assert!(weak.upgrade().is_some());
    drop(copied);
    assert!(weak_list.upgrade().is_none());
    crate::gfx_process_state::release_recent_fonts();
    assert!(weak.upgrade().is_none());
    assert_eq!(DESTROYED.load(Ordering::Acquire), id);
    println!(
        "r9 actual LibGfx Font and FrozenFontListRef: Fira metrics, cache and final release ok"
    );
    crate::gfx_process_state::clear_font_observer();
}
