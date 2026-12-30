// Restricted parsed-DOM host for the genuine upstream selector evaluator.
// This fixture is a proof of ordinary selectors; no dynamic state, shadow
// DOM, script, style calculation, or viewport behavior is synthesized.
use super::{
    Attribute, Dom, Kind, RustFfiHtmlAttributeNamespace, RustFfiHtmlNamespace,
    RustFfiHtmlQuirksMode, parse,
};
use crate::css::{
    css_tokenizer::TokenizerInput,
    selector::{Combinator, NamespaceType, Selector, SimpleSelector},
    style::{
        StyleAtomID,
        component_matching::MatchContext,
        input_types::StateFact,
        process_atoms,
        selector_evaluation::{
            ElementFeatures, SelectorBindings, SelectorEvaluator, SelectorSubject, SelectorTree,
        },
    },
};
use libweb_css_parser::css::parser::{
    syntax_parser::{ParsedRulePayload, parse_shared_stylesheet},
    value_parser::ParseContext,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Incomplete {
    NotElement,
    UnsupportedSelector,
}

fn html_parts(dom: &Dom, node: usize) -> Option<(&[u16], &[Attribute])> {
    match &dom.nodes.get(node)?.kind {
        Kind::Element {
            namespace_: RustFfiHtmlNamespace::Html, local_name, attributes, ..
        } => Some((local_name, attributes)),
        _ => None,
    }
}

fn atom_is(atom: StyleAtomID, text: &[u16]) -> bool {
    !atom.is_none() && process_atoms().intern(text).atom() == atom
}

fn class_space(unit: &u16) -> bool {
    matches!(*unit, 0x09 | 0x0a | 0x0c | 0x0d | 0x20)
}

fn unqualified(a: &Attribute, name: &str) -> bool {
    a.namespace_ == RustFfiHtmlAttributeNamespace::None
        && a.local_name.iter().copied().eq(name.encode_utf16())
}

#[derive(Clone, Copy)]
struct Tree<'d>(&'d Dom);

impl SelectorTree for Tree<'_> {
    type Node = usize;
    fn parent(self, node: usize) -> Option<usize> {
        self.0.node(node).parent.filter(|&id| html_parts(self.0, id).is_some())
    }
    fn previous_sibling(self, node: usize) -> Option<usize> {
        let parent = self.0.node(node).parent?;
        let siblings = &self.0.node(parent).children;
        let position = siblings.iter().position(|&id| id == node).expect("owned node");
        siblings[..position].iter().rev().copied().find(|&id| html_parts(self.0, id).is_some())
    }
    fn next_sibling(self, node: usize) -> Option<usize> {
        let parent = self.0.node(node).parent?;
        let siblings = &self.0.node(parent).children;
        let position = siblings.iter().position(|&id| id == node).expect("owned node");
        siblings[position + 1..].iter().copied().find(|&id| html_parts(self.0, id).is_some())
    }
    fn first_child(self, parent: usize) -> Option<usize> {
        self.0.node(parent).children.iter().copied().find(|&id| html_parts(self.0, id).is_some())
    }
    fn shadow_root_of(self, host: usize) -> Option<usize> {
        assert!(self.0.node(host).shadow_root.is_none(), "no shadow tree admitted");
        None
    }
    fn host_of(self, _shadow_root: usize) -> Option<usize> {
        panic!("shadow queries require a supported subject")
    }
}

struct Features<'d> {
    name: &'d [u16],
    attributes: &'d [Attribute],
    html_namespace: StyleAtomID,
}
impl<'d> ElementFeatures for Features<'d> {
    type Attribute = &'d Attribute;
    fn local_name_is(&self, name: StyleAtomID) -> bool {
        atom_is(name, self.name)
    }
    fn namespace_is(&self, namespace: StyleAtomID) -> bool {
        self.html_namespace == namespace
    }
    fn has_id(&self, id: StyleAtomID) -> bool {
        self.attributes.iter().find(|a| unqualified(a, "id")).is_some_and(|a| atom_is(id, &a.value))
    }
    fn has_class(&self, class: StyleAtomID) -> bool {
        self.attributes.iter().find(|a| unqualified(a, "class")).is_some_and(|a| {
            a.value
                .split(class_space)
                .filter(|part| !part.is_empty())
                .any(|part| atom_is(class, part))
        })
    }
    fn attributes_named(
        &self,
        name: StyleAtomID,
        any_namespace: bool,
    ) -> impl Iterator<Item = Self::Attribute> + '_ {
        assert!(!any_namespace, "qualified/any namespace not admitted");
        self.attributes.iter().filter(move |a| {
            a.namespace_ == RustFfiHtmlAttributeNamespace::None && atom_is(name, &a.local_name)
        })
    }
}

