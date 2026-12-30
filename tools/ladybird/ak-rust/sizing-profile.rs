// Bounded native fixture admission. This is not the full style engine or
// a security boundary for arbitrary CSS. Reject unresolved external facts
// rather than letting the upstream size fallback silently become "auto".
use libweb_css_parser::css::{
    calc::resolve_calculated_length_without_context, css_enums::keyword,
    style_compute::LENGTH_UNIT_CANONICAL_PX_RATIOS, style_value::StyleValueData,
};

pub(crate) fn length_percentage(value: &StyleValueData) -> bool {
    match value {
        StyleValueData::Length { value, unit } => {
            value.is_finite()
                && LENGTH_UNIT_CANONICAL_PX_RATIOS
                    .get(usize::from(*unit))
                    .is_some_and(|ratio| ratio.is_finite())
        }
        StyleValueData::Percentage { value } => value.is_finite(),
        StyleValueData::Calculated(payload) => {
            !payload.rust_calculation.node().contains_anchor_function()
                && [0.0, 100.0].into_iter().all(|basis| {
                    resolve_calculated_length_without_context(value, basis)
                        .is_some_and(f64::is_finite)
                })
        }
        _ => false,
    }
}

pub(crate) fn admitted(value: &StyleValueData) -> bool {
    match value {
        StyleValueData::Keyword { keyword } => matches!(
            *keyword,
            keyword::AUTO
                | keyword::MIN_CONTENT
                | keyword::MAX_CONTENT
                | keyword::FIT_CONTENT
                | keyword::STRETCH
                | keyword::_WEBKIT_FILL_AVAILABLE
                | keyword::NONE
        ),
        StyleValueData::Function(payload) => {
            payload.name.units().iter().copied().eq("fit-content".encode_utf16())
                && payload.value.optional_data().is_some_and(length_percentage)
        }
        _ => length_percentage(value),
    }
}
