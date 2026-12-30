// Restricted native fixture adapter; no full retained-state, CSSOM, custom
// properties, scope, element declarations, logical counterpart or pseudo support.
// All winners/rollback are decided by the original longhand_below implementation.
use super::super::cascade::{CascadeOperator, CascadePriority, WinnerSource};
use super::super::tree::StyleNodeID;
use super::rule_store::RuleID;
use libweb_css_parser::css::declaration_block::DeclarationEntry;
use smallvec::SmallVec;

struct RetainedState<'a> {
    rules: Vec<&'a [DeclarationEntry]>,
}

// The original longhand_below only uses the priority, source and importance;
// this finite context has no retained index entry, scope or custom properties.
type Block = (CascadePriority, WinnerSource, bool, (), (), ());

struct Cascade {
    blocks: Vec<Block>,
    declared_only: Option<Box<()>>,
}

impl Cascade {
    fn takes(&self, source: WinnerSource, _: u16) -> bool {
        assert!(matches!(source, WinnerSource::Rule(_)));
        true // normal element, no pseudo-property filter
    }
}

fn block_declarations<'a>(
    state: &'a RetainedState<'a>,
    own: Option<&'a ()>,
    _: StyleNodeID,
    source: WinnerSource,
) -> &'a [DeclarationEntry] {
    assert!(own.is_none());
    let WinnerSource::Rule(rule) = source else {
        panic!("unsupported element declarations")
    };
    state.rules[rule.0 as usize]
}

include!("longhand.rs");

pub(crate) fn choose(
    rules: &[(&[DeclarationEntry], [CascadePriority; 2])],
    property: u16,
) -> Option<(usize, usize)> {
    assert!(rules.len() <= 128);
    let (first, last) = (
        libweb_css_parser::css::property_metadata::FIRST_LONGHAND_PROPERTY_ID,
        libweb_css_parser::css::property_metadata::LAST_LONGHAND_PROPERTY_ID,
    );
    assert!((first..=last).contains(&property));
    let mut state = RetainedState { rules: Vec::new() };
    let mut cascade = Cascade {
        blocks: Vec::new(),
        declared_only: None,
    };
    for &(entries, priorities) in rules {
        let rule = RuleID(state.rules.len().try_into().unwrap());
        state.rules.push(entries);
        // Normal and important declarations of one parsed rule keep one
        // identity in the original rollback algorithm.
        for (priority, important) in priorities.into_iter().zip([false, true]) {
            cascade
                .blocks
                .push((priority, WinnerSource::Rule(rule), important, (), (), ()));
        }
    }
    let (_, winner) = cascade.longhand_below(
        &state,
        StyleNodeID::element(1),
        property,
        None,
        &mut SmallVec::new(),
    )?;
    let WinnerSource::Rule(rule) = winner.source else {
        panic!("unsupported winner")
    };
    Some((rule.0 as usize, winner.index))
}