struct Subject<'d> {
    dom: &'d Dom,
    html_namespace: StyleAtomID,
}
impl<'d> SelectorSubject for Subject<'d> {
    type Node = usize;
    type Tree = Tree<'d>;
    type Row = usize;
    type Attribute = &'d Attribute;
    type Features<'s>
        = Features<'d>
    where
        Self: 's;
    type Incomplete = Incomplete;
    type WalkAnswers = ();
    fn tree(&self) -> Self::Tree {
        Tree(self.dom)
    }
    fn row(&mut self, node: usize) -> Result<usize, Incomplete> {
        html_parts(self.dom, node).map(|_| node).ok_or(Incomplete::NotElement)
    }
    fn features(&self, row: usize) -> Features<'d> {
        let (name, attributes) =
            html_parts(self.dom, row).expect("row returned only for actual HTML element");
        Features { name, attributes, html_namespace: self.html_namespace }
    }
    fn same_type(&self, row: usize, other: usize) -> bool {
        self.features(row).name == self.features(other).name
    }
    fn attribute_value_atom(&self, _attribute: &'d Attribute) -> StyleAtomID {
        // The host owns text, not interned attribute-value identities. The
        // evaluator's documented NONE path compares the actual code units.
        StyleAtomID::NONE
    }
    fn attribute_value_text(&self, attribute: &'d Attribute) -> Option<TokenizerInput<'_>> {
        Some(TokenizerInput::Utf16(&attribute.value))
    }
    fn has_state(&self, _row: usize, _fact: StateFact) -> bool {
        panic!("unadmitted dynamic state")
    }
    fn language_tag(&self, _row: usize) -> TokenizerInput<'_> {
        panic!("unadmitted language state")
    }
    fn directionality_is(&self, _row: usize, _direction: StyleAtomID) -> bool {
        panic!("unadmitted direction state")
    }
    fn has_custom_state(&self, _row: usize, _state: StyleAtomID) -> bool {
        panic!("unadmitted custom state")
    }
    fn heading_level(&self, _row: usize) -> u8 {
        panic!("unadmitted heading state")
    }
    fn is_empty(&mut self, _node: usize) -> Result<bool, Incomplete> {
        Err(Incomplete::UnsupportedSelector)
    }
    fn is_root(&self, node: usize) -> bool {
        self.dom.node(node).parent == Some(self.dom.document)
    }
}

// Validate the full selector, including leftward components, before calling
// the genuine evaluator. No unavailable boolean state is silently false.
fn ordinary(mut selector: Selector<'_>) -> bool {
    if !selector.describes_its_subject() {
        return false;
    }
    loop {
        let compound = selector.first_compound();
        if compound.is_implicit_universal_anchor
            || !matches!(
                compound.combinator,
                Combinator::None
                    | Combinator::ImmediateChild
                    | Combinator::Descendant
                    | Combinator::NextSibling
                    | Combinator::SubsequentSibling
            )
        {
            return false;
        }
        for simple in compound.simple_selectors.iter() {
            match simple {
                SimpleSelector::Universal(name) | SimpleSelector::TagName(name)
                    if name.namespace_type == NamespaceType::Default => {}
                SimpleSelector::Id(_) | SimpleSelector::Class(_) => (),
                SimpleSelector::Attribute(attribute)
                    if matches!(
                        attribute.qualified_name.namespace_type,
                        NamespaceType::Default | NamespaceType::None
                    ) => {}
                _ => return false,
            }
        }
        match selector.left() {
            Some((_, left)) => selector = left,
            None => return true,
        }
    }
}

