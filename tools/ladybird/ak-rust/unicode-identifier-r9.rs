// Native implementation of the two LibUnicode C ABI hooks used by the
// pinned LibJS parser. ICU 78.3 u_isIDStart/u_isIDPart delegate to
// UCHAR_ID_START/UCHAR_ID_CONTINUE. The pinned ICU4X 2.2.0 compiled data
// are compared against ICU 78.3's Unicode 17 DerivedCoreProperties in
// exhaustive host parity tests; do not extend this to other properties
// without their own checks.
use icu_properties::{
    CodePointSetData,
    props::{IdContinue, IdStart},
};

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn unicode_code_point_has_identifier_start_property(code_point: u32) -> bool {
    CodePointSetData::new::<IdStart>().contains32(code_point)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn unicode_code_point_has_identifier_continue_property(code_point: u32) -> bool {
    CodePointSetData::new::<IdContinue>().contains32(code_point)
}
