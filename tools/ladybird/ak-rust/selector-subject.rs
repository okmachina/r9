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

// The cascaded winner for one parsed-DOM element, decided by the exact
// upstream longhand winner/rollback function over real parsed declarations
// and matched selectors. Finite fixture placement (origin, layer, sheet
// and rule ranks) comes from this harness, not from parsed @layer or a
// full retained rule store.
fn cascaded_winner(
    dom: &Dom,
    node: usize,
    sources: &[(&str, crate::css::cascaded_properties::CascadeOrigin, u64)],
    property: u16,
) -> Option<libweb_css_parser::css::style_value_arc::StyleValueArc> {
    use crate::css::style::{
        cascade::{CascadePriority, ElementAttachment, PriorityInputs},
        pipeline::restricted_longhand::choose,
    };
    let context = ParseContext::default();
    let sheets: Vec<_> = sources
        .iter()
        .map(|(css, _, _)| {
            parse_shared_stylesheet(TokenizerInput::Latin1(css.as_bytes()), Some(&context))
        })
        .collect();
    let mut blocks = Vec::new();
    let mut values = Vec::new();
    for (sheet_rank, (sheet, &(_, origin, layer_rank))) in sheets.iter().zip(sources).enumerate() {
        for (rule_rank, &root) in sheet.roots.as_slice().iter().enumerate() {
            let ParsedRulePayload::Style { selectors: Some(selectors), declaration_block } =
                &sheet.rules.as_slice()[root as usize].payload
            else {
                panic!("unsupported rule")
            };
            let list = sheet.selectors.list(selectors.0);
            let spec = list
                .iter()
                .filter_map(|selector| match match_node(dom, node, selector) {
                    Ok(true) => Some(selector.specificity()),
                    Ok(false) => None,
                    Err(_) => panic!("unsupported selector"),
                })
                .max();
            let Some(specificity) = spec else { continue };
            let declarations = declaration_block.properties();
            let priorities = [false, true].map(|important| {
                CascadePriority::new(PriorityInputs {
                    origin,
                    important,
                    context_depth: 0,
                    element_attachment: ElementAttachment::Rule,
                    layer_rank,
                    specificity,
                    scope_proximity: 0,
                    sheet_rank: sheet_rank as u64,
                    rule_rank: rule_rank as u64,
                })
            });
            blocks.push((declarations.entries(), priorities));
            values.push(declarations.values());
        }
    }
    choose(&blocks, property).map(|(block, index)| values[block][index].clone())
}

// Fetch the exact three complete original rules relevant to block display
// and body margin in the trusted body/div profile. The rest of Default.css
// (including nested, namespace and unsupported selectors) is not admitted.
fn default_block_rules() -> String {
    let source = include_str!("../../Libraries/LibWeb/CSS/Default.css");
    let mut css = String::new();
    for start in [
        "\nbody {",
        "\nhtml, body {",
        "\naddress, blockquote, center, dialog, div, figure, figcaption, footer, form,",
    ] {
        let mut matches = source.match_indices(start);
        let (begin, _) = matches.next().expect("pinned UA rule");
        assert!(matches.next().is_none(), "ambiguous pinned UA rule");
        let rule = &source[begin..];
        let end = rule.find('}').expect("complete pinned UA rule");
        css.push_str(&rule[..=end]);
    }
    css
}

struct ParsedDocument {
    elements: Vec<crate::css::computed_values::NativeDocumentElement>,
    canvas_background: Option<libweb_css_parser::css::style_value::RetainedStyleValueData>,
}

fn parse_document(html: &str, ua_body: bool, reftest_font: bool) -> ParsedDocument {
    use crate::css::cascaded_properties::CascadeOrigin::{Author, UserAgent};
    use libweb_css_parser::css::{
        property_metadata::property_id_from_name, style_value::RetainedStyleValueData,
    };
    let properties: [&[u8]; 9] = [
        b"font-family",
        b"font-size",
        b"font-weight",
        b"font-width",
        b"line-height",
        b"font-variant-emoji",
        b"math-style",
        b"math-shift",
        b"math-depth",
    ];
    let document_parser = parse(&[html]);
    let document_dom = &document_parser.dom;
    let style_node = document_dom
        .nodes
        .iter()
        .enumerate()
        .find_map(|(node, _)| {
            let (name, _) = html_parts(document_dom, node)?;
            name.iter()
                .copied()
                .eq("style".encode_utf16())
                .then_some(node)
        })
        .expect("parsed embedded style");
    let [stylesheet_text] = document_dom.node(style_node).children.as_slice() else {
        panic!("single stylesheet text node");
    };
    let Kind::Text(stylesheet_text) = &document_dom.node(*stylesheet_text).kind else {
        panic!("parsed stylesheet text");
    };
    let document_css = String::from_utf16(stylesheet_text).expect("stylesheet UTF-16");
    assert!(document_css.is_ascii(), "restricted ASCII stylesheet");
    let root = document_dom
        .nodes
        .iter()
        .enumerate()
        .find_map(|(node, _)| {
            let (name, attrs) = html_parts(document_dom, node)?;
            let is_root = if ua_body {
                name.iter().copied().eq("body".encode_utf16())
            } else {
                attrs.iter().any(|a| {
                    unqualified(a, "id") && a.value.iter().copied().eq("scene".encode_utf16())
                })
            };
            is_root.then_some(node)
        })
        .unwrap();
    let defaults = ua_body.then(default_block_rules);
    let mut sources = Vec::new();
    if let Some(defaults) = &defaults {
        sources.push((defaults.as_str(), UserAgent, 0));
    }
    if reftest_font {
        // Explicit deterministic test environment, not a modification
        // of either upstream page or an implementation of general UA fonts.
        sources.push(("body {font-family:'Fira Code'; font-size:16px; font-weight:400; font-width:100%; line-height:16px; font-variant-emoji:text; math-style:normal; math-shift:normal; math-depth:0}", UserAgent, 0));
    }
    sources.push((document_css.as_str(), Author, 0));
    let canvas_background = reftest_font
        .then(|| {
            let html = document_dom
                .nodes
                .iter()
                .enumerate()
                .find_map(|(node, _)| {
                    let (name, _) = html_parts(document_dom, node)?;
                    name.iter()
                        .copied()
                        .eq("html".encode_utf16())
                        .then_some(node)
                })
                .expect("parsed HTML document element");
            let id = property_id_from_name(b"background-color").unwrap();
            cascaded_winner(document_dom, html, &sources, id).map(RetainedStyleValueData::from_arc)
        })
        .flatten();
    let mut document = Vec::new();
    let mut pending = vec![(root, None)];
    while let Some((node, parent)) = pending.pop() {
        let index = document.len();
        assert!(index < 32, "bounded document profile");
        if ua_body {
            let (name, _) = html_parts(document_dom, node).expect("restricted HTML element");
            assert!(
                name.iter()
                    .copied()
                    .eq(if parent.is_none() { "body" } else { "div" }.encode_utf16()),
                "unsupported UA element"
            );
        }
        let winners = properties
            .into_iter()
            .chain([
                b"color".as_slice(),
                b"width",
                b"height",
                b"box-sizing",
                b"text-align",
                b"text-align-last",
                b"min-width",
                b"max-width",
                b"min-height",
                b"max-height",
                b"display",
                b"background-color",
                b"padding-top",
                b"padding-right",
                b"padding-bottom",
                b"padding-left",
                b"margin-top",
                b"margin-right",
                b"margin-bottom",
                b"margin-left",
                b"border-top-width",
                b"border-right-width",
                b"border-bottom-width",
                b"border-left-width",
                b"border-top-style",
                b"border-right-style",
                b"border-bottom-style",
                b"border-left-style",
                b"border-top-color",
                b"border-right-color",
                b"border-bottom-color",
                b"border-left-color",
            ])
            .filter_map(|name| {
                let id = property_id_from_name(name).unwrap();
                let value = cascaded_winner(document_dom, node, &sources, id)?;
                Some((id, RetainedStyleValueData::from_arc(value)))
            })
            .collect();
        let mut text: Vec<_> = document_dom
            .node(node)
            .children
            .iter()
            .filter_map(|&child| match &document_dom.node(child).kind {
                Kind::Text(text) => Some((child, text.clone())),
                _ => None,
            })
            .collect();
        if reftest_font && parent.is_none() {
            // Body contains whitespace between block children; the DOM
            // retains these actual nodes but no anonymous box is generated
            // for a whitespace-only collapsed inter-block run in this profile.
            assert!(!text.is_empty());
            assert!(
                text.iter().all(|(_, units)| !units.is_empty()
                    && units.iter().all(|c| matches!(*c, 9 | 10 | 12 | 13 | 32))),
                "non-whitespace body text outside profile"
            );
            text.clear();
        }
        document.push(crate::css::computed_values::NativeDocumentElement {
            node,
            parent,
            winners,
            text,
        });
        pending.extend(
            document_dom
                .node(node)
                .children
                .iter()
                .rev()
                .filter(|&&child| html_parts(document_dom, child).is_some())
                .map(|&child| (child, Some(index))),
        );
    }
    ParsedDocument {
        elements: document,
        canvas_background,
    }
}

// This is only the trusted CI route. It is not an untrusted WebContent API.
pub(crate) fn run_fetched_document_fixture(html: &str, mode: u32) {
    let reftest = matches!(mode, 5..=8 | 13..=14);
    let ParsedDocument {
        elements: document,
        canvas_background,
    } = parse_document(html, mode == 4 || reftest, reftest);
    match mode {
        0 | 1 | 3 | 16 => crate::css::computed_values::verify_fetched_document(
            &document,
            match mode {
                0 => crate::replay_probe::DocumentScene::Fetched,
                1 => crate::replay_probe::DocumentScene::FetchedMulti,
                3 => crate::replay_probe::DocumentScene::FetchedFixed,
                _ => crate::replay_probe::DocumentScene::FetchedAligned,
            },
        ),
        2 | 4 | 9..=12 | 15 => crate::css::computed_values::verify_fetched_boxes(
            &document,
            match mode {
                2 => crate::replay_probe::BoxesScene::Plain,
                4 => crate::replay_probe::BoxesScene::Ua,
                9 => crate::replay_probe::BoxesScene::Borders,
                10 => crate::replay_probe::BoxesScene::Margins,
                11 => crate::replay_probe::BoxesScene::Sizing,
                12 => crate::replay_probe::BoxesScene::MinMax,
                _ => crate::replay_probe::BoxesScene::AutoMargins,
            },
        ),
        5..=8 | 13..=14 => {
            use crate::replay_probe::ColorReftest;
            let (source, profile, reference) = match mode {
                5 => (
                    include_str!("../../Tests/LibWeb/Ref/input/color-rgb.html"),
                    ColorReftest::Rgb,
                    false,
                ),
                6 => (
                    include_str!("../../Tests/LibWeb/Ref/expected/color-rgb-ref.html"),
                    ColorReftest::Rgb,
                    true,
                ),
                7 => (
                    include_str!("../../Tests/LibWeb/Ref/input/color-hwb.html"),
                    ColorReftest::Hwb,
                    false,
                ),
                8 => (
                    include_str!("../../Tests/LibWeb/Ref/expected/color-hwb-ref.html"),
                    ColorReftest::Hwb,
                    true,
                ),
                13 => (
                    include_str!("../../Tests/LibWeb/Ref/input/color-oklch.html"),
                    ColorReftest::Oklch,
                    false,
                ),
                14 => (
                    include_str!("../../Tests/LibWeb/Ref/expected/color-oklch-ref.html"),
                    ColorReftest::Oklch,
                    true,
                ),
                _ => unreachable!(),
            };
            assert_eq!(html, source, "actual fetched upstream reftest bytes differ");
            crate::css::computed_values::verify_fetched_color_reftest(
                &document,
                canvas_background,
                profile,
                reference,
            );
        }
        _ => panic!("unsupported trusted document fixture"),
    }
}