fn match_node(dom: &Dom, node: usize, selector: Selector<'_>) -> Result<bool, Incomplete> {
    if !ordinary(selector) {
        return Err(Incomplete::UnsupportedSelector);
    }
    let namespace_lease =
        process_atoms().intern(&"http://www.w3.org/1999/xhtml".encode_utf16().collect::<Vec<_>>());
    let namespace = namespace_lease.atom();
    // The only document profile admitted to this proof is standards-mode HTML.
    assert_eq!(dom.quirks_mode, Some(RustFfiHtmlQuirksMode::No));
    let mut evaluator = SelectorEvaluator {
        subject: Subject { dom, html_namespace: namespace },
        bindings: SelectorBindings::default(),
    };
    evaluator.matches_selector(
        selector,
        node,
        MatchContext {
            html_namespace: namespace,
            fold_ids_and_classes: false,
            namespaces: selector.namespaces(),
            escapes_its_namespace: false,
            logical_subject: false,
        },
    )
}

pub(crate) fn run_selector_fixture() {
    let parser = parse(&[
        r#"<!doctype html><section id="outer"><p id="main" class="note item" data-x="Alpha beta">foo</p><!-- gap --><p id="other" class="note">bar</p><div><p id="nested" class="item">baz</p></div></section>"#,
    ]);
    let dom = &parser.dom;
    // Reject mixed/shadow parsing profile, rather than dropping its nodes
    // from the evaluator's element tree.
    assert!(dom.nodes.iter().all(|node| {
        !matches!(
            node.kind,
            Kind::Element {
                namespace_: RustFfiHtmlNamespace::MathMl
                    | RustFfiHtmlNamespace::Svg
                    | RustFfiHtmlNamespace::Other,
                ..
            } | Kind::ShadowRoot { .. }
                | Kind::DocumentFragment
        )
    }));
    let by_id = |id: &str| {
        dom.nodes
            .iter()
            .enumerate()
            .find_map(|(node, _)| {
                let (_, attrs) = html_parts(dom, node)?;
                attrs
                    .iter()
                    .any(|a| unqualified(a, "id") && a.value.iter().copied().eq(id.encode_utf16()))
                    .then_some(node)
            })
            .expect("parsed id")
    };
    let main = by_id("main");
    let other = by_id("other");
    let nested = by_id("nested");
    let context = ParseContext::default();
    let tests = [
        ("p.note", 0x101, [true, true, false]),
        ("section > p#main", 0x10002, [true, false, false]),
        ("section p.item", 0x102, [true, false, true]),
        ("div > p.item", 0x102, [false, false, true]),
        ("p + p", 0x2, [false, true, false]),
        ("p ~ p", 0x2, [false, true, false]),
        ("[data-x]", 0x100, [true, false, false]),
        ("p[data-x~='beta']", 0x101, [true, false, false]),
        ("p[data-x^='alpha' i]", 0x101, [true, false, false]),
        ("p[data-x^='alpha' s]", 0x101, [false, false, false]),
        ("p#MAIN", 0x10001, [false, false, false]),
        ("P.note", 0x101, [true, true, false]),
        ("section > div > p#nested", 0x10003, [false, false, true]),
    ];
    for (css, specificity, expected) in tests {
        let sheet = format!("{css} {{ width:1px; }}");
        let sheet =
            parse_shared_stylesheet(TokenizerInput::Latin1(sheet.as_bytes()), Some(&context));
        let &root = sheet.roots.as_slice().first().expect("parsed style rule");
        let ParsedRulePayload::Style { selectors: Some(selectors), .. } =
            &sheet.rules.as_slice()[root as usize].payload
        else {
            panic!("actual parsed selector")
        };
        let list = sheet.selectors.list(selectors.0);
        assert_eq!(list.len(), 1);
        let selector = list.iter().next().unwrap();
        assert_eq!(selector.specificity().packed(), specificity, "{css}");
        for (node, answer) in [main, other, nested].into_iter().zip(expected) {
            assert_eq!(match_node(dom, node, selector), Ok(answer), "{css}");
        }
    }
    for css in ["p:hover", "p:not(.note)", "p::before", "*|p", "p:nth-child(2)"] {
        let sheet = format!("{css} {{ width:1px; }}");
        let sheet =
            parse_shared_stylesheet(TokenizerInput::Latin1(sheet.as_bytes()), Some(&context));
        let root = sheet.roots.as_slice()[0];
        let ParsedRulePayload::Style { selectors: Some(selectors), .. } =
            &sheet.rules.as_slice()[root as usize].payload
        else {
            panic!("actual parsed unsupported selector")
        };
        let list = sheet.selectors.list(selectors.0);
        let selector = list.iter().next().unwrap();
        assert_eq!(match_node(dom, main, selector), Err(Incomplete::UnsupportedSelector), "{css}");
    }
    assert!(parser.finish().0 > 8);
}
