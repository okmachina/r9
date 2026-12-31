// Restricted native fixture adapter; no full style computation drive,
// cascade store, highlight pseudo-element, logical-alias pairing, zoom,
// custom-property substitution or layout is synthesized here.
//
// Every inherit/initial/unset decision is made by the original pinned
// `longhand_decision`, over the pinned inherited-property range, and every
// initial value is the pinned parser crate's parsed `initial_value_handle`.
// This adapter only supplies what the upstream drive supplies around that
// decision: the parent element's already-computed value (its snapshot read)
// and the drive's fallback when that read is absent or itself initial/unset.
use super::inherited::{
    ComputedNumber, compute_font_size, longhand_decision, value_is_initial_or_unset,
};
use libweb_css_parser::css::css_pixels::CssPixels;
use libweb_css_parser::css::property_metadata::{
    FIRST_LONGHAND_PROPERTY_ID, LAST_LONGHAND_PROPERTY_ID, property_id,
};
use libweb_css_parser::css::style_compute::{
    FfiFontMetrics, FfiLengthResolutionContext, absolute_length_to_px, absolutize_length,
    em_length_unit, initial_value_handle,
};
use libweb_css_parser::css::style_value::{RetainedStyleValueData, StyleValueData};

/// Where one longhand's computed value came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    Cascaded,
    Inherited,
    Initial,
}

/// Resolve one longhand exactly as the upstream drive does around
/// `longhand_decision`: an inheritance fetch happens only when the decision
/// says to inherit and a parent computed value exists; a fetched value that
/// is itself `initial`/`unset` falls back to the initial value; without a
/// fetch, the decision's initial fallback applies; otherwise the cascaded
/// winner is the computed value.
///
/// Unresolved cascaded values (var()/pending substitution/guaranteed-invalid)
/// return `None`: upstream resolves substitution before this decision, and
/// this profile does not admit it, so it fails closed rather than being
/// treated as an ordinary cascaded value.
pub(crate) fn resolve<'a>(
    cascaded: Option<&'a RetainedStyleValueData>,
    property: u16,
    parent: Option<&'a RetainedStyleValueData>,
) -> Option<(Source, &'a RetainedStyleValueData)> {
    assert!(
        (FIRST_LONGHAND_PROPERTY_ID..=LAST_LONGHAND_PROPERTY_ID).contains(&property),
        "only longhands resolve through the inheritance decision"
    );
    if let Some(value) = cascaded
        && matches!(
            value.data(),
            StyleValueData::Unresolved { .. }
                | StyleValueData::PendingSubstitution { .. }
                | StyleValueData::GuaranteedInvalid
        )
    {
        return None;
    }
    if let Some(value) = parent {
        assert!(
            value.optional_data().is_some(),
            "parent computed value must be present to inherit from"
        );
    }
    let decision = longhand_decision(cascaded.map(RetainedStyleValueData::data), property);
    if decision.should_inherit
        && let Some(parent) = parent
    {
        if value_is_initial_or_unset(parent.data()) {
            return Some((Source::Initial, initial_value_handle(property)));
        }
        return Some((Source::Inherited, parent));
    }
    if decision.use_initial_without_inherit {
        return Some((Source::Initial, initial_value_handle(property)));
    }
    Some((
        Source::Cascaded,
        cascaded.expect("a non-inheriting, non-initial longhand has a cascaded winner"),
    ))
}

/// The computed font-size in pixels for a resolved font-size value, through
/// the original pinned `compute_font_size`. `inherited_px` is the parent
/// element's computed font-size (the initial size at the root) and
/// `default_px` the user-agent default the absolute-size keywords map
/// through; both are explicit fixture inputs, not a selected font.
///
/// Lengths the original computation leaves unchanged are absolutized only
/// when they need no font or viewport the profile does not have: absolute
/// units through the pinned ratio table, and `em` against the inherited
/// size. Font-metric (ex/ch/lh), root, viewport and container units, and
/// calculations the pinned calc core cannot resolve without context, return
/// `None` -- unresolved input fails closed instead of being approximated.
pub(crate) fn computed_font_size_px(
    value: &StyleValueData,
    inherited_px: f64,
    default_px: f64,
) -> Option<f64> {
    assert!(inherited_px > 0.0 && default_px > 0.0);
    match compute_font_size(
        value,
        0,
        inherited_px,
        0,
        CssPixels::from_integer(default_px as i64),
        1.0,
    )? {
        ComputedNumber::Computed(px) => Some(px),
        ComputedNumber::Unchanged => {
            let StyleValueData::Length { value, unit } = value else {
                return None;
            };
            if let Some(px) = absolute_length_to_px(*value, *unit) {
                return Some(px);
            }
            if *unit != em_length_unit() {
                return None;
            }
            // Only the em basis is supplied; the gated unit reads nothing
            // else, so no font metric is fabricated.
            let metrics = FfiFontMetrics::new(inherited_px, [0.0, 0.0, 0.0], 0.0);
            let context = FfiLengthResolutionContext::new(
                (0.0, 0.0),
                (metrics, false),
                (metrics, true),
                true,
            );
            let result = absolutize_length(*value, usize::from(*unit), &context);
            result.handled.then_some(result.px)
        }
    }
}

/// Whether `property` is the font-size longhand, whose resolved value still
/// needs the computation above before descendants inherit it.
pub(crate) fn is_font_size(property: u16) -> bool {
    property == property_id::FONT_SIZE
}
