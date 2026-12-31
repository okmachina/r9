// Restricted native fixture adapter for inherited computed values (#366).
//
// This file is staged after the genuine pinned `LonghandDecision`,
// `longhand_decision` and `value_is_initial_or_unset` ranges from upstream
// `Libraries/LibWeb/Rust/src/css/style_compute.rs` (see layout_overlays.py,
// which digest-checks that file; `keyword` and `property_is_inherited` are
// imported by the staged prefix). The inherit/initial/unset decision, the
// inherited-property range and the initial values are therefore upstream's,
// not a reimplementation. This adapter only supplies what the full style
// engine would: the cascaded winner for one element and its parent's
// already-resolved value, mirroring the selection the upstream property
// computation drive makes from the decision (inherit fetch from the parent
// when the decision says so and a parent exists, initial value when the
// decision or an initial/unset parent value says so, otherwise the cascaded
// winner).
//
// Admission is deliberately narrow and fails closed: only the longhands
// below, and only values whose computed form needs no font metrics,
// container/viewport basis, custom-property environment, color scheme,
// currentColor context or other unresolved input, are resolved. Admitted
// absolute lengths are normalized to px before publication, so inheritance
// carries the computed length, not the specified unit. Anything else
// returns `None` rather than a fabricated computed value, and a descendant
// that would inherit from a refused parent is refused too instead of
// silently falling back to the initial value. A
// descendant with its own cascaded winner (or `initial`) does not depend on
// the refused parent and still resolves. This is not the full StyleGroups /
// NodeData style engine, logical-alias pairing, zoom, animation overlay or
// highlight inheritance; those remain outside the restricted profile.
use libweb_css_parser::css::{
    color_resolution::{EMPTY_INPUT, to_color},
    css_enums::{keyword_to_direction, keyword_to_writing_mode},
    property_metadata::property_id,
    style_compute::{absolute_length_to_px, initial_value_handle, px_length_unit},
    style_value::{
        RetainedStyleValueData, StyleValueData, value_depends_on_color_scheme,
        value_depends_on_current_color,
    },
};

/// What the parent element resolved to, as the upstream drive's parent
/// snapshot would present it.
pub(crate) enum ParentValue<'a> {
    /// No parent element: the root of the parsed DOM.
    Root,
    /// The parent's resolved value for this longhand.
    Computed(&'a RetainedStyleValueData),
    /// The parent's value was refused by this profile's admission.
    Refused,
}

fn admitted_property(property: u16) -> bool {
    matches!(
        property,
        property_id::COLOR
            | property_id::FONT_SIZE
            | property_id::VISIBILITY
            | property_id::DIRECTION
            | property_id::WRITING_MODE
            | property_id::WIDTH
            | property_id::MARGIN_LEFT
    )
}