pub(crate) fn run_cascade_fixture() {
    use crate::css::cascaded_properties::CascadeOrigin::{self, *};
    use libweb_css_parser::css::{
        property_metadata::property_id_from_name,
        style_compute::{FfiFontMetrics, FfiLengthResolutionContext, absolutize_length},
        style_value::StyleValueData,
    };
    let parser = parse(&[
        r#"<!doctype html><p id="main" class="note">text</p><p id="other" class="note">other</p><p id="wrapped">hello world</p><img id="layout-a"><img id="layout-b"><img id="layout-c"><img id="layout-d"><img id="layout-e"><fieldset id="field"><legend id="legend">L</legend></fieldset><input id="control" type="checkbox"><wbr id="break">"#,
    ]);
    let dom = &parser.dom;
    let node_for = |id: &str| {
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
            .unwrap()
    };
    let width = property_id_from_name(b"width").unwrap();
    let winner = |id: &str, sources: &[(&str, CascadeOrigin, u64)], property: u16| {
        cascaded_winner(dom, node_for(id), sources, property)
    };
    let compute_with = |id: &str,
                        sources: &[(&str, CascadeOrigin, u64)],
                        resolution: &FfiLengthResolutionContext| {
        winner(id, sources, width).map(|value| match &*value {
            StyleValueData::Length { value, unit } => {
                let result = absolutize_length(*value, usize::from(*unit), resolution);
                (
                    result.handled,
                    result.changed,
                    result.resolved_viewport_relative_length,
                    result.px,
                )
            }
            _ => panic!("unsupported winning value"),
        })
    };
    let compute = |id: &str, sources: &[(&str, CascadeOrigin, u64)]| {
        compute_with(id, sources, &FfiLengthResolutionContext::default()).map(|r| {
            assert!(r.0);
            r.3
        })
    };
    let basic = [(
        "p {width:10px} .note {width:20px} #main {width:30px} #main {width:31px} #absent {width:99px!important}",
        Author,
        0,
    )];
    assert_eq!(compute("main", &basic), Some(31.0));
    assert_eq!(compute("other", &basic), Some(20.0));
    let importance = [("#main {width:31px} p.note {width:42px!important}", Author, 0)];
    assert_eq!(compute("main", &importance), Some(42.0));
    assert_eq!(
        compute("main", &[importance[0], ("p {width:51px!important}", User, 0)]),
        Some(51.0)
    );
    assert_eq!(
        compute(
            "main",
            &[
                importance[0],
                ("p {width:51px!important}", User, 0),
                ("p {width:61px!important}", UserAgent, 0)
            ]
        ),
        Some(61.0)
    );
    assert_eq!(
        compute(
            "main",
            &[("p {width:25px}", User, 0), ("p {width:44px} #main {width:revert}", Author, 0)]
        ),
        Some(25.0)
    );
    assert_eq!(compute("main", &[("p {width:44px} #main {width:revert}", Author, 0)]), None);
    assert_eq!(
        compute("main", &[("#main {width:19px}", Author, 1), ("p {width:26px}", Author, 2)]),
        Some(26.0)
    );
    assert_eq!(
        compute(
            "main",
            &[("p {width:19px!important}", Author, 1), ("#main {width:26px!important}", Author, 2)]
        ),
        Some(19.0)
    );
    assert_eq!(
        compute(
            "main",
            &[("p {width:19px}", Author, 1), ("#main {width:revert-layer}", Author, 2)]
        ),
        Some(19.0)
    );
    assert_eq!(
        compute("main", &[("p {width:13px} #main {width:revert-rule}", Author, 0)]),
        Some(13.0)
    );
    // Actual typed winners feed Ladybird's original style_compute length
    // resolver. Contexts are explicit fixture inputs, not a retained style
    // group, computed font selection, layout box, or container query engine.
    let metrics = FfiFontMetrics::new(20.0, [9.0, 14.0, 10.0], 24.0);
    let root = FfiFontMetrics::new(16.0, [8.0, 12.0, 8.0], 19.0);
    let resolution =
        FfiLengthResolutionContext::new((800.0, 600.0), (metrics, false), (root, true), true);
    let resolve = |css: &str, context: &FfiLengthResolutionContext| {
        compute_with("main", &[(css, Author, 0)], context).unwrap()
    };
    for (css, expected) in [
        ("p {width:2in}", (true, true, false, 192.0)),
        ("p {width:3em} #main {width:2em}", (true, true, false, 40.0)),
        ("p {width:2rem}", (true, true, true, 32.0)),
        ("p {width:2ex}", (true, true, false, 18.0)),
        ("p {width:2ch}", (true, true, false, 20.0)),
        ("p {width:2lh}", (true, true, false, 48.0)),
        ("p {width:10vw}", (true, true, true, 80.0)),
        ("p {width:10vh}", (true, true, true, 60.0)),
        ("p {width:10vi}", (true, true, true, 80.0)),
        ("p {width:10vmin}", (true, true, true, 60.0)),
        ("p {width:42px}", (true, false, false, 42.0)),
        ("p {width:10cqw}", (false, false, false, 0.0)),
    ] {
        assert_eq!(resolve(css, &resolution), expected, "{css}");
    }
    let vertical =
        FfiLengthResolutionContext { subject_inline_axis_is_horizontal: false, ..resolution };
    assert_eq!(resolve("p {width:10vi}", &vertical), (true, true, true, 60.0));
    let container = FfiLengthResolutionContext {
        has_container_width_basis: true,
        has_container_height_basis: true,
        container_width_basis: 300.0,
        container_height_basis: 200.0,
        ..resolution
    };
    assert_eq!(resolve("p {width:10cqw}", &container), (true, true, false, 30.0));
    assert_eq!(resolve("p {width:10cqmin}", &container), (true, true, false, 20.0));
    let zoomed = FfiLengthResolutionContext { zoom: 2.0, ..resolution };
    assert_eq!(resolve("p {width:42px}", &zoomed), (true, true, false, 84.0));
    assert_eq!(resolve("p {width:10vw}", &zoomed), (true, true, true, 160.0));
    // CSS math uses the same actual declared value and original upstream
    // computed-value simplifier. Resolve a percentage only at a known
    // containing-block basis, not at cascade/computation time.
    use libweb_css_parser::css::calc::{
        AbsolutizedCalculation, absolutize_calculation_value,
        resolve_calculated_length_percentage_with_context,
    };
    let calc_winner = |css: &str| winner("main", &[(css, Author, 0)], width).unwrap();
    let actual_calculated =
        |css: &str, context: &FfiLengthResolutionContext, bases: &[(f64, f64)]| {
            let value = calc_winner(css);
            assert!(matches!(&*value, StyleValueData::Calculated(_)), "{css}");
            let computed = absolutize_calculation_value(&value, context, None, &[])
                .expect("actual upstream calculation");
            for &(basis, expected) in bases {
                let value = match &computed {
                    AbsolutizedCalculation::Unchanged => &*value,
                    AbsolutizedCalculation::Value(value) => value,
                    AbsolutizedCalculation::Percentage(_) => {
                        panic!("fixture requires mixed or dimensional value")
                    }
                };
                let result = match value {
                    StyleValueData::Length { value, unit } => {
                        let resolved = absolutize_length(
                            *value,
                            usize::from(*unit),
                            &FfiLengthResolutionContext::default(),
                        );
                        assert!(resolved.handled);
                        Some(resolved.px)
                    }
                    StyleValueData::Calculated(_) => {
                        resolve_calculated_length_percentage_with_context(value, basis, context)
                    }
                    _ => panic!("unsupported calculation result"),
                };
                assert_eq!(result, Some(expected), "{css} at {basis}");
            }
            computed
        };
    assert!(matches!(
        actual_calculated("p {width:calc(2em + 3px)}", &resolution, &[(100.0, 43.0)]),
        AbsolutizedCalculation::Value(StyleValueData::Length { .. })
    ));
    assert!(matches!(
        actual_calculated(
            "p {width:99px} #main {width:calc(50% - 2em)}",
            &resolution,
            &[(200.0, 60.0), (400.0, 160.0)]
        ),
        AbsolutizedCalculation::Value(StyleValueData::Calculated(_))
    ));
    actual_calculated("p {width:clamp(10px, 5vw, 80px)}", &resolution, &[(400.0, 40.0)]);
    actual_calculated("p {width:min(100px, 25vw)}", &resolution, &[(400.0, 100.0)]);
    actual_calculated("p {width:max(10px, calc(1em + 2px))}", &resolution, &[(400.0, 22.0)]);
    let unresolved = calc_winner("p {width:calc(10cqw + 2px)}");
    assert!(matches!(&*unresolved, StyleValueData::Calculated(_)));
    assert!(absolutize_calculation_value(&unresolved, &resolution, None, &[]).is_none());
    actual_calculated("p {width:calc(10cqw + 2px)}", &container, &[(400.0, 32.0)]);
    assert!(winner("main", &[("p {width:calc(20px + 5s)}", Author, 0)], width).is_none());
    // Actual native color resolution. A supplied scheme and the actual
    // cascaded foreground provide context; no inherited group or layout
    // record is synthesized.
    use libweb_css_parser::css::color_resolution::{
        ColorResolutionInput, EMPTY_INPUT, PREFERRED_COLOR_SCHEME_DARK, Rgba, to_color,
    };
    let color = property_id_from_name(b"color").unwrap();
    let background = property_id_from_name(b"background-color").unwrap();
    let rgba = |r, g, b, a| Some(Rgba { r, g, b, a });
    let resolve_color = |id: &str, css: &str, property: u16, input: &ColorResolutionInput| {
        winner(id, &[(css, Author, 0)], property).and_then(|value| to_color(&value, input))
    };
    let css = "p {color:red} #main {color:#123456} #absent {color:lime!important}";
    assert_eq!(resolve_color("main", css, color, &EMPTY_INPUT), rgba(18, 52, 86, 255));
    assert_eq!(resolve_color("other", css, color, &EMPTY_INPUT), rgba(255, 0, 0, 255));
    for (css, expected) in [
        ("p {color:#12345680}", rgba(18, 52, 86, 128)),
        ("p {color:rgb(100% 0% 0% / 50%)}", rgba(255, 0, 0, 128)),
        ("p {color:hsl(120 100% 50%)}", rgba(0, 255, 0, 255)),
        ("p {color:color(srgb 0 0 1)}", rgba(0, 0, 255, 255)),
        ("p {color:color-mix(in srgb, red 50%, blue 50%)}", rgba(128, 0, 128, 255)),
        ("p {color:transparent}", rgba(0, 0, 0, 0)),
        ("p {color:Canvas}", rgba(255, 255, 255, 255)),
        ("p {color:light-dark(#fff, #000)}", rgba(255, 255, 255, 255)),
        ("p {color:rgb(1 2)}", None),
    ] {
        assert_eq!(resolve_color("main", css, color, &EMPTY_INPUT), expected, "{css}");
    }
    let dark = ColorResolutionInput { scheme: Some(PREFERRED_COLOR_SCHEME_DARK), ..EMPTY_INPUT };
    assert_eq!(resolve_color("main", "p {color:Canvas}", color, &dark), rgba(28, 28, 30, 255));
    assert_eq!(
        resolve_color("main", "p {color:light-dark(#fff, #000)}", color, &dark),
        rgba(0, 0, 0, 255)
    );
    let css = "#main {color:#25804b; background-color:currentColor} #other {color:#fcba03; background-color:currentColor}";
    let mut colors = Vec::new();
    for (id, expected) in [("main", rgba(37, 128, 75, 255)), ("other", rgba(252, 186, 3, 255))] {
        let foreground = winner(id, &[(css, Author, 0)], color).unwrap();
        let input = ColorResolutionInput {
            current_color: to_color(&foreground, &EMPTY_INPUT),
            current_color_value: Some(&foreground),
            ..EMPTY_INPUT
        };
        assert_eq!(input.current_color, expected);
        let resolved = resolve_color(id, css, background, &input);
        assert_eq!(resolved, expected);
        let Rgba { r, g, b, a } = resolved.unwrap();
        colors.push([r, g, b, a]);
    }
    let value = calc_winner("p {width:99px} #main {width:calc(50% - 2em)}");
    let computed = absolutize_calculation_value(&value, &resolution, None, &[]).unwrap();
    let AbsolutizedCalculation::Value(computed) = computed else {
        panic!("expected computed mixed length");
    };
    let px =
        resolve_calculated_length_percentage_with_context(&computed, 200.0, &resolution).unwrap();
    assert_eq!(px, 60.0);
    crate::replay_probe::paint_css_fixture(px as i32, colors.try_into().unwrap());
    // Computed box model (#349): actual cascaded margin/border/padding and
    // content-size longhands, resolved through the same pinned length and
    // calculation machinery, derive the painted geometry. Longhands only;
    // no shorthand expansion, margin collapsing or auto sizing is claimed.
    let box_css = "p {margin-left:2px; margin-top:3px; \
        border-left-width:2px; border-right-width:3px; \
        border-top-width:2px; border-bottom-width:4px; \
        border-left-style:solid; border-right-style:solid; \
        border-top-style:solid; border-bottom-style:solid; \
        padding-left:5px; padding-right:6px; padding-top:4px; \
        padding-bottom:7px; width:40px; height:18px; \
        background-color:#25804b; border-top-color:#b91c1c; \
        border-right-color:#1d4ed8; border-bottom-color:#6d28d9; \
        border-left-color:#fcba03} \
        #main {margin-left:9px; padding-left:calc(0.5em - 2px)} \
        #absent {margin-left:99px!important; width:99px!important}";
    // Independently assert the cascaded border styles before painting:
    // the initial style is `none`, which would make every effective
    // border width zero regardless of the declared widths.
    use libweb_css_parser::css::css_enums::keyword_from_ascii_case_insensitive;
    let keyword = |name: &str| {
        keyword_from_ascii_case_insensitive(&name.encode_utf16().collect::<Vec<_>>())
            .expect("known CSS keyword")
    };
    let box_style = |name: &[u8], css: &str| -> u16 {
        let property = property_id_from_name(name).unwrap();
        let value = winner("main", &[(css, Author, 0)], property)
            .unwrap_or_else(|| panic!("cascaded {}", String::from_utf8_lossy(name)));
        let StyleValueData::Keyword { keyword } = &*value else {
            panic!("cascaded border style is a keyword");
        };
        *keyword
    };
    for side in [b"left".as_slice(), b"right", b"top", b"bottom"] {
        let mut name = b"border-".to_vec();
        name.extend_from_slice(side);
        name.extend_from_slice(b"-style");
        assert_eq!(box_style(&name, box_css), keyword("solid"), "solid border style");
    }
    // Negative case: `none`/`hidden` styles zero the effective width even
    // though a width is declared.
    let hidden_css = "p {border-left-width:2px; border-left-style:none; \
        border-right-width:3px; border-right-style:hidden}";
    let effective_width = |width: i32, style: u16| {
        if style == keyword("none") || style == keyword("hidden") { 0 } else { width }
    };
    assert_eq!(effective_width(2, box_style(b"border-left-style", hidden_css)), 0);
    assert_eq!(effective_width(3, box_style(b"border-right-style", hidden_css)), 0);
    assert_eq!(effective_width(2, box_style(b"border-left-style", box_css)), 2);
    let box_length = |name: &[u8]| -> i32 {
        let property = property_id_from_name(name).unwrap();
        let value = winner("main", &[(box_css, Author, 0)], property)
            .unwrap_or_else(|| panic!("cascaded {}", String::from_utf8_lossy(name)));
        let px = match &*value {
            StyleValueData::Length { value, unit } => {
                let resolved = absolutize_length(*value, usize::from(*unit), &resolution);
                assert!(resolved.handled);
                resolved.px
            }
            StyleValueData::Calculated(_) => {
                let computed = absolutize_calculation_value(&value, &resolution, None, &[])
                    .expect("actual upstream calculation");
                let AbsolutizedCalculation::Value(value) = &computed else {
                    panic!("box fixture requires a dimensional calculation");
                };
                // The simplifier may fold the calculation to a plain
                // length; only a still-calculated value goes through
                // deferred percentage resolution.
                match value {
                    StyleValueData::Length { value, unit } => {
                        let resolved = absolutize_length(*value, usize::from(*unit), &resolution);
                        assert!(resolved.handled);
                        resolved.px
                    }
                    StyleValueData::Calculated(_) => {
                        resolve_calculated_length_percentage_with_context(value, 200.0, &resolution)
                            .expect("resolved box length")
                    }
                    _ => panic!("unsupported box calculation result"),
                }
            }
            _ => panic!("unsupported box value"),
        };
        assert_eq!(px.fract(), 0.0, "integral box length");
        px as i32
    };
    let geometry = [
        box_length(b"margin-left"),
        box_length(b"margin-top"),
        effective_width(box_length(b"border-left-width"), box_style(b"border-left-style", box_css)),
        effective_width(
            box_length(b"border-right-width"),
            box_style(b"border-right-style", box_css),
        ),
        effective_width(box_length(b"border-top-width"), box_style(b"border-top-style", box_css)),
        effective_width(
            box_length(b"border-bottom-width"),
            box_style(b"border-bottom-style", box_css),
        ),
        box_length(b"padding-left"),
        box_length(b"padding-right"),
        box_length(b"padding-top"),
        box_length(b"padding-bottom"),
        box_length(b"width"),
        box_length(b"height"),
    ];
    // Specificity wins margin-left (9, not 2); calc(0.5em - 2px) at the
    // explicit 20px font metrics gives padding-left 8.
    assert_eq!(geometry, [9, 3, 2, 3, 2, 4, 8, 6, 4, 7, 40, 18]);
    let box_color = |name: &[u8]| -> [u8; 4] {
        let property = property_id_from_name(name).unwrap();
        let Rgba { r, g, b, a } =
            resolve_color("main", box_css, property, &EMPTY_INPUT).expect("cascaded box color");
        [r, g, b, a]
    };
    crate::replay_probe::paint_box_model_fixture(crate::replay_probe::BoxModelPaint {
        geometry,
        colors: [
            box_color(b"background-color"),
            box_color(b"border-top-color"),
            box_color(b"border-right-color"),
            box_color(b"border-bottom-color"),
            box_color(b"border-left-color"),
        ],
    });

    // Genuine retained surround group, using the cascade over the parsed DOM.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = "p {left:5px; top:auto; right:10%; bottom:calc(50% - 2em); margin-top:-3px; margin-right:auto; margin-bottom:8%; margin-left:2px; padding-top:4px; padding-right:5%; padding-bottom:calc(20% - 2px); padding-left:1px} #main {margin-left:9px; padding-left:calc(0.5em - 2px)}";
        let longhands: [&[u8]; 12] = [
            b"top",
            b"right",
            b"bottom",
            b"left",
            b"margin-top",
            b"margin-right",
            b"margin-bottom",
            b"margin-left",
            b"padding-top",
            b"padding-right",
            b"padding-bottom",
            b"padding-left",
        ];
        let values = longhands.map(|name| {
            let value = winner(
                "main",
                &[(css, Author, 0)],
                property_id_from_name(name).unwrap(),
            )
            .unwrap();
            if matches!(&*value, StyleValueData::Calculated(_)) {
                let AbsolutizedCalculation::Value(computed) =
                    absolutize_calculation_value(&value, &resolution, None, &[]).unwrap()
                else {
                    panic!("surround group requires a dimensional calculation");
                };
                RetainedStyleValueData::from_owned(computed)
            } else {
                RetainedStyleValueData::from_arc(value)
            }
        });
        crate::css::computed_values::verify_surround_publication(values);
        println!(
            "r9 actual retained surround style group: auto, mixed bases, sharing and retained values ok"
        );
    }

    // One computed table combines winners from a real element, rather than
    // building independent payloads in the per-group parity fixtures.
    let nonfont_css = "#main {color:#123456; background-color:#abcdef; display:block; width:80px; column-width:42px; border-top-color:currentColor; border-top-style:solid; border-top-width:.25px; border-right-width:thick; border-bottom-width:3.75px; border-left-width:1mm; outline-width:thin; column-rule-width:thick; row-rule-width:medium; corner-top-left-shape:squircle; corner-top-right-shape:round; corner-bottom-left-shape:scoop; corner-bottom-right-shape:notch}";
    let nonfont_properties: [&[u8]; 18] = [
        b"color",
        b"background-color",
        b"display",
        b"width",
        b"column-width",
        b"border-top-color",
        b"border-top-style",
        b"border-top-width",
        b"border-right-width",
        b"border-bottom-width",
        b"border-left-width",
        b"outline-width",
        b"column-rule-width",
        b"row-rule-width",
        b"corner-top-left-shape",
        b"corner-top-right-shape",
        b"corner-bottom-left-shape",
        b"corner-bottom-right-shape",
    ];
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        crate::css::computed_values::verify_native_nonfont_assembly(
            nonfont_properties
                .into_iter()
                .map(|name| {
                    let id = property_id_from_name(name).unwrap();
                    (
                        id,
                        RetainedStyleValueData::from_arc(
                            winner("main", &[(nonfont_css, Author, 0)], id).unwrap(),
                        ),
                    )
                })
                .collect(),
        );
    }

    // Bind real, same-process font resources to the original font group.
    // Neither a browser font service nor an interprocess pointer path.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let font_css = "#main, #other {font-family:'Fira Code'; font-size:16px; font-weight:400; font-width:100%; line-height:24px; font-variant-emoji:text; math-style:normal; math-shift:normal; math-depth:2} #other {line-height:28px}";
        let properties: [&[u8]; 9] = [
            b"font-family",
            b"font-size",
            b"font-weight",
            b"font-width",
            b"line-height",
            b"font-variant-emoji",
            b"math-style",
            b"math-shift",
            b"math-depth",
        ];
        let entries = |element| {
            properties
                .into_iter()
                .map(|name| {
                    let id = property_id_from_name(name).unwrap();
                    (
                        id,
                        RetainedStyleValueData::from_arc(
                            winner(element, &[(font_css, Author, 0)], id).unwrap(),
                        ),
                    )
                })
                .collect()
        };
        let layout_css = "#main {margin-left:10%; margin-right:auto; padding-top:5%; align-content:center; height:48px; padding-left:4px; padding-right:6px; padding-bottom:3px; margin-top:2px; border-right-style:solid; min-width:84px; max-width:70px}";
        let layout_properties: [&[u8]; 12] = [
            b"margin-left",
            b"margin-right",
            b"padding-top",
            b"align-content",
            b"height",
            b"padding-left",
            b"padding-right",
            b"padding-bottom",
            b"margin-top",
            b"border-right-style",
            b"min-width",
            b"max-width",
        ];
        let all_css = [
            (nonfont_css, Author, 0),
            (font_css, Author, 1),
            (layout_css, Author, 2),
        ];
        let full = nonfont_properties
            .into_iter()
            .chain(properties)
            .chain(layout_properties)
            .map(|name| {
                let id = property_id_from_name(name).unwrap();
                (
                    id,
                    RetainedStyleValueData::from_arc(winner("main", &all_css, id).unwrap()),
                )
            })
            .collect();
        // Two actual adjacent DOM elements, in parsed order. Their CSS
        // winners are separately materialized (no copied geometry or style).
        let first = node_for("main");
        let second = node_for("other");
        let container = dom.node(first).parent.unwrap();
        assert_eq!(dom.node(second).parent, Some(container));
        let children = &dom.node(container).children;
        assert!(children.windows(2).any(|pair| pair == [first, second]));
        let common = nonfont_css.replace("#main", "#main,#other");
        let flow_css = "#main,#other {margin-right:0px; padding-top:0px; padding-left:0px; padding-right:0px; padding-bottom:0px; line-height:24px} #main {height:12px; margin-top:3px; margin-bottom:10px; margin-left:6px} #other {height:15px; margin-top:-4px; margin-bottom:8px; margin-left:20px}";
        let flow_properties: [&[u8]; 9] = [
            b"height",
            b"margin-top",
            b"margin-bottom",
            b"margin-left",
            b"margin-right",
            b"padding-top",
            b"padding-left",
            b"padding-right",
            b"padding-bottom",
        ];
        let flow_sources = [
            (common.as_str(), Author, 0),
            (font_css, Author, 1),
            (flow_css, Author, 2),
        ];
        let siblings = [first, second].map(|node| {
            nonfont_properties
                .into_iter()
                .chain(properties)
                .chain(flow_properties)
                .map(|name| {
                    let id = property_id_from_name(name).unwrap();
                    (
                        id,
                        RetainedStyleValueData::from_arc(
                            cascaded_winner(dom, node, &flow_sources, id).unwrap(),
                        ),
                    )
                })
                .collect::<Vec<_>>()
        });
        // Same actual parsed siblings, separately cascaded as auto-height
        // text-bearing blocks. Their line boxes, not hard-coded heights,
        // determine the block flow and the foreground positions.
        let integrated_css = "#main,#other {height:auto; margin-right:0px; padding-top:1px; padding-left:3px; padding-right:0px; padding-bottom:1px; line-height:24px} #main {margin-top:1px; margin-bottom:2px; margin-left:6px} #other {margin-top:-1px; margin-bottom:2px; margin-left:20px}";
        let integrated_sources = [
            (common.as_str(), Author, 0),
            (font_css, Author, 1),
            (integrated_css, Author, 2),
        ];
        let integrated = [first, second].map(|node| {
            nonfont_properties
                .into_iter()
                .chain(properties)
                .chain(flow_properties)
                .map(|name| {
                    let id = property_id_from_name(name).unwrap();
                    (
                        id,
                        RetainedStyleValueData::from_arc(
                            cascaded_winner(dom, node, &integrated_sources, id).unwrap(),
                        ),
                    )
                })
                .collect::<Vec<_>>()
        });
        let texts = [first, second].map(|node| {
            let [text_node] = dom.node(node).children.as_slice() else {
                panic!("single text node fixture");
            };
            let Kind::Text(text) = &dom.node(*text_node).kind else {
                panic!("expected parsed text");
            };
            text.clone()
        });
        let wrap_node = node_for("wrapped");
        let [wrap_text_node] = dom.node(wrap_node).children.as_slice() else {
            panic!("wrapped text node");
        };
        let Kind::Text(wrap_text) = &dom.node(*wrap_text_node).kind else {
            panic!("wrapped DOM text");
        };
        let wrap_common = nonfont_css.replace("#main", "#wrapped");
        let wrap_font = font_css.replace("#main, #other", "#wrapped");
        let wrap_css = "#wrapped {height:auto; margin-top:4px; margin-bottom:0px; margin-left:8px; margin-right:0px; padding-top:1px; padding-left:4px; padding-right:0px; padding-bottom:1px; line-height:24px; text-wrap-mode:wrap; word-break:normal; white-space-collapse:collapse}";
        let sources = [
            (wrap_common.as_str(), Author, 0),
            (wrap_font.as_str(), Author, 1),
            (wrap_css, Author, 2),
        ];
        let wrapped = nonfont_properties
            .into_iter()
            .chain(properties)
            .chain(flow_properties)
            .chain([
                b"text-wrap-mode".as_slice(),
                b"word-break".as_slice(),
                b"white-space-collapse".as_slice(),
            ])
            .map(|name| {
                let id = property_id_from_name(name).unwrap();
                (
                    id,
                    RetainedStyleValueData::from_arc(
                        cascaded_winner(dom, wrap_node, &sources, id).unwrap(),
                    ),
                )
            })
            .collect();
        // Walk the actual parsed HTML subtree in document order. Cascaded
        // winners are independently matched at each element, not copied
        // from the previous fixture or its sibling.
        let html = concat!(
            "<!doctype html><style>",
            "#scene {color:#123456; width:80px; display:block; font-family:'Fira Code'; font-size:16px; font-weight:400; font-width:100%; line-height:24px; font-variant-emoji:text; math-style:normal; math-shift:normal; math-depth:2} #scene {background-color:#dce6ef; padding:2px} #middle {width:60px; display:block; background-color:#7495b3; padding:2px} #leaf {width:inherit; color:inherit; display:block; background-color:#ffffff} #outside {width:initial; color:#aabbcc; display:block; background-color:#24384a; padding:2px}",
            r#"</style><section id="scene"><article id="middle"><p id="leaf">inner</p></article><p id="outside">outer</p></section>"#,
        );
        let document = parse_document(html, false, false).elements;
        let wrapped_document_html = html
            .replace("line-height:24px", "line-height:16px")
            .replace(">inner<", ">hello world<");
        let wrapped_document = parse_document(&wrapped_document_html, false, false).elements;
        crate::css::computed_values::verify_native_font_group(
            entries("main"),
            entries("other"),
            full,
            container,
            siblings,
            texts,
            crate::css::computed_values::NativeFlowFixtures {
                integrated,
                wrapped,
                wrap_text: wrap_text.clone(),
                wrap_node,
                wrap_text_node: *wrap_text_node,
                document,
                wrapped_document,
            },
        );
    }

    // Original typed BoxValues with the actual display/column-width cascade.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        use crate::layout::tree_builder::display_of;
        let css = "p {display:block; column-width:17px} #main {display:inline grid; column-width:42px}";
        let value = |name: &[u8]| RetainedStyleValueData::from_arc(
            winner("main", &[(css, Author, 0)], property_id_from_name(name).unwrap()).unwrap()
        );
        let display = display_of(&value(b"display"));
        crate::css::computed_values::verify_box_publication(display, value(b"column-width"));
        println!("r9 actual retained box style group: display, column width and trailing slots ok");
    }

    // Actual parsed/cascaded longhands feed original StyleBits storage.
    // These keyword winners are the admitted computed-value inputs; parent
    // inheritance and cross-property computed-value resolution are separate.
    {
        use crate::css::computed_value_types::StyleBits;
        use libweb_css_parser::css::{
            computed_values::{BitWord, StyleBitField},
            css_enums::{direction, keyword, writing_mode},
            style_value::RetainedStyleValueData,
        };
        use StyleBitField as Field;
        let css = "p {writing-mode:horizontal-tb; direction:ltr; position:static; overflow-x:visible} #main {writing-mode:vertical-rl; direction:rtl; visibility:hidden; text-orientation:upright; pointer-events:none; list-style-position:inside; border-collapse:collapse; caption-side:bottom; empty-cells:hide; text-align:center; white-space-collapse:preserve; text-wrap-mode:nowrap; word-break:break-all; text-align-last:right; hyphens:auto; text-combine-upright:all; position:relative; float:left; clear:both; overflow-x:hidden; overflow-y:scroll; box-sizing:border-box; unicode-bidi:isolate; table-layout:fixed}";
        let expected = [
            (Field::WritingMode, keyword::VERTICAL_RL),
            (Field::Direction, keyword::RTL),
            (Field::Visibility, keyword::HIDDEN),
            (Field::TextOrientation, keyword::UPRIGHT),
            (Field::PointerEvents, keyword::NONE),
            (Field::ListStylePosition, keyword::INSIDE),
            (Field::BorderCollapse, keyword::COLLAPSE),
            (Field::CaptionSide, keyword::BOTTOM),
            (Field::EmptyCells, keyword::HIDE),
            (Field::TextAlign, keyword::CENTER),
            (Field::WhiteSpaceCollapse, keyword::PRESERVE),
            (Field::TextWrapMode, keyword::NOWRAP),
            (Field::WordBreak, keyword::BREAK_ALL),
            (Field::TextAlignLast, keyword::RIGHT),
            (Field::Hyphens, keyword::AUTO),
            (Field::TextCombineUpright, keyword::ALL),
            (Field::Position, keyword::RELATIVE),
            (Field::Float, keyword::LEFT),
            (Field::Clear, keyword::BOTH),
            (Field::OverflowX, keyword::HIDDEN),
            (Field::OverflowY, keyword::SCROLL),
            (Field::BoxSizing, keyword::BORDER_BOX),
            (Field::UnicodeBidi, keyword::ISOLATE),
            (Field::TableLayout, keyword::FIXED),
        ];
        assert_eq!(Field::ALL.len(), expected.len());
        let values: Vec<_> = expected.iter().map(|&(field, expected_keyword)| {
            let retained = RetainedStyleValueData::from_arc(
                winner("main", &[(css, Author, 0)], field.property()).unwrap()
            );
            assert!(matches!(retained.optional_data(), Some(StyleValueData::Keyword { keyword }) if *keyword == expected_keyword));
            (field.property(), retained)
        }).collect();
        let value_of = |property: u16| &values.iter().find(|(id, _)| *id == property).unwrap().1;
        let bits = StyleBits::of_values(value_of, 1.25);
        assert_eq!(bits.inherited.effective_zoom(), 1.25);
        assert_eq!(bits.inherited.bits.flow(), (writing_mode::VERTICAL_RL, direction::RTL));
        assert_eq!(StyleBits::INITIAL.inherited.effective_zoom(), 1.0);
        assert_eq!(StyleBits::INITIAL.inherited.bits.flow(), (writing_mode::HORIZONTAL_TB, direction::LTR));

        // The original metadata supplies the independent code and bit mask
        // oracle. Every packed field must match, including all initial codes.
        let mut occupied = 0_u64;
        let raw = |bits: StyleBits| u64::from(bits.inherited.bits.0) | (u64::from(bits.reset.0) << 32);
        let mut expected_raw = 0_u64;
        for (field, expected_keyword) in expected {
            assert_eq!(Field::of(field.property()), Some(field));
            let mask = field.mask();
            assert_eq!(occupied & mask, 0);
            occupied |= mask;
            let wanted = field.code_of(expected_keyword).unwrap();
            let shift = field.shift() + if matches!(field.word(), BitWord::Reset) { 32 } else { 0 };
            expected_raw |= u64::from(wanted) << shift;
            assert_eq!(bits.get(field), wanted);
            assert!(matches!(bits.value(field).optional_data(), Some(StyleValueData::Keyword { keyword }) if *keyword == expected_keyword));
            assert_eq!(StyleBits::INITIAL.get(field), field.initial());
            // Exhaust every admitted generated enum code. An update must
            // not modify any other field, either word or effective zoom.
            for (code, &kw) in field.keywords().iter().enumerate() {
                let code = u8::try_from(code).unwrap();
                let changed = bits.with_value(field, RetainedStyleValueData::shared_keyword(kw));
                assert_eq!(changed, bits.with(field, code));
                assert_eq!(changed.get(field), code);
                assert_eq!(raw(changed) & !mask, raw(bits) & !mask);
                assert_eq!(changed.inherited.effective_zoom(), 1.25);
                assert!(matches!(changed.value(field).optional_data(), Some(StyleValueData::Keyword { keyword }) if *keyword == kw));
            }
        }
        assert_eq!(raw(bits), expected_raw);
        // Missing values leave the initial words unchanged except for the
        // supplied computed direction. No inherited cascade is simulated.
        let none = RetainedStyleValueData::none();
        let sparse = StyleBits::of_values(
            |property| if property == Field::Direction.property() { value_of(property) } else { &none },
            1.0,
        );
        assert_eq!(sparse, StyleBits::INITIAL.with(Field::Direction, direction::RTL));
        assert_eq!(sparse.reset, StyleBits::INITIAL.reset);
        drop(values);
        assert_eq!(bits.inherited.bits.flow(), (writing_mode::VERTICAL_RL, direction::RTL));
        println!("r9 actual style bit words: 24 cascade fields, enum roundtrip and flow ok");
    }

    // Complete original native alignment builder over real cascade winners.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = "p {flex-direction:row; column-gap:1px} #main {-webkit-box-orient:vertical; -webkit-box-align:start; -webkit-box-pack:end; flex-direction:column-reverse; flex-wrap:wrap-reverse; flex-basis:25%; flex-grow:2.5; flex-shrink:0.5; -webkit-box-flex:1.5; order:-2; -webkit-box-ordinal-group:3; align-content:last baseline; align-items:safe center; align-self:last baseline; justify-content:unsafe end; justify-items:safe center; justify-self:unsafe end; column-gap:calc(10% + 4px); row-gap:normal}";
        let value = |name: &[u8]| {
            let winner = winner("main", &[(css, Author, 0)], property_id_from_name(name).unwrap()).unwrap();
            if matches!(&*winner, StyleValueData::Calculated(_)) {
                let AbsolutizedCalculation::Value(computed) =
                    absolutize_calculation_value(&winner, &resolution, None, &[]).unwrap()
                else { panic!("alignment gap must resolve to a dimensional calculation"); };
                RetainedStyleValueData::from_owned(computed)
            } else {
                RetainedStyleValueData::from_arc(winner)
            }
        };
        let properties: [&[u8]; 14] = [
            b"-webkit-box-orient", b"-webkit-box-align", b"-webkit-box-pack",
            b"flex-direction", b"flex-wrap", b"flex-basis", b"align-content", b"align-items",
            b"align-self", b"justify-content", b"justify-items", b"justify-self",
            b"column-gap", b"row-gap",
        ];
        crate::css::computed_values::verify_alignment_publication(
            properties.map(value),
            [b"flex-grow".as_slice(), b"flex-shrink", b"-webkit-box-flex", b"order", b"-webkit-box-ordinal-group"].map(value),
        );
        println!("r9 actual retained alignment group: flex, baseline, safe overflow and gap ok");
    }

    // Actual native visual group typed payloads, using genuine cascade
    // winners for admitted explicit px/line/color and retained layer values.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = "p {border-left-width:1px; background-color:#000000} #main {border-left-color:#123456; border-left-style:dashed; border-left-width:7px; border-top-color:currentColor; border-top-style:solid; border-top-width:3px; border-top-left-radius:5px 6px; background-color:#345678; background-repeat:no-repeat; background-size:12px 24px} #other {border-left-color:#fedcba; border-left-width:9px}";
        let inputs: [(&str, &[u8]); 12] = [
            ("main", b"border-left-color"), ("main", b"border-left-style"),
            ("main", b"border-left-width"), ("main", b"border-top-color"),
            ("main", b"border-top-style"), ("main", b"border-top-width"),
            ("main", b"border-top-left-radius"), ("other", b"border-left-color"),
            ("other", b"border-left-width"), ("main", b"background-color"),
            ("main", b"background-repeat"), ("main", b"background-size"),
        ];
        crate::css::computed_values::verify_visual_group_publication(inputs.map(|(id, name)| {
            RetainedStyleValueData::from_arc(winner(id, &[(css, Author, 0)], property_id_from_name(name).unwrap()).unwrap())
        }));
        println!("r9 actual retained visual groups: border layout/paint equality and background ownership ok");
        let border = "#main {border-left-color:#123456; border-left-style:dashed; border-left-width:7px; border-top-color:currentColor; border-top-style:solid; border-top-width:3px; border-right-color:#abcdef; border-right-style:none; border-right-width:9px; border-bottom-color:#fedcba; border-bottom-style:hidden; border-bottom-width:11px; border-top-left-radius:5px 6px; corner-top-left-shape:superellipse(2); corner-top-right-shape:superellipse(1); corner-bottom-left-shape:superellipse(1); corner-bottom-right-shape:superellipse(1)}";
        let names: [&[u8]; 17] = [b"border-left-color", b"border-left-style", b"border-left-width", b"border-top-color", b"border-top-style", b"border-top-width", b"border-right-color", b"border-right-style", b"border-right-width", b"border-bottom-color", b"border-bottom-style", b"border-bottom-width", b"border-top-left-radius", b"corner-top-left-shape", b"corner-top-right-shape", b"corner-bottom-left-shape", b"corner-bottom-right-shape"];
        crate::css::computed_values::verify_native_border_descriptor(names.into_iter().map(|name| {
            let id = property_id_from_name(name).unwrap();
            (id, RetainedStyleValueData::from_arc(winner("main", &[(border, Author, 0)], id).unwrap()))
        }).collect());
        let background = "#main {background-color:#345678; background-image:none,none,none; background-attachment:scroll,fixed; background-blend-mode:normal,multiply; background-clip:content-box,padding-box; background-origin:padding-box; background-position-x:10px; background-position-y:20px; background-repeat:no-repeat; background-size:12px 24px}";
        let names: [&[u8]; 10] = [b"background-color", b"background-image", b"background-attachment", b"background-blend-mode", b"background-clip", b"background-origin", b"background-position-x", b"background-position-y", b"background-repeat", b"background-size"];
        crate::css::computed_values::verify_native_background_descriptor(names.map(|name| {
            let id = property_id_from_name(name).unwrap();
            (id, RetainedStyleValueData::from_arc(winner("main", &[(background, Author, 0)], id).unwrap()))
        }));

    }

    // Actual inherited group typed payloads from real selector/cascade winners.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = "p {list-style-type:disc; cursor:auto} #main {list-style-type:square; list-style-image:none; quotes:none; border-spacing:3px 5px; ruby-align:center; ruby-position:under; caret-color:currentColor; accent-color:#123456; cursor:pointer; forced-color-adjust:none; interpolate-size:allow-keywords; image-rendering:pixelated} #other {border-spacing:3px 6px}";
        let names: [&[u8]; 12] = [
            b"list-style-type",
            b"list-style-image",
            b"quotes",
            b"border-spacing",
            b"ruby-align",
            b"ruby-position",
            b"caret-color",
            b"accent-color",
            b"cursor",
            b"forced-color-adjust",
            b"interpolate-size",
            b"image-rendering",
        ];
        crate::css::computed_values::verify_inherited_group_publication(names.map(|name| {
            RetainedStyleValueData::from_arc(
                winner(
                    "main",
                    &[(css, Author, 0)],
                    property_id_from_name(name).unwrap(),
                )
                .unwrap(),
            )
        }), RetainedStyleValueData::from_arc(
            winner("other", &[(css, Author, 0)], property_id_from_name(b"border-spacing").unwrap()).unwrap()
        ));
        println!("r9 actual retained inherited groups: list-table and UI sharing and ownership ok");
    }

    // Genuine canonical scrollbar and color-scheme winners, not fabricated values.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = "#main {caret-color:currentColor; accent-color:#123456; cursor:pointer; forced-color-adjust:none; interpolate-size:allow-keywords; scrollbar-color:#112233 #445566; color-scheme:only light dark; image-rendering:pixelated} #other {caret-color:auto; accent-color:auto; cursor:auto; forced-color-adjust:auto; interpolate-size:numeric-only; scrollbar-color:auto; color-scheme:normal; image-rendering:auto}";
        let names: [&[u8]; 8] = [b"caret-color", b"accent-color", b"cursor", b"forced-color-adjust", b"interpolate-size", b"scrollbar-color", b"color-scheme", b"image-rendering"];
        let entry = |id, name| {
            let property = property_id_from_name(name).unwrap();
            (property, RetainedStyleValueData::from_arc(winner(id, &[(css, Author, 0)], property).unwrap()))
        };
        crate::css::computed_values::verify_native_ui_table(names.map(|name| entry("main", name)), names.map(|name| entry("other", name)));
    }

    // Canonical content and genuine anchor materialization from parsed cascade winners.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = r#"p {content:normal; anchor-name:none} #main {content:"item" counter(list-item); counter-increment:list-item 2; counter-reset:list-item 3; counter-set:list-item 4; anchor-name:--first, --second; anchor-scope:--first; position-anchor:--second; position-area:top left; position-try-fallbacks:--fallback flip-block, bottom right; position-try-order:most-width; position-visibility:anchors-visible no-overflow} #other {content:"label" / counter(list-item); counter-reset:other-counter 2; anchor-name:none; anchor-scope:all; position-anchor:auto; position-area:none; position-try-fallbacks:none; position-try-order:normal; position-visibility:always} #layout-a {content:"plain"}"#;
        let input = |id: &str, name: &[u8]| {
            let property = property_id_from_name(name).unwrap();
            (
                property,
                RetainedStyleValueData::from_arc(
                    winner(id, &[(css, Author, 0)], property).unwrap(),
                ),
            )
        };
        let content: [&[u8]; 4] = [
            b"content",
            b"counter-increment",
            b"counter-reset",
            b"counter-set",
        ];
        let anchor: [&[u8]; 7] = [
            b"anchor-name",
            b"anchor-scope",
            b"position-anchor",
            b"position-area",
            b"position-try-fallbacks",
            b"position-try-order",
            b"position-visibility",
        ];
        crate::css::computed_values::verify_content_anchor_publication(
            content.map(|name| input("main", name)),
            input("other", b"content").1,
            input("layout-a", b"content").1,
            input("other", b"counter-reset").1,
            anchor.map(|name| input("main", name)),
            anchor.map(|name| input("other", name)),
        );
        println!(
            "r9 actual retained content and anchor groups: generated facts and anchor lowering ok"
        );
    }

    // Original text-decoration lowering and canonical mask handle materialization.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = "#main {text-decoration-line:underline line-through; text-decoration-thickness:3px; text-decoration-style:wavy; text-decoration-color:currentColor; white-space-trim:discard-before discard-after; mask-image:linear-gradient(red, blue); mask-type:alpha; clip-path:circle(35%); mask-mode:luminance; mask-repeat:no-repeat; mask-position:25% 75%; mask-clip:content-box; mask-origin:padding-box; mask-size:20px 30px; mask-composite:subtract; mask-border-source:linear-gradient(black, white); mask-border-slice:20; mask-border-width:2; mask-border-outset:1; mask-border-repeat:round; mask-border-mode:luminance} #other {text-decoration-line:overline; text-decoration-thickness:from-font; text-decoration-style:dotted; text-decoration-color:#123456; white-space-trim:discard-inner} #layout-a {text-decoration-line:none; text-decoration-thickness:auto; text-decoration-style:solid; text-decoration-color:currentColor; white-space-trim:none}";
        let input = |id: &str, name: &[u8]| {
            let property = property_id_from_name(name).unwrap();
            (
                property,
                RetainedStyleValueData::from_arc(
                    winner(id, &[(css, Author, 0)], property).unwrap(),
                ),
            )
        };
        let text: [&[u8]; 5] = [
            b"text-decoration-line",
            b"text-decoration-thickness",
            b"text-decoration-style",
            b"text-decoration-color",
            b"white-space-trim",
        ];
        let mask: [&[u8]; 16] = [
            b"mask-image",
            b"mask-type",
            b"clip-path",
            b"mask-mode",
            b"mask-repeat",
            b"mask-position",
            b"mask-clip",
            b"mask-origin",
            b"mask-size",
            b"mask-composite",
            b"mask-border-source",
            b"mask-border-slice",
            b"mask-border-width",
            b"mask-border-outset",
            b"mask-border-repeat",
            b"mask-border-mode",
        ];
        crate::css::computed_values::verify_text_mask_publication(
            text.map(|name| input("main", name)),
            text.map(|name| input("other", name)),
            text.map(|name| input("layout-a", name)),
            mask.map(|name| input("main", name)),
        );
        println!(
            "r9 actual retained text-reset and mask groups: original lowering and ownership ok"
        );
    }

    // Actual native misc-layout group typed payload, using genuine cascade
    // winners for admitted keyword/color/px and retained shape/rule values.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = "p {column-span:none; outline-width:1px} #main {column-span:all; break-before:page; break-after:avoid; break-inside:avoid; column-rule-style:dashed; box-decoration-break:clone; column-fill:auto; appearance:checkbox; outline-style:dotted; object-fit:cover; column-height:120px; outline-color:#123456; outline-width:5px; column-rule-color:currentColor; column-rule-width:2px; outline-offset:4px; object-position:25% 75%; shape-image-threshold:0.25; shape-margin:6px; shape-outside:circle(50%); content-visibility:auto; overflow-clip-margin-top:content-box 8px; column-rule-break:intersection; row-rule-break:none; rule-overlap:column-over-row; row-rule-color:#fedcba; row-rule-style:solid; row-rule-width:3px} #other {outline-color:#fedcba; outline-width:9px}";
        let inputs: [(&str, &[u8]); 30] = [
            ("main", b"column-span"),
            ("main", b"break-before"),
            ("main", b"break-after"),
            ("main", b"break-inside"),
            ("main", b"column-rule-style"),
            ("main", b"box-decoration-break"),
            ("main", b"column-fill"),
            ("main", b"appearance"),
            ("main", b"outline-style"),
            ("main", b"object-fit"),
            ("main", b"column-height"),
            ("main", b"outline-color"),
            ("main", b"outline-width"),
            ("main", b"column-rule-color"),
            ("main", b"column-rule-width"),
            ("main", b"outline-offset"),
            ("main", b"object-position"),
            ("main", b"shape-image-threshold"),
            ("main", b"shape-margin"),
            ("main", b"shape-outside"),
            ("main", b"content-visibility"),
            ("main", b"overflow-clip-margin-top"),
            ("main", b"column-rule-break"),
            ("main", b"row-rule-break"),
            ("main", b"rule-overlap"),
            ("main", b"row-rule-color"),
            ("main", b"row-rule-style"),
            ("main", b"row-rule-width"),
            ("other", b"outline-color"),
            ("other", b"outline-width"),
        ];
        crate::css::computed_values::verify_misc_layout_publication(inputs.map(|(id, name)| {
            RetainedStyleValueData::from_arc(
                winner(id, &[(css, Author, 0)], property_id_from_name(name).unwrap()).unwrap(),
            )
        }));
        println!(
            "r9 actual retained misc-layout group: appearance, breaks, outline, shape and gap rules ok"
        );
    }

    // Genuine upstream SVG reset and misc interaction field lowering.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = r#"#main {cx:12px; cy:25%; d:path("M0 0 L10 10"); r:8px; rx:15%; ry:auto; x:4px; y:5px; stop-color:currentColor; stop-opacity:.25; flood-color:#123456; flood-opacity:.75; vector-effect:non-scaling-stroke; alignment-baseline:middle; scroll-margin:1px 2px 3px -4px; scroll-padding:5% auto 7px 8px; view-transition-name:panel; will-change:opacity, transform; user-select:none; scroll-behavior:smooth; scroll-snap-align:start end; scroll-snap-stop:always; scroll-snap-type:y mandatory; scrollbar-gutter:stable both-edges; scrollbar-width:thin; overscroll-behavior-x:contain; overscroll-behavior-y:none; view-transition-class:none; touch-action:auto} #other {scroll-margin:0px; scroll-padding:auto; view-transition-name:none; will-change:auto; user-select:auto; scroll-behavior:auto; scroll-snap-align:center; scroll-snap-stop:normal; scroll-snap-type:x; scrollbar-gutter:auto; scrollbar-width:auto; overscroll-behavior-x:auto; overscroll-behavior-y:auto; view-transition-class:none; touch-action:auto} #layout-a {touch-action:none}"#;
        let input = |id: &str, name: &[u8]| {
            let property = property_id_from_name(name).unwrap();
            (
                property,
                RetainedStyleValueData::from_arc(
                    winner(id, &[(css, Author, 0)], property).unwrap(),
                ),
            )
        };
        let svg: [&[u8]; 14] = [
            b"cx",
            b"cy",
            b"d",
            b"r",
            b"rx",
            b"ry",
            b"x",
            b"y",
            b"stop-color",
            b"stop-opacity",
            b"flood-color",
            b"flood-opacity",
            b"vector-effect",
            b"alignment-baseline",
        ];
        let interaction: [&[u8]; 21] = [
            b"scroll-margin-top",
            b"scroll-margin-right",
            b"scroll-margin-bottom",
            b"scroll-margin-left",
            b"scroll-padding-top",
            b"scroll-padding-right",
            b"scroll-padding-bottom",
            b"scroll-padding-left",
            b"view-transition-name",
            b"will-change",
            b"user-select",
            b"scroll-behavior",
            b"scroll-snap-align",
            b"scroll-snap-stop",
            b"scroll-snap-type",
            b"scrollbar-gutter",
            b"scrollbar-width",
            b"overscroll-behavior-x",
            b"overscroll-behavior-y",
            b"view-transition-class",
            b"touch-action",
        ];
        crate::css::computed_values::verify_svg_interaction_publication(
            svg.map(|name| input("main", name)),
            interaction.map(|name| input("main", name)),
            interaction.map(|name| input("other", name)),
            input("layout-a", b"touch-action").1,
        );
        println!(
            "r9 actual retained SVG reset and interaction groups: original lowering and ownership ok"
        );
    }

    // Original inherited SVG and text materialization. Font size is an
    // explicit fixture input; no font selection or layout is being simulated.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = r##"#main {fill:url("#paint") currentColor; stroke:#123456; marker-start:url("#start"); marker-mid:none; marker-end:url("#end"); fill-rule:evenodd; clip-rule:nonzero; fill-opacity:.25; stroke-opacity:.75; stroke-linecap:round; stroke-linejoin:bevel; stroke-dasharray:2 3px 25%; stroke-dashoffset:4; stroke-miterlimit:5; stroke-width:15%; color-interpolation:linearRGB; color-interpolation-filters:sRGB; paint-order:markers stroke; text-anchor:middle; dominant-baseline:middle; shape-rendering:crispEdges; -webkit-font-smoothing:antialiased; color:#abcdef; -webkit-text-fill-color:currentColor; -webkit-text-stroke-color:#123456; -webkit-text-stroke-width:2px; text-shadow:1px 2px 3px currentColor,-2px 4px #345678; text-justify:inter-word; -webkit-text-security:disc; text-transform:uppercase; text-wrap-style:balance; text-autospace:ideograph-alpha punctuation; text-decoration-skip-ink:none; text-underline-position:under left; text-emphasis-style:filled dot; text-emphasis-position:under right; text-emphasis-color:#456789; text-box-edge:cap alphabetic; text-underline-offset:10%; text-indent:12% hanging each-line; tab-size:4; line-break:strict; overflow-wrap:anywhere; block-ellipsis:auto; word-spacing:10%; letter-spacing:.2em; orphans:3; widows:4}
                     #other {paint-order:stroke; fill:none; stroke-dasharray:none; dominant-baseline:auto; tab-size:6px; text-underline-offset:auto; text-shadow:none; letter-spacing:normal; word-spacing:normal; text-box-edge:auto; text-autospace:no-autospace} #layout-a {letter-spacing:2ch}"##;
        let input = |id: &str, name: &[u8]| {
            let property = property_id_from_name(name).unwrap();
            let value = winner(id, &[(css, Author, 0)], property)
                .or_else(|| winner("main", &[(css, Author, 0)], property))
                .unwrap_or_else(|| {
                    panic!("missing parsed property {}", String::from_utf8_lossy(name))
                });
            (property, RetainedStyleValueData::from_arc(value))
        };
        let svg: [&[u8]; 21] = [
            b"fill",
            b"stroke",
            b"marker-start",
            b"marker-mid",
            b"marker-end",
            b"fill-rule",
            b"clip-rule",
            b"fill-opacity",
            b"stroke-opacity",
            b"stroke-linecap",
            b"stroke-linejoin",
            b"stroke-dasharray",
            b"stroke-dashoffset",
            b"stroke-miterlimit",
            b"stroke-width",
            b"color-interpolation",
            b"color-interpolation-filters",
            b"paint-order",
            b"text-anchor",
            b"dominant-baseline",
            b"shape-rendering",
        ];
        let text: [&[u8]; 27] = [
            b"-webkit-font-smoothing",
            b"color",
            b"-webkit-text-fill-color",
            b"-webkit-text-stroke-color",
            b"-webkit-text-stroke-width",
            b"text-shadow",
            b"text-justify",
            b"-webkit-text-security",
            b"text-transform",
            b"text-wrap-style",
            b"text-autospace",
            b"text-decoration-skip-ink",
            b"text-underline-position",
            b"text-emphasis-style",
            b"text-emphasis-position",
            b"text-emphasis-color",
            b"text-box-edge",
            b"text-underline-offset",
            b"text-indent",
            b"tab-size",
            b"line-break",
            b"overflow-wrap",
            b"block-ellipsis",
            b"word-spacing",
            b"letter-spacing",
            b"orphans",
            b"widows",
        ];
        crate::css::computed_values::verify_inherited_svg_text_publication(
            svg.map(|name| input("main", name)),
            svg.map(|name| input("other", name)),
            text.map(|name| input("main", name)),
            text.map(|name| input("other", name)),
            input("layout-a", b"letter-spacing").1,
        );
        println!(
            "r9 actual retained inherited SVG and text groups: original lowering and ownership ok"
        );
    }

    // Actual pinned effects and animation longhand payloads.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = r##"#main {opacity:.4; filter:blur(3px) drop-shadow(1px -2px 4px currentColor) hue-rotate(90deg) brightness(125%) url("#fx"); backdrop-filter:grayscale(.5); mix-blend-mode:multiply; isolation:isolate; box-shadow:inset 2px 3px 4px 5px #123456, -1px 2px currentColor; clip:rect(1px, auto, 5px, 0px);
                          animation-name:slide, fade; animation-composition:add, replace; animation-delay:1s, -200ms; animation-direction:alternate, reverse; animation-duration:2s, 3s; animation-fill-mode:both, forwards; animation-iteration-count:2, infinite; animation-play-state:paused, running; animation-timeline:--scroll, auto; animation-range-start:entry 20%; animation-range-end:exit 90%; animation-timing-function:ease-in, linear; scroll-timeline-name:--scroll; scroll-timeline-axis:inline; timeline-scope:--scroll; view-timeline-name:--view; view-timeline-axis:block; view-timeline-inset:10% auto; transition-property:opacity, transform; transition-duration:2s, 3s; transition-timing-function:ease-out, linear; transition-delay:0s, 1s; transition-behavior:allow-discrete, normal}
                       #other {opacity:.8; filter:none; backdrop-filter:none; mix-blend-mode:normal; isolation:auto; box-shadow:none; clip:auto; transition-duration:0s; transition-delay:0s}
                       #layout-a {transition-duration:0s, 0s; transition-delay:0s; filter:blur(2em)}"##;
        let input = |id: &str, name: &[u8]| {
            let property = property_id_from_name(name).unwrap();
            let value = winner(id, &[(css, Author, 0)], property)
                .or_else(|| winner("main", &[(css, Author, 0)], property))
                .unwrap_or_else(|| {
                    panic!("missing parsed property {}", String::from_utf8_lossy(name))
                });
            (property, RetainedStyleValueData::from_arc(value))
        };
        let effects: [&[u8]; 7] = [
            b"opacity",
            b"filter",
            b"backdrop-filter",
            b"mix-blend-mode",
            b"isolation",
            b"box-shadow",
            b"clip",
        ];
        let animation: [&[u8]; 23] = [
            b"animation-name",
            b"animation-composition",
            b"animation-delay",
            b"animation-direction",
            b"animation-duration",
            b"animation-fill-mode",
            b"animation-iteration-count",
            b"animation-play-state",
            b"animation-timeline",
            b"animation-range-start",
            b"animation-range-end",
            b"animation-timing-function",
            b"scroll-timeline-name",
            b"scroll-timeline-axis",
            b"timeline-scope",
            b"view-timeline-name",
            b"view-timeline-axis",
            b"view-timeline-inset",
            b"transition-property",
            b"transition-duration",
            b"transition-timing-function",
            b"transition-delay",
            b"transition-behavior",
        ];
        crate::css::computed_values::verify_effects_animation_publication(
            effects.map(|name| input("main", name)),
            effects.map(|name| input("other", name)),
            input("layout-a", b"filter").1,
            animation.map(|name| input("main", name)),
            animation.map(|name| input("other", name)),
            animation.map(|name| input("layout-a", name)),
        );
        println!(
            "r9 actual retained effects and animation groups: original lowering and ownership ok"
        );
    }

    // Actual original CSS transform materialization; percentage axes remain
    // retained until a real reference box exists.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = r##"#main {transform:translateX(20%) translate3d(4px,5px,6px) matrix(1,2,3,4,5,6) rotate(90deg) skewX(45deg) perspective(.5px) scale(2); transform-box:content-box; transform-origin:25% 75% 4px; transform-style:preserve-3d; backface-visibility:hidden; translate:10% 5px 2px; rotate:90deg; scale:2 3; perspective:200px; perspective-origin:20% 80%; offset-path:path("M0 0 L10 20"); offset-distance:35%; offset-position:25% 75%; offset-anchor:auto; offset-rotate:auto 30deg}
                     #other {transform:none; transform-box:view-box; transform-origin:50% 50% 0px; transform-style:flat; backface-visibility:visible; translate:none; rotate:none; scale:none; perspective:none; perspective-origin:50% 50%; offset-path:none; offset-distance:0px; offset-position:normal; offset-anchor:auto; offset-rotate:auto}
                     #layout-a {transform:translateX(2em)}"##;
        let input = |id: &str, name: &[u8]| {
            let property = property_id_from_name(name).unwrap();
            let value = winner(id, &[(css, Author, 0)], property).unwrap_or_else(|| {
                panic!("missing parsed property {}", String::from_utf8_lossy(name))
            });
            (property, RetainedStyleValueData::from_arc(value))
        };
        let names: [&[u8]; 15] = [
            b"transform",
            b"transform-box",
            b"transform-origin",
            b"transform-style",
            b"backface-visibility",
            b"translate",
            b"rotate",
            b"scale",
            b"perspective",
            b"perspective-origin",
            b"offset-path",
            b"offset-distance",
            b"offset-position",
            b"offset-anchor",
            b"offset-rotate",
        ];
        crate::css::computed_values::verify_transform_publication(
            names.map(|name| input("main", name)),
            names.map(|name| input("other", name)),
            input("layout-a", b"transform").1,
        );
        println!(
            "r9 actual retained transform group: original matrices, percentage axes and ownership ok"
        );
    }

    // Actual original grid track, name, area and placement arena.
    {
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let css = r##"#main {grid-template-columns:[a] 10px [b] minmax(20px,1fr) repeat(2,[r] 2fr) [a]; grid-template-rows:repeat(auto-fill,30px) 50%; grid-auto-columns:minmax(8px,2fr); grid-auto-rows:12px; grid-template-areas:"header header" "side main"; grid-column-start:a 2; grid-column-end:span 2 b; grid-row-start:header; grid-row-end:-1; fit-tolerance:5%}
                     #other {grid-template-columns:subgrid [a] repeat(2,[b]) [c]; grid-column-start:side; grid-row-start:2}
                     #layout-a {fit-tolerance:infinite}"##;
        let input = |id: &str, name: &[u8]| {
            let property = property_id_from_name(name).unwrap();
            let value = winner(id, &[(css, Author, 0)], property)
                .or_else(|| winner("main", &[(css, Author, 0)], property))
                .unwrap_or_else(|| {
                    panic!("missing parsed property {}", String::from_utf8_lossy(name))
                });
            (property, RetainedStyleValueData::from_arc(value))
        };
        let names: [&[u8]; 10] = [
            b"grid-template-columns",
            b"grid-template-rows",
            b"grid-auto-columns",
            b"grid-auto-rows",
            b"grid-template-areas",
            b"grid-column-start",
            b"grid-column-end",
            b"grid-row-start",
            b"grid-row-end",
            b"fit-tolerance",
        ];
        crate::css::computed_values::verify_grid_publication(
            names.map(|name| input("main", name)),
            names.map(|name| input("other", name)),
            input("layout-a", b"fit-tolerance").1,
        );
        println!(
            "r9 actual retained grid group: indexed tracks, areas, placements and ownership ok"
        );
    }

    // Original Ladybird layout sizing and writing-mode geometry. Natural
    // dimensions and containing block belong to the trusted fixture, not
    // image loading or a formatting-context/retained layout-tree claim.
    use crate::layout::geometry::{
        AvailableSize, ContainingBlockConstraints, Frame, start_is_low_side_in_frame,
    };
    use crate::layout::replaced_sizing::{SizeWithAspectRatio, run_default_sizing_algorithm};
    use crate::painting::host::FfiNaturalSize;
    use libweb_css_parser::css::{
        css_enums::{keyword, keyword_to_direction, keyword_to_writing_mode},
        css_pixels::{CssPixelRect, CssPixelSize, CssPixels, FfiCssPixelSize, max_dimension_value},
    };
    let px = CssPixels::from_integer;
    let natural = SizeWithAspectRatio::from_ffi(&FfiNaturalSize {
        width: Some(px(120)).into(),
        height: Some(px(60)).into(),
        has_aspect_ratio: true,
        aspect_ratio_numerator: px(2),
        aspect_ratio_denominator: px(1),
    });
    let default = CssPixelSize::new(px(300), px(150));
    assert_eq!(
        run_default_sizing_algorithm(Some(px(40)), Some(px(30)), &natural, default),
        CssPixelSize::new(px(40), px(30))
    );
    assert_eq!(
        run_default_sizing_algorithm(None, Some(px(20)), &natural, default),
        CssPixelSize::new(px(40), px(20))
    );
    assert_eq!(
        run_default_sizing_algorithm(None, None, &natural, default),
        CssPixelSize::new(px(120), px(60))
    );
    let ratio_only = SizeWithAspectRatio { width: None, height: None, ..natural };
    assert_eq!(
        run_default_sizing_algorithm(None, None, &ratio_only, CssPixelSize::new(px(90), px(90))),
        CssPixelSize::new(px(90), px(45))
    );
    let dimensions_only = SizeWithAspectRatio { aspect_ratio: None, ..natural };
    assert_eq!(
        run_default_sizing_algorithm(Some(px(30)), None, &dimensions_only, default),
        CssPixelSize::new(px(30), px(60))
    );
    assert_eq!(
        run_default_sizing_algorithm(None, None, &SizeWithAspectRatio::default(), default),
        default
    );
    assert_eq!(
        AvailableSize::definite(CssPixels::from_raw(i32::MAX)),
        AvailableSize::Definite(max_dimension_value())
    );
    assert!(AvailableSize::MinContent.is_intrinsic_sizing_constraint());
    assert!(!AvailableSize::Indefinite.is_intrinsic_sizing_constraint());
    let containing = FfiCssPixelSize { width: px(127), height: px(61) };
    let css = "img {width:80px; height:auto; writing-mode:horizontal-tb; direction:ltr; color:#25804b} img[id] {width:calc(2em - 10px)} #layout-b {writing-mode:vertical-rl; direction:rtl; color:#fcba03} #layout-c {writing-mode:sideways-lr; color:#123456} #layout-d {writing-mode:vertical-lr} #layout-e {writing-mode:sideways-rl}";
    let declarations = [(css, Author, 0)];
    let property = |id: &str, name: &[u8]| {
        winner(id, &declarations, property_id_from_name(name).unwrap()).unwrap()
    };
    let typed_keyword = |id: &str, name: &[u8]| {
        let value = property(id, name);
        let StyleValueData::Keyword { keyword } = &*value else {
            panic!("fixture expected a keyword");
        };
        *keyword
    };
    let cases = [
        ("layout-a", 3, 4, (3, 4)),
        ("layout-b", 8, 20, (77, 38)),
        ("layout-c", 8, 20, (20, 38)),
        ("layout-d", 8, 20, (20, 8)),
        ("layout-e", 8, 20, (77, 8)),
    ];
    let mut actual = Vec::new();
    for (id, from_inline_start, from_block_start, (expected_x, expected_y)) in cases {
        assert_eq!(typed_keyword(id, b"height"), keyword::AUTO);
        let value = property(id, b"width");
        let AbsolutizedCalculation::Value(value) =
            absolutize_calculation_value(&value, &resolution, None, &[]).unwrap()
        else {
            panic!("fixture expects computed length");
        };
        use libweb_css_parser::css::style_value::RetainedStyleValueData;
        let computed_width = RetainedStyleValueData::from_owned(value);
        let computed_height = RetainedStyleValueData::from_arc(property(id, b"height"));
        let width = crate::css::computed_values::group_layout_width(
            computed_width,
            computed_height,
            containing.width,
        );
        let size = run_default_sizing_algorithm(Some(width), None, &natural, default);
        assert_eq!(size, CssPixelSize::new(px(30), px(15)));
        let mode = keyword_to_writing_mode(typed_keyword(id, b"writing-mode"))
            .expect("supported canonical mode");
        let direction =
            keyword_to_direction(typed_keyword(id, b"direction")).expect("supported direction");
        let frame = Frame::of(mode);
        let frame_size = frame.size_from_physical(size.into());
        let available = frame.size_from_physical(containing);
        let constraints = ContainingBlockConstraints {
            percentage_basis_inline_size: Some(available.width),
            percentage_basis_block_size: Some(available.height),
            quirks_mode_percentage_basis_block_size: None,
        };
        let inline_extent = constraints.inline_basis();
        assert_eq!(constraints.block_basis(), available.height);
        let offset = if start_is_low_side_in_frame(frame, mode, direction, true) {
            px(from_inline_start)
        } else {
            inline_extent - px(from_inline_start) - frame_size.width
        };
        let logical =
            CssPixelRect::new(offset, px(from_block_start), frame_size.width, frame_size.height);
        let physical = frame.rect_to_physical(logical, containing);
        assert_eq!(frame.rect_from_physical(physical, containing), logical);
        assert_eq!(physical, CssPixelRect::new(px(expected_x), px(expected_y), px(30), px(15)));
        let Rgba { r, g, b, a } = resolve_color(id, css, color, &EMPTY_INPUT).unwrap();
        actual.push((
            libgfx_rust::IntRect::new(
                physical.x.to_double() as i32,
                physical.y.to_double() as i32,
                physical.width.to_double() as i32,
                physical.height.to_double() as i32,
            ),
            [r, g, b, a],
        ));
    }
    crate::replay_probe::paint_layout_fixture(&actual[..3]);
    {
        // Retain the original layout-side sizing payload after the source
        // stylesheets/declarations and computed values have gone out of scope.
        // No external context is synthesized; unsupported styles refuse admission.
        use crate::css::computed_value_types::{ComputedSize, ComputedSizeKind, SizingValues};
        use crate::css::computed_value_views::InlineLengthPercentage;
        use libweb_css_parser::css::{
            calc::{AbsolutizedCalculation, absolutize_calculation_value},
            css_pixels::CssPixels,
            style_value::RetainedStyleValueData,
        };
        let px = CssPixels::from_integer;
        let css = "p {width:99px} #main {width:31px; min-width:25%; max-width:calc(50% - 2em); height:auto; min-height:fit-content(30px); max-height:none}";
        let sources = [(css, Author, 0)];
        let source = |name: &[u8]| {
            RetainedStyleValueData::from_arc(
                winner("main", &sources, property_id_from_name(name).unwrap()).unwrap(),
            )
        };
        let retained_size = |value: &RetainedStyleValueData| {
            assert!(crate::css::sizing_profile::admitted(value.data()));
            ComputedSize::from_data(value)
        };
        let (sizes, wanted_pointer) = {
            let width = source(b"width");
            let min_width = source(b"min-width");
            let max_width = source(b"max-width");
            let AbsolutizedCalculation::Value(max_width) =
                absolutize_calculation_value(max_width.data(), &resolution, None, &[]).unwrap()
            else {
                panic!("mixed calculation lost its deferred percentage")
            };
            let max_width = RetainedStyleValueData::from_owned(max_width);
            let height = source(b"height");
            let min_height = source(b"min-height");
            let max_height = source(b"max-height");
            crate::css::computed_values::verify_group_publication([
                &width,
                &min_width,
                &max_width,
                &height,
                &min_height,
                &max_height,
            ]);
            let wanted_pointer = width.pointer();
            (
                SizingValues {
                    width: retained_size(&width),
                    min_width: retained_size(&min_width),
                    max_width: retained_size(&max_width),
                    height: retained_size(&height),
                    min_height: retained_size(&min_height),
                    max_height: retained_size(&max_height),
                },
                wanted_pointer,
            )
        };
        assert_eq!(sizes.width.value.pointer.cast(), wanted_pointer);
        assert_eq!(
            sizes.width.inline_length_percentage(),
            Some(InlineLengthPercentage::Length(px(31)))
        );
        assert_eq!(
            sizes.min_width.inline_length_percentage(),
            Some(InlineLengthPercentage::Percentage(25.0))
        );
        assert!(sizes.max_width.inline_length_percentage().is_none());
        let later = sizes.clone();
        assert!(sizes == later);
        assert_eq!(later.width.value.pointer, sizes.width.value.pointer);
        assert_eq!(later.max_width.value.pointer, sizes.max_width.value.pointer);
        drop(sizes);
        assert_eq!(later.width.to_px(px(600)), px(31));
        assert_eq!(later.min_width.to_px(px(200)), px(50));
        assert_eq!(later.min_width.to_px(px(400)), px(100));
        assert_eq!(later.max_width.to_px(px(200)), px(60));
        assert_eq!(later.max_width.to_px(px(400)), px(160));
        assert!(later.max_width.contains_percentage());
        assert!(!later.width.contains_percentage());
        assert!(later.height.is_auto());
        assert!(later.height.value.pointer.is_null());
        assert!(later.min_height.is_fit_content());
        assert_eq!(later.min_height.to_px(px(200)), px(30));
        assert!(later.max_height.is_none());
        assert!(later.max_height.value.pointer.is_null());
        let different = retained_size(&RetainedStyleValueData::from_arc(
            winner("main", &[("p {width:32px}", Author, 0)], width).unwrap(),
        ));
        assert_ne!(different, later.width);
        let equivalent = retained_size(&RetainedStyleValueData::from_arc(
            winner("main", &[("p {width:31px}", Author, 0)], width).unwrap(),
        ));
        assert_eq!(equivalent, later.width);
        let percentage = retained_size(&RetainedStyleValueData::from_arc(
            winner("main", &[("p {width:33.333333%}", Author, 0)], width).unwrap(),
        ));
        assert_eq!(percentage.kind, ComputedSizeKind::Percentage);
        assert!(percentage.inline_length_percentage().is_none());
        assert_eq!(percentage.to_px(px(300)), CssPixels::truncated_value_for(99.999999));
        assert_eq!(later.width.serialize(), "31px");
        assert_eq!(later.height.serialize(), "auto");
        for rule in [
            "p {width:10cqw}",
            "p {width:2em}",
            "p {width:calc(25% + 2em)}",
            "p {width:fit-content(10cqw)}",
            "p {width:anchor-size(width)}",
        ] {
            if let Some(value) = winner("main", &[(rule, Author, 0)], width) {
                assert!(!crate::css::sizing_profile::admitted(&value), "{rule}");
            } else {
                assert_eq!(rule, "p {width:anchor-size(width)}");
            }
        }
        drop(later);
    }
    {
        // Real parsed DOM identities and retained computed CSS values form
        // fixture rows, while allocation/publication is the original CowColumn.
        use crate::cow_column::CowColumn;
        use crate::css::computed_value_types::ComputedSize;
        use libcompositing_rust::node_slot_id::NodeSlotId;
        use libweb_css_parser::css::{css_pixels::CssPixels, style_value::RetainedStyleValueData};

        #[derive(Clone, PartialEq)]
        struct Row {
            slot: NodeSlotId,
            dom_node: usize,
            width: ComputedSize,
        }

        let retained = |id: &str, index: u32, generation: u8| {
            let source = RetainedStyleValueData::from_arc(winner(id, &basic, width).unwrap());
            Row {
                slot: NodeSlotId::new(index, generation),
                dom_node: node_for(id),
                width: ComputedSize::from_data(&source),
            }
        };
        let px = CssPixels::from_integer;
        let first = retained("main", 3, 1);
        let far = retained("other", 257, 1);
        assert_ne!(first.dom_node, far.dom_node);
        assert_eq!(first.slot.slot_index(), 3);
        assert_eq!(far.slot.slot_index(), 257);
        assert_eq!(first.slot.generation(), 1);
        assert!(NodeSlotId::default().is_invalid());

        // Cross a 64-chunk group boundary with just two stored chunks.
        let mut column = CowColumn::<Option<Row>, 4>::default();
        column.grow_to(258);
        assert_eq!(column.len(), 260);
        assert_eq!(column.stored_chunk_count(), 0);
        assert!(column.get(256).unwrap().is_none());
        assert!(column.get(260).is_none());
        assert_eq!(column.set(3, Some(first.clone())), Some(()));
        assert_eq!(column.set(257, Some(far.clone())), Some(()));
        assert_eq!(column.stored_chunk_count(), 2);
        let published = column.publish();
        let clone = published.clone();
        assert_eq!(published.slot_capacity(), 260);
        assert!(published.is_same_generation_as(&clone));
        assert_eq!(published.get(3).unwrap().as_ref().unwrap().width.to_px(px(200)), px(31));
        assert_eq!(published.get(257).unwrap().as_ref().unwrap().width.to_px(px(200)), px(20));

        // An equal write and a read-only guard must not copy a shared chunk.
        let version = column.version();
        assert_eq!(column.set(3, Some(first.clone())), Some(()));
        assert!(column.row_mut(3).unwrap().as_ref().unwrap() == &first);
        assert_eq!(column.version(), version);
        assert!(column.publish().is_same_generation_as(&published));

        // A fork and a publication stay independent after updates to each.
        let mut fork = column.clone();
        let reused = retained("other", 3, 2);
        *column.row_mut(3).unwrap() = Some(reused.clone());
        assert!(column.version() > version);
        let next = column.publish();
        assert!(!next.is_same_generation_as(&published));
        let valid =
            |row: &Option<Row>, slot: NodeSlotId| row.as_ref().is_some_and(|row| row.slot == slot);
        assert!(valid(published.get(3).unwrap(), first.slot));
        assert!(!valid(next.get(3).unwrap(), first.slot));
        assert!(valid(next.get(3).unwrap(), reused.slot));
        assert_eq!(next.get(3).unwrap().as_ref().unwrap().dom_node, far.dom_node);
        assert_eq!(next.get(3).unwrap().as_ref().unwrap().width.to_px(px(200)), px(20));
        assert!(valid(fork.get(3).unwrap(), first.slot));

        // Reset and release the old far chunk in just the fork. A writer
        // crossing a group grows independently, including default rows.
        assert_eq!(fork.set(257, None), Some(()));
        fork.release_chunk_if_default(64);
        assert_eq!(fork.stored_chunk_count(), 1);
        {
            let mut writer = fork.writer();
            writer.set(516, Some(retained("other", 516, 1)));
            assert!(writer.get(515).unwrap().is_none());
        }
        let forked = fork.publish();
        assert_eq!(forked.slot_capacity(), 520);
        assert!(forked.get(257).unwrap().is_none());
        assert!(valid(forked.get(516).unwrap(), NodeSlotId::new(516, 1)));
        assert!(next.get(516).is_none());
        assert!(valid(next.get(257).unwrap(), far.slot));

        // Upstream HeapSizer counts identical shared storage only once.
        let mut sizer = crate::heap_size::HeapSizer::default();
        assert!(published.heap_size(&mut sizer, |_, _| 0) > 0);
        assert_eq!(clone.heap_size(&mut sizer, |_, _| 0), 0);
        assert!(next.heap_size(&mut sizer, |_, _| 0) > 0);
        drop(column);
        drop(fork);
        drop(first);
        drop(far);
        drop(reused);
        assert_eq!(published.get(3).unwrap().as_ref().unwrap().width.to_px(px(200)), px(31));
        assert_eq!(next.get(3).unwrap().as_ref().unwrap().width.to_px(px(200)), px(20));
        println!(
            "r9 actual layout column: slot generations, retained sizing and snapshot isolation ok"
        );
    }
    {
        // Exercise genuine upstream fork logs and dirty-tree publication
        // bookkeeping. Node/slot assignment is fixture input, not an arena.
        use crate::css::computed_value_types::ComputedSize;
        use crate::fork_vec::ForkVec;
        use crate::shape_writes::{ShapeCell, ShapeWrites};
        use libcompositing_rust::node_slot_id::NodeSlotId;
        use libweb_css_parser::css::{css_pixels::CssPixels, style_value::RetainedStyleValueData};

        // Copy rows cross the 256-row segment boundary, with several live
        // log generations and holes in the fork's own writes.
        let mut live: ForkVec<u64> = (0..520).collect();
        live.reserve_for_len(700);
        let mut older = live.clone();
        assert!(live.shares_row(255));
        live.reserve_log(520);
        live[255] = 701;
        live[256] = 702;
        assert!(!live.shares_row(255));
        assert_eq!(older[255], 255);
        assert_eq!(older[256], 256);
        let later = live.clone();
        live[255] = 801;
        live[519] = 999;
        assert_eq!(live.pop(), Some(999));
        live.resize_with_default(256);
        live.resize_with_default(522);
        assert_eq!(live[255], 801);
        assert_eq!(live[256], 0);
        assert_eq!(later[255], 701);
        assert_eq!(later[256], 702);
        assert_eq!(later[519], 519);
        older[256] = 901;
        assert_eq!(older[256], 901);
        assert_eq!(later[256], 702);
        older.resize_with_default(257);
        older.resize_with_default(523);
        assert_eq!(older[257], 0);
        assert_eq!(older[522], 0);
        let fork_of_fork = older.clone();
        older[256] = 902;
        assert_eq!(fork_of_fork[256], 901);
        assert_eq!(live.take_rows().len(), 522);
        assert_eq!(live.len(), 0);
        assert_eq!(older[255], 255);
        assert_eq!(later[519], 519);
        drop(live);
        assert_eq!(fork_of_fork[256], 901);
        assert_eq!(later[255], 701);

        // Non-Copy retained CSS values save one row per log entry; the
        // source owners can go away while the real retained handles live.
        #[derive(Clone)]
        struct StyledRow {
            slot: NodeSlotId,
            dom_node: usize,
            width: ComputedSize,
        }
        let make_row = |id: &str, generation: u8| {
            let source = RetainedStyleValueData::from_arc(winner(id, &basic, width).unwrap());
            StyledRow {
                slot: NodeSlotId::new(4, generation),
                dom_node: node_for(id),
                width: ComputedSize::from_data(&source),
            }
        };
        let px = CssPixels::from_integer;
        let mut rows = ForkVec::<Option<StyledRow>>::default();
        rows.resize_with_default(5);
        rows[4] = Some(make_row("main", 1));
        let first = rows.clone();
        rows[4] = Some(make_row("other", 2));
        let second = rows.clone();
        assert_eq!(rows.pop().unwrap().unwrap().slot.generation(), 2);
        rows.resize_with_default(5);
        assert!(rows[4].is_none());
        drop(rows);
        let a = first[4].as_ref().unwrap();
        let b = second[4].as_ref().unwrap();
        assert_eq!(a.slot.slot_index(), 4);
        assert_eq!(b.slot.slot_index(), 4);
        assert_ne!(a.slot, b.slot);
        assert_ne!(a.dom_node, b.dom_node);
        assert_eq!(a.width.to_px(px(200)), px(31));
        assert_eq!(b.width.to_px(px(200)), px(20));

        // Actual ShapeCell and ShapeWrites tracking: separate identity and
        // style counters; drain affected chunks exactly once, in index order.
        // We call the original bookkeeping operations directly (no full
        // ShapeWriter or NodeData available in the restricted profile).
        let mut slot = ShapeCell::new(a.slot);
        let mut writes = ShapeWrites::default();
        writes.add_chunk(0);
        writes.add_chunk(63);
        writes.add_chunk(64);
        writes.add_chunk(129);
        let mut prior = writes.clone();
        assert_eq!(writes.take_written_chunks().collect::<Vec<_>>(), [0, 63, 64, 129]);
        assert_eq!(writes.all(), 0);
        assert_eq!(writes.identity(), 0);
        assert_eq!(writes.style(), 0);
        assert_eq!(prior.take_written_chunks().collect::<Vec<_>>(), [0, 63, 64, 129]);
        assert!(writes.take_written_chunks().next().is_none());
        assert!(prior.take_written_chunks().next().is_none());

        assert_eq!(slot.get(), a.slot);
        *slot.get_mut() = b.slot;
        writes.note_identity();
        writes.note_chunk_written(64);
        assert_eq!(slot.get(), b.slot);
        writes.note_style();
        writes.note_chunk_written(129);
        writes.note();
        writes.note_chunk_written(64);
        assert_eq!((writes.all(), writes.identity(), writes.style()), (3, 1, 1));
        let mut forked = writes.clone();
        writes.note_style();
        writes.note_chunk_written(63);
        assert_eq!((writes.all(), writes.identity(), writes.style()), (4, 1, 2));
        assert_eq!((forked.all(), forked.identity(), forked.style()), (3, 1, 1));
        assert_eq!(writes.take_written_chunks().collect::<Vec<_>>(), [63, 64, 129]);
        assert_eq!(forked.take_written_chunks().collect::<Vec<_>>(), [64, 129]);
        assert!(writes.take_written_chunks().next().is_none());
        assert!(forked.take_written_chunks().next().is_none());
        println!(
            "r9 actual layout shape writes: forked rows, retained values and dirty chunk generations ok"
        );
    }
    {
        // Actual DOM and cascaded display values enter the original
        // principal-box and tree-plan rules. Element kind/facts are
        // bounded fixture inputs, not the full element style mirror.
        use crate::css::style::bridge::{ElementBoxKind, element_construction_fact};
        use crate::layout::{
            node_data::{NodeFlag, NodeKind},
            node_facts::{construction_flags, kind_is_box, kind_is_replaced_box},
            tree_builder::{
                display_of, node_kind_for_display, node_kind_for_element_box_kind,
                used_display_of_box,
            },
            tree_plan::{anonymous_wrapper_facts, box_fact as fact, box_facts_of_display},
        };
        use libweb_css_parser::css::{
            css_enums::{appearance, keyword},
            display::FfiDisplay,
            style_value::RetainedStyleValueData,
        };
        let display_property = property_id_from_name(b"display").unwrap();
        let appearance_property = property_id_from_name(b"appearance").unwrap();
        let actual_display = |id: &str, value: &str| {
            let rule = format!("#{id} {{ display: {value}; }}");
            let retained = RetainedStyleValueData::from_arc(
                winner(id, &[(&rule, Author, 0)], display_property).unwrap(),
            );
            display_of(&retained)
        };
        let cases = [
            ("none", None, 0),
            ("contents", None, 0),
            ("block", Some(NodeKind::BlockContainer), fact::FLOW_INSIDE),
            (
                "inline",
                Some(NodeKind::InlineNode),
                fact::INLINE_OUTSIDE | fact::FLOW_INSIDE,
            ),
            (
                "inline-block",
                Some(NodeKind::BlockContainer),
                fact::INLINE_OUTSIDE,
            ),
            ("flow-root", Some(NodeKind::BlockContainer), 0),
            ("flex", Some(NodeKind::Box), fact::FLEX_OR_GRID_INSIDE),
            (
                "inline grid",
                Some(NodeKind::Box),
                fact::INLINE_OUTSIDE | fact::FLEX_OR_GRID_INSIDE,
            ),
            ("list-item", Some(NodeKind::ListItemBox), fact::FLOW_INSIDE),
            (
                "table",
                Some(NodeKind::Box),
                fact::TABLE_INSIDE | fact::TABULAR_CONTAINER,
            ),
            (
                "table-row",
                Some(NodeKind::Box),
                fact::TABULAR_CONTAINER | fact::TABLE_NON_ROOT,
            ),
            (
                "table-cell",
                Some(NodeKind::BlockContainer),
                fact::TABLE_NON_ROOT,
            ),
            (
                "table-caption",
                Some(NodeKind::BlockContainer),
                fact::TABLE_NON_ROOT,
            ),
        ];
        for (value, expected_kind, expected_facts) in cases {
            let display = actual_display("main", value);
            assert_eq!(FfiDisplay::from_raw(display.encoded()), display);
            assert_eq!(node_kind_for_display(display), expected_kind, "{value}");
            assert_eq!(box_facts_of_display(display), expected_facts, "{value}");
        }
        assert_eq!(
            anonymous_wrapper_facts(),
            fact::FLOW_INSIDE | fact::HAS_STYLE
        );
        let cascade = [(
            "p {display:inline} #main {display: grid} #other {display: none}",
            Author,
            0,
        )];
        for (id, expected) in [("main", Some(NodeKind::Box)), ("other", None)] {
            let retained =
                RetainedStyleValueData::from_arc(winner(id, &cascade, display_property).unwrap());
            assert_eq!(node_kind_for_display(display_of(&retained)), expected);
        }

        let tag_is = |id: &str, expected: &str| {
            let (tag, _) = html_parts(dom, node_for(id)).unwrap();
            assert!(tag.iter().copied().eq(expected.encode_utf16()));
        };
        tag_is("layout-a", "img");
        let display = actual_display("layout-a", "inline-table");
        let kind = node_kind_for_element_box_kind(ElementBoxKind::Image, display, appearance::AUTO)
            .unwrap();
        assert_eq!(kind, NodeKind::ImageBox);
        let flags = construction_flags(
            kind,
            false,
            element_construction_fact::IS_HTML_IMAGE_ELEMENT,
        );
        assert!(kind_is_replaced_box(kind));
        assert!(kind_is_box(kind));
        assert_eq!(
            flags,
            NodeFlag::HasStyle as u32 | NodeFlag::IsReplacedElement as u32
        );
        assert_eq!(
            used_display_of_box(kind, flags, display),
            FfiDisplay::inline()
        );
        let table_cell = actual_display("layout-a", "table-cell");
        assert_eq!(
            used_display_of_box(kind, flags, table_cell),
            FfiDisplay::inline()
        );

        tag_is("field", "fieldset");
        let field_display = actual_display("field", "inline");
        let field_kind = node_kind_for_element_box_kind(
            ElementBoxKind::FieldSet,
            field_display,
            appearance::AUTO,
        )
        .unwrap();
        assert_eq!(field_kind, NodeKind::FieldSetBox);
        assert_eq!(
            used_display_of_box(field_kind, 0, field_display),
            FfiDisplay::inline_block()
        );
        let flex = actual_display("field", "flex");
        assert_eq!(used_display_of_box(field_kind, 0, flex), flex);
        tag_is("legend", "legend");
        let legend_display = actual_display("legend", "block");
        assert_eq!(
            node_kind_for_element_box_kind(
                ElementBoxKind::Legend,
                legend_display,
                appearance::AUTO
            ),
            Some(NodeKind::LegendBox)
        );

        tag_is("control", "input");
        let display = actual_display("control", "block");
        let appearance_rule = [("#control {appearance: none}", Author, 0)];
        let value = winner("control", &appearance_rule, appearance_property).unwrap();
        assert!(matches!(&*value, StyleValueData::Keyword { keyword: k } if *k == keyword::NONE));
        let native = node_kind_for_element_box_kind(
            ElementBoxKind::InputCheckBox,
            display,
            appearance::AUTO,
        );
        let suppressed = node_kind_for_element_box_kind(
            ElementBoxKind::InputCheckBox,
            display,
            appearance::NONE,
        );
        assert_eq!(native, Some(NodeKind::CheckBox));
        assert_eq!(suppressed, Some(NodeKind::BlockContainer));
        let flags = construction_flags(
            suppressed.unwrap(),
            false,
            element_construction_fact::IS_HTML_INPUT_ELEMENT,
        );
        assert!(flags & NodeFlag::IsReplacedElement as u32 != 0);
        assert!(flags & NodeFlag::IsHtmlInputElement as u32 != 0);
        tag_is("break", "wbr");
        let display = actual_display("break", "table");
        let kind = node_kind_for_element_box_kind(
            ElementBoxKind::WordBreakOpportunity,
            display,
            appearance::AUTO,
        )
        .unwrap();
        assert_eq!(kind, NodeKind::WordBreakOpportunityNode);
        assert!(!kind_is_box(kind));
        assert_eq!(used_display_of_box(kind, 0, display), FfiDisplay::inline());

        println!(
            "r9 actual layout box generation: cascaded display, principal kinds and insertion facts ok"
        );
    }
    assert!(parser.finish().0 > 4);
}

// Inherited computed values down the real parsed DOM (#366). Cascaded
// winners come from the genuine cascade above; the inherit/initial/unset
// decision, inherited-property range and initial values are the pinned
// upstream ones staged in layout::inherited_values. The restricted host
// only supplies each element's parent value and refuses unresolved or
// font/container-dependent inputs instead of fabricating computed values.
// No full StyleGroups/NodeData, logical-alias pairing, zoom, animation or
// rendered page is claimed.
pub(crate) fn run_inheritance_fixture() {
    use crate::css::cascaded_properties::CascadeOrigin::Author;
    use crate::layout::inherited_values::{ParentValue, resolve_computed_value};
    use libweb_css_parser::css::{
        color_resolution::{EMPTY_INPUT, to_color},
        css_enums::keyword,
        property_metadata::{property_id_from_name, property_initial_value, property_is_inherited},
        style_compute::{absolute_length_to_px, initial_value_handle, px_length_unit},
        style_value::{RetainedStyleValueData, StyleValueData},
    };

    fn computed(
        dom: &Dom,
        node: usize,
        css: &str,
        property: u16,
        depth: usize,
    ) -> Option<RetainedStyleValueData> {
        assert!(depth < 64, "parsed DOM ancestry is finite");
        let parent = dom
            .node(node)
            .parent
            .filter(|&parent| html_parts(dom, parent).is_some());
        let parent_computed = parent.map(|parent| computed(dom, parent, css, property, depth + 1));
        let parent_value = match (&parent, &parent_computed) {
            (None, _) => ParentValue::Root,
            (Some(_), Some(Some(value))) => ParentValue::Computed(value),
            (Some(_), _) => ParentValue::Refused,
        };
        let cascaded = cascaded_winner(dom, node, &[(css, Author, 0)], property)
            .map(RetainedStyleValueData::from_arc);
        resolve_computed_value(property, cascaded, parent_value)
    }

    let parser = parse(&[concat!(
        "<!doctype html><section id=\"outer\"><div id=\"mid\">",
        "<p id=\"leaf\">leaf</p><p id=\"override\">override</p></div>",
        "<div id=\"kw\"><span id=\"kw-inherit\"></span><span id=\"kw-initial\"></span>",
        "<span id=\"kw-unset\"></span><span id=\"kw-current\"></span></div>",
        "<div id=\"bad\"><span id=\"bad-leaf\"></span><span id=\"bad-own\"></span></div>",
        "<div id=\"pct\"><span id=\"pct-leaf\"></span></div>",
        "<div id=\"ctx-mix\"><span id=\"ctx-mix-leaf\"></span></div>",
        "<div id=\"ctx-lightdark\"><span id=\"ctx-lightdark-leaf\"></span></div>",
        "<div id=\"ctx-system\"><span id=\"ctx-system-leaf\"></span></div>",
        "<div id=\"ctx-mix-system\"><span id=\"ctx-mix-system-leaf\"></span></div>",
        "<div id=\"ctx-ok\"></div>",
        "<div id=\"abs\"><span id=\"abs-leaf\"></span></div></section>",
        "<p id=\"outside\">outside</p>"
    )]);
    let dom = &parser.dom;
    let node_for = |id: &str| {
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
            .unwrap()
    };
    let html = dom
        .nodes
        .iter()
        .enumerate()
        .find_map(|(node, _)| {
            let (name, _) = html_parts(dom, node)?;
            name.iter().copied().eq("html".encode_utf16()).then_some(node)
        })
        .expect("parsed html element");
    // The fixture really is nested: leaf's parent chain reaches outer.
    assert_eq!(dom.node(node_for("leaf")).parent, Some(node_for("mid")));
    assert_eq!(dom.node(node_for("mid")).parent, Some(node_for("outer")));

    let css = concat!(
        "html { direction: inherit }",
        "#outer { color:#123456; font-size:20px; visibility:hidden; direction:rtl;",
        " writing-mode:vertical-rl; width:80px; margin-left:7px }",
        "#override { color:#fcba03; font-size:12px; visibility:visible }",
        "#kw { color:#25804b; font-size:18px; visibility:hidden; width:44px; margin-left:9px }",
        "#kw-inherit { color:inherit; font-size:inherit; visibility:inherit;",
        " direction:inherit; writing-mode:inherit; width:inherit; margin-left:inherit }",
        "#kw-initial { color:initial; font-size:initial; visibility:initial;",
        " direction:initial; writing-mode:initial; width:initial; margin-left:initial }",
        "#kw-unset { color:unset; font-size:unset; visibility:unset;",
        " width:unset; margin-left:unset }",
        "#kw-current { color:currentColor }",
        "#bad { color:var(--brand); font-size:2em; width:10cqw;",
        " margin-left:calc(1em + 2px) }",
        "#bad-own { color:#0000ff; font-size:10px }",
        "#pct { font-size:150% }",
        // Contextual colors: nested currentColor, light-dark() and system
        // colors must not be admitted against fabricated EMPTY_INPUT
        // defaults (currentColor BLACK, scheme Light).
        "#ctx-mix { color:color-mix(in srgb, currentColor 50%, #0000ff) }",
        "#ctx-lightdark { color:light-dark(#123456, #abcdef) }",
        "#ctx-system { color:canvas }",
        "#ctx-mix-system { color:color-mix(in srgb, canvas 50%, #ff0000) }",
        // A genuinely context-independent color-mix stays admitted.
        "#ctx-ok { color:color-mix(in srgb, #ff0000 50%, #0000ff 50%) }",
        // Absolute lengths in non-px units normalize to computed px.
        "#abs { font-size:1in; width:2.54cm; margin-left:72pt }",
        "#abs-leaf { width:inherit; margin-left:inherit }"
    );
    let property = |name: &[u8]| property_id_from_name(name).unwrap();
    let value = |id: &str, name: &[u8]| computed(dom, node_for(id), css, property(name), 0);
    let data = |id: &str, name: &[u8]| {
        value(id, name)
            .unwrap_or_else(|| panic!("computed {} for {id}", String::from_utf8_lossy(name)))
    };
    let rgba = |id: &str| {
        let resolved = data(id, b"color");
        let color = to_color(resolved.data(), &EMPTY_INPUT).expect("resolved color");
        [color.r, color.g, color.b, color.a]
    };
    let px = |id: &str, name: &[u8]| match data(id, name).data() {
        StyleValueData::Length { value, unit } => {
            absolute_length_to_px(*value, *unit).expect("absolute length")
        }
        _ => panic!("expected length for {id}"),
    };
    let word = |id: &str, name: &[u8]| match data(id, name).data() {
        StyleValueData::Keyword { keyword } => *keyword,
        _ => panic!("expected keyword for {id}"),
    };

    // Genuine upstream inherited range and initial-value metadata.
    for name in [b"color".as_slice(), b"font-size", b"visibility", b"direction", b"writing-mode"] {
        assert!(property_is_inherited(property(name)), "inherited {}", String::from_utf8_lossy(name));
    }
    for name in [b"width".as_slice(), b"margin-left"] {
        assert!(!property_is_inherited(property(name)), "non-inherited {}", String::from_utf8_lossy(name));
    }
    for (name, initial) in [
        (b"color".as_slice(), "canvastext"),
        (b"font-size", "medium"),
        (b"visibility", "visible"),
        (b"direction", "ltr"),
        (b"writing-mode", "horizontal-tb"),
        (b"width", "auto"),
        (b"margin-left", "0"),
    ] {
        assert_eq!(property_initial_value(property(name)), initial);
        // Outside the styled subtree every admitted longhand is exactly the
        // upstream initial value, not an ancestor's declared value.
        assert!(data("outside", name).data() == initial_value_handle(property(name)).data());
    }

    // Ancestor-declared inherited values reach nested descendants with no
    // cascaded winner; non-inherited width/margin do not leak.
    for id in ["mid", "leaf"] {
        assert_eq!(rgba(id), [0x12, 0x34, 0x56, 255], "{id} color");
        assert_eq!(px(id, b"font-size"), 20.0, "{id} font-size");
        assert_eq!(word(id, b"visibility"), keyword::HIDDEN, "{id} visibility");
        assert_eq!(word(id, b"direction"), keyword::RTL, "{id} direction");
        assert_eq!(word(id, b"writing-mode"), keyword::VERTICAL_RL, "{id} writing-mode");
        assert_eq!(word(id, b"width"), keyword::AUTO, "{id} width stays initial");
        assert_eq!(px(id, b"margin-left"), 0.0, "{id} margin-left stays initial");
    }
    assert_eq!(px("outer", b"width"), 80.0);
    assert_eq!(px("outer", b"margin-left"), 7.0);

    // A descendant's own cascaded winner overrides the inherited value,
    // while its other inherited properties still come from the ancestor.
    assert_eq!(rgba("override"), [0xfc, 0xba, 0x03, 255]);
    assert_eq!(px("override", b"font-size"), 12.0);
    assert_eq!(word("override", b"visibility"), keyword::VISIBLE);
    assert_eq!(word("override", b"direction"), keyword::RTL);
    assert_eq!(word("override", b"writing-mode"), keyword::VERTICAL_RL);

    // CSS-wide keywords, decided by the genuine upstream decision:
    // inherit pulls the parent even for non-inherited width/margin;
    // initial resets inherited properties; unset inherits inherited
    // properties and resets non-inherited ones; color:currentColor
    // inherits the parent's color.
    assert_eq!(rgba("kw-inherit"), [0x25, 0x80, 0x4b, 255]);
    assert_eq!(px("kw-inherit", b"font-size"), 18.0);
    assert_eq!(word("kw-inherit", b"visibility"), keyword::HIDDEN);
    assert_eq!(word("kw-inherit", b"direction"), keyword::RTL);
    assert_eq!(word("kw-inherit", b"writing-mode"), keyword::VERTICAL_RL);
    assert_eq!(px("kw-inherit", b"width"), 44.0);
    assert_eq!(px("kw-inherit", b"margin-left"), 9.0);
    for name in [b"color".as_slice(), b"font-size", b"visibility", b"direction", b"writing-mode", b"width", b"margin-left"] {
        assert!(
            data("kw-initial", name).data() == initial_value_handle(property(name)).data(),
            "kw-initial {}",
            String::from_utf8_lossy(name)
        );
    }
    assert_eq!(rgba("kw-unset"), [0x25, 0x80, 0x4b, 255]);
    assert_eq!(px("kw-unset", b"font-size"), 18.0);
    assert_eq!(word("kw-unset", b"visibility"), keyword::HIDDEN);
    assert_eq!(word("kw-unset", b"width"), keyword::AUTO);
    assert_eq!(px("kw-unset", b"margin-left"), 0.0);
    assert_eq!(rgba("kw-current"), [0x25, 0x80, 0x4b, 255]);

    // `inherit` at the root has no parent to inherit from and falls back
    // to the initial value, per the upstream drive.
    let root_direction = computed(dom, html, css, property(b"direction"), 0).expect("root direction");
    assert!(root_direction.data() == initial_value_handle(property(b"direction")).data());

    // Unresolved/font/container-dependent inputs fail closed, and a
    // descendant that would inherit from them is refused rather than
    // silently reset to initial. Own winners still resolve, and
    // non-inherited properties of the descendant stay initial.
    assert!(value("bad", b"color").is_none(), "var() color refused");
    assert!(value("bad", b"font-size").is_none(), "em font-size refused");
    assert!(value("bad", b"width").is_none(), "container width refused");
    assert!(value("bad", b"margin-left").is_none(), "calc margin refused");
    assert!(value("bad-leaf", b"color").is_none(), "inheriting refused color refused");
    assert!(value("bad-leaf", b"font-size").is_none(), "inheriting refused font-size refused");
    assert_eq!(word("bad-leaf", b"width"), keyword::AUTO);
    assert_eq!(px("bad-leaf", b"margin-left"), 0.0);
    assert_eq!(rgba("bad-own"), [0, 0, 255, 255]);
    assert_eq!(px("bad-own", b"font-size"), 10.0);
    assert!(value("pct", b"font-size").is_none(), "percentage font-size refused");
    assert!(value("pct-leaf", b"font-size").is_none(), "inheriting percentage font-size refused");

    // Contextual explicit colors are refused, not resolved against
    // fabricated defaults, and the refusal propagates to descendants that
    // would inherit them (they do not fall back to #outer's color or to
    // initial). Bare color:currentColor above stays admitted via the
    // genuine decision, and a context-independent color-mix still resolves.
    for (id, leaf, what) in [
        ("ctx-mix", "ctx-mix-leaf", "nested currentColor in color-mix"),
        ("ctx-lightdark", "ctx-lightdark-leaf", "light-dark()"),
        ("ctx-system", "ctx-system-leaf", "system color"),
        ("ctx-mix-system", "ctx-mix-system-leaf", "system color nested in color-mix"),
    ] {
        assert!(value(id, b"color").is_none(), "{what} refused");
        assert!(value(leaf, b"color").is_none(), "inheriting refused {what} refused");
    }
    assert_eq!(rgba("ctx-ok"), [128, 0, 128, 255], "context-independent color-mix admitted");

    // Absolute lengths publish normalized to px (1in = 96px oracle, via the
    // original absolute_length_to_px), and inheritance carries the px form:
    // font-size inherits to the leaf, width/margin reach it via `inherit`.
    for (id, name) in [
        ("abs", b"font-size".as_slice()),
        ("abs", b"width"),
        ("abs", b"margin-left"),
        ("abs-leaf", b"font-size"),
        ("abs-leaf", b"width"),
        ("abs-leaf", b"margin-left"),
    ] {
        match data(id, name).data() {
            StyleValueData::Length { value, unit } => {
                assert_eq!(
                    *unit,
                    px_length_unit(),
                    "{id} {} normalized to px unit",
                    String::from_utf8_lossy(name)
                );
                assert!(
                    (*value - 96.0).abs() < 1e-9,
                    "{id} {} is 96px, got {value}",
                    String::from_utf8_lossy(name)
                );
            }
            _ => panic!("expected normalized length for {id}"),
        }
    }
    // Properties outside the admitted profile are refused, not resolved.
    assert!(value("leaf", b"display").is_none(), "unadmitted property refused");

    assert!(parser.finish().0 > 4);
    println!(
        "r9 actual inherited computed values: parsed DOM ancestors, CSS-wide keywords and unresolved refusal ok"
    );
}