/// Whether a cascaded winner's computed form is already determined without
/// font, container, viewport or custom-property input. CSS-wide keywords
/// are admitted for every admitted property; the genuine decision above
/// decides what they mean. Initial values bypass this check: they are the
/// upstream table's own values (e.g. `font-size: medium`), carried as-is
/// for the later font machinery rather than resolved here.
fn admitted_value(property: u16, value: &StyleValueData) -> bool {
    if let StyleValueData::Keyword { keyword: word } = value
        && matches!(*word, keyword::INHERIT | keyword::INITIAL | keyword::UNSET)
    {
        return true;
    }
    match property {
        property_id::COLOR => {
            // Bare `color: currentColor` is the one contextual form admitted:
            // the genuine decision turns it into inheritance of the parent's
            // already-resolved color, so no currentColor value is published.
            // Every other explicit color must be genuinely context
            // independent. `to_color(value, &EMPTY_INPUT)` alone is not an
            // admission oracle for that: pinned upstream defaults an absent
            // current_color to BLACK and an absent scheme to Light, so it
            // happily resolves nested currentColor (in color-mix, a relative
            // color origin, contrast-color or light-dark), system colors
            // and light-dark() against fabricated context, and this adapter
            // would then publish/inherit the original symbolic value. The
            // upstream dependence predicates walk exactly those nestings;
            // only a color depending on neither, which also resolves with
            // no context at all, is admitted. Anything contextual is
            // refused (and refused inheritance propagates) until a real
            // scheme/currentColor context is supplied upstream.
            matches!(value, StyleValueData::Keyword { keyword: word } if *word == keyword::CURRENTCOLOR)
                || (!value_depends_on_current_color(value)
                    && !value_depends_on_color_scheme(value)
                    && to_color(value, &EMPTY_INPUT).is_some())
        }
        property_id::FONT_SIZE | property_id::WIDTH | property_id::MARGIN_LEFT => match value {
            // Absolute lengths only: em/rem/%/calc/container units need
            // inherited font or layout facts this profile does not supply.
            StyleValueData::Length { value, unit } => {
                absolute_length_to_px(*value, *unit).is_some_and(f64::is_finite)
            }
            StyleValueData::Keyword { keyword: word } => {
                property != property_id::FONT_SIZE && *word == keyword::AUTO
            }
            _ => false,
        },
        property_id::VISIBILITY => matches!(
            value,
            StyleValueData::Keyword { keyword: word }
                if matches!(*word, keyword::VISIBLE | keyword::HIDDEN)
        ),
        property_id::DIRECTION => matches!(
            value,
            StyleValueData::Keyword { keyword: word } if keyword_to_direction(*word).is_some()
        ),
        property_id::WRITING_MODE => matches!(
            value,
            StyleValueData::Keyword { keyword: word } if keyword_to_writing_mode(*word).is_some()
        ),
        _ => false,
    }
}

/// Publish an admitted cascaded winner in computed form. Absolute lengths
/// are normalized to px through the original upstream
/// `absolute_length_to_px` (1in = 96px), so what descendants inherit is the
/// computed px length, not the specified unit. Other admitted values are
/// already context-independent as admitted above; keywords pass through for
/// the genuine decision. Returns `None` (fail closed) if an admitted length
/// somehow has no finite px form.
fn normalized_cascaded(
    property: u16,
    cascaded: RetainedStyleValueData,
) -> Option<RetainedStyleValueData> {
    if matches!(property, property_id::FONT_SIZE | property_id::WIDTH | property_id::MARGIN_LEFT)
        && let Some(StyleValueData::Length { value, unit }) = cascaded.optional_data()
    {
        let px = absolute_length_to_px(*value, *unit).filter(|px| px.is_finite())?;
        return Some(RetainedStyleValueData::from_owned(StyleValueData::Length {
            value: px,
            unit: px_length_unit(),
        }));
    }
    Some(cascaded)
}

fn initial(property: u16) -> Option<RetainedStyleValueData> {
    let handle = initial_value_handle(property);
    handle.optional_data()?;
    Some(handle.clone())
}

/// Resolve one longhand for one element from its cascaded winner (if any)
/// and its parent's resolved value, per the genuine upstream decision.
pub(crate) fn resolve_computed_value(
    property: u16,
    cascaded: Option<RetainedStyleValueData>,
    parent: ParentValue<'_>,
) -> Option<RetainedStyleValueData> {
    if !admitted_property(property) {
        return None;
    }
    if let Some(value) = &cascaded
        && !value.optional_data().is_some_and(|data| admitted_value(property, data))
    {
        return None;
    }
    // Normalize before publication/inheritance (absolute lengths to px);
    // this does not affect the keyword decision below.
    let cascaded = match cascaded {
        Some(value) => Some(normalized_cascaded(property, value)?),
        None => None,
    };
    let decision = longhand_decision(
        cascaded.as_ref().and_then(RetainedStyleValueData::optional_data),
        property,
    );
    match parent {
        ParentValue::Computed(parent_value) if decision.should_inherit => {
            // The upstream drive: an inherited fetch that finds no value, or
            // an initial/unset keyword, falls back to the initial value.
            if parent_value.optional_data().is_none_or(value_is_initial_or_unset) {
                initial(property)
            } else {
                Some(parent_value.clone())
            }
        }
        ParentValue::Refused if decision.should_inherit => None,
        _ if decision.use_initial_without_inherit => initial(property),
        _ => cascaded,
    }
}
