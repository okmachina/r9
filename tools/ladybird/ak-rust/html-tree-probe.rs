// Genuine pinned LibWeb HTML tree construction (parser.rs) driven in the
// native std guest against a native DOM host fixture (#317).
//
// The fixture is the host boundary, not production WebContent: it owns
// every node the tree builder creates in an arena with explicit lifetime,
// records exactly what the TreeHost contract asks it to do, and fails
// closed on a node it does not own. It does not run script, custom
// element reactions, form submission, style or layout; those hooks are
// recorded, never faked. Production DOM nodes are LibGC cells behind
// IDL bindings, which this slice does not provide.
//
// Tree-shape expectations for the foster-parenting, flat-sibling and
// text-merging cases are the upstream parser/tests.rs expectations at
// the pin, for the same inputs. The remaining shapes are the HTML
// standard's tree-construction results for their inputs (insertion
// modes, adoption agency, active formatting reconstruction, quirks,
// template contents, declarative shadow roots, foreign content).

use ak::Utf16View;
use libweb_html_tokenizer::parser::{
    APPEND_CHILD_OFFSET, AdjustedInsertionLocation, DeclarativeShadowRootInit, ElementForToken,
    HostParser, RunResult, RustFfiHtmlAttributeNamespace, RustFfiHtmlNamespace,
    RustFfiHtmlQuirksMode, RustFfiHtmlShadowRootMode, RustFfiHtmlSlotAssignmentMode,
    SanitizerAction, TreeConstruction, TreeHost, TreeNode, TreeText,
};
use libweb_html_tokenizer::token::HtmlName;
use libweb_html_tokenizer::tokenizer::HtmlTokenizer;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::NonNull;

// Bit flags of TreeHost::declarative_shadow_root_attributes, as documented
// in parser.rs at the pin.
const SHADOW_ROOT_MODE_OPEN: u32 = 1;
const SHADOW_ROOT_MODE_CLOSED: u32 = 1 << 1;
const SHADOW_ROOT_DELEGATES_FOCUS: u32 = 1 << 2;
const SHADOW_ROOT_SERIALIZABLE: u32 = 1 << 3;
const SHADOW_ROOT_SLOT_ASSIGNMENT_MANUAL: u32 = 1 << 4;
const SHADOW_ROOT_CLONABLE: u32 = 1 << 5;
const SHADOW_ROOT_CUSTOM_ELEMENT_REGISTRY: u32 = 1 << 6;

fn units(view: Utf16View<'_>) -> Vec<u16> {
    view.to_utf16()
}

fn text_of(units: &[u16]) -> String {
    String::from_utf16(units).expect("fixture text is well-formed UTF-16")
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Attribute {
    local_name: Vec<u16>,
    prefix: Option<Vec<u16>>,
    namespace_: RustFfiHtmlAttributeNamespace,
    value: Vec<u16>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Kind {
    Document,
    DocumentType {
        name: Vec<u16>,
        public_id: Vec<u16>,
        system_id: Vec<u16>,
    },
    DocumentFragment,
    ShadowRoot {
        mode: RustFfiHtmlShadowRootMode,
        slot_assignment: RustFfiHtmlSlotAssignmentMode,
        clonable: bool,
        serializable: bool,
        delegates_focus: bool,
        keep_custom_element_registry_null: bool,
    },
    Element {
        namespace_: RustFfiHtmlNamespace,
        namespace_uri: Option<Vec<u16>>,
        local_name: Vec<u16>,
        attributes: Vec<Attribute>,
    },
    Text(Vec<u16>),
    Comment(Vec<u16>),
}

struct Node {
    kind: Kind,
    parent: Option<usize>,
    children: Vec<usize>,
    // DocumentFragment/ShadowRoot: the element they belong to.
    fragment_host: Option<usize>,
    template_content: Option<usize>,
    shadow_root: Option<usize>,
    // Recorded parser associations, not behaviour: the form element an
    // element was created for, and script bookkeeping the host is told.
    form_element: Option<usize>,
    script_source_line: Option<usize>,
    script_already_started: bool,
    script_text_from_parser: bool,
}

impl Node {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            parent: None,
            children: Vec::new(),
            fragment_host: None,
            template_content: None,
            shadow_root: None,
            form_element: None,
            script_source_line: None,
            script_already_started: false,
            script_text_from_parser: false,
        }
    }

    fn element_name(&self) -> Option<String> {
        match &self.kind {
            Kind::Element { local_name, .. } => Some(text_of(local_name)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InsertionCall {
    InsertNode,
    InsertText,
    ReinsertLastNode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Insertion {
    call: InsertionCall,
    parent: usize,
    explicit_offset: Option<usize>,
}

/// The owning DOM fixture. Every node lives in `nodes` (boxed, so its
/// address is stable) until `teardown` frees the arena; a `TreeNode`
/// the tree builder holds is the address of one of those boxes and is
/// validated against `index` on every host call, so a stale or foreign
/// node fails closed instead of dangling.
struct Dom {
    // Boxed so each node's address is stable while the arena grows;
    // that address is the TreeNode the tree builder holds.
    #[allow(clippy::vec_box)]
    nodes: Vec<Box<Node>>,
    index: BTreeMap<usize, usize>,
    document: usize,
    quirks_mode: Option<RustFfiHtmlQuirksMode>,
    insertions: Vec<Insertion>,
    elements_popped: usize,
    custom_element_reactions_queued: usize,
    sanitizer_actions_asked: std::cell::Cell<usize>,
    created: usize,
}

impl Dom {
    fn new() -> Self {
        let mut dom = Self {
            nodes: Vec::new(),
            index: BTreeMap::new(),
            document: 0,
            quirks_mode: None,
            insertions: Vec::new(),
            elements_popped: 0,
            custom_element_reactions_queued: 0,
            sanitizer_actions_asked: std::cell::Cell::new(0),
            created: 0,
        };
        dom.document = dom.create(Kind::Document);
        dom
    }

    fn create(&mut self, kind: Kind) -> usize {
        let node = Box::new(Node::new(kind));
        let address = (&raw const *node).addr();
        self.nodes.push(node);
        let id = self.nodes.len() - 1;
        assert!(self.index.insert(address, id).is_none(), "arena address reused");
        self.created += 1;
        id
    }

    fn handle(&self, id: usize) -> TreeNode {
        let address = (&raw const *self.nodes[id]).addr();
        let pointer =
            NonNull::new(std::ptr::without_provenance_mut::<c_void>(address)).expect("arena node");
        // SAFETY: The address is a live arena box owned by this fixture;
        // it stays live until teardown, after the parser is dropped.
        unsafe { TreeNode::from_address(pointer) }
    }

    fn id(&self, node: TreeNode) -> usize {
        *self
            .index
            .get(&node.address().addr().get())
            .expect("tree builder gave the host a node it does not own")
    }

    fn node(&self, id: usize) -> &Node {
        &self.nodes[id]
    }

    fn node_mut(&mut self, id: usize) -> &mut Node {
        &mut self.nodes[id]
    }

    fn index_in_parent(&self, id: usize) -> usize {
        let parent = self.node(id).parent.expect("node has a parent");
        self.node(parent)
            .children
            .iter()
            .position(|&child| child == id)
            .expect("parent lists the node as a child")
    }

    fn has_element_child(&self, id: usize) -> bool {
        self.node(id)
            .children
            .iter()
            .any(|&child| matches!(self.node(child).kind, Kind::Element { .. }))
    }

    fn is_host_including_inclusive_ancestor(&self, ancestor: usize, node: usize) -> bool {
        let mut current = Some(node);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            let node = self.node(id);
            current = node.parent.or(node.fragment_host);
        }
        false
    }

    fn record_insertion(&mut self, call: InsertionCall, parent: usize, offset: usize) {
        let explicit_offset = (offset != APPEND_CHILD_OFFSET).then_some(offset);
        if let Some(offset) = explicit_offset {
            assert!(offset <= self.node(parent).children.len(), "insertion offset in range");
        }
        self.insertions.push(Insertion { call, parent, explicit_offset });
    }

    fn child_at_offset(&self, parent: usize, offset: usize) -> Option<usize> {
        if offset == APPEND_CHILD_OFFSET {
            return None;
        }
        self.node(parent).children.get(offset).copied()
    }

    fn child_before_offset(&self, parent: usize, offset: usize) -> Option<usize> {
        let children = &self.node(parent).children;
        match offset {
            APPEND_CHILD_OFFSET => children.last().copied(),
            0 => None,
            _ => Some(children[offset - 1]),
        }
    }

    fn remove(&mut self, id: usize) {
        let Some(parent) = self.node(id).parent else {
            return;
        };
        let index = self.index_in_parent(id);
        self.node_mut(parent).children.remove(index);
        self.node_mut(id).parent = None;
    }

    fn insert_before(&mut self, parent: usize, id: usize, reference_child: Option<usize>) {
        self.remove(id);
        let index = match reference_child {
            Some(reference_child) => {
                assert_eq!(self.node(reference_child).parent, Some(parent), "reference child");
                self.index_in_parent(reference_child)
            }
            None => self.node(parent).children.len(),
        };
        self.node_mut(parent).children.insert(index, id);
        self.node_mut(id).parent = Some(parent);
    }

    fn insert_text(&mut self, parent: usize, offset: usize, text: &[u16]) {
        self.record_insertion(InsertionCall::InsertText, parent, offset);
        // The DOM insert-text algorithm drops text inserted into a
        // Document node; the tree builder relies on the host for this.
        if self.node(parent).kind == Kind::Document {
            return;
        }
        if let Some(previous) = self.child_before_offset(parent, offset)
            && let Kind::Text(previous_text) = &mut self.node_mut(previous).kind
        {
            previous_text.extend_from_slice(text);
            return;
        }
        let reference_child = self.child_at_offset(parent, offset);
        let id = self.create(Kind::Text(text.to_vec()));
        self.insert_before(parent, id, reference_child);
    }

    /// Frees the arena and returns how many nodes it held. After this,
    /// every TreeNode the parser held is invalid and any host call with
    /// one would fail closed in `id`.
    fn teardown(mut self) -> usize {
        let freed = self.nodes.len();
        assert_eq!(freed, self.created, "every created node is arena-owned");
        self.index.clear();
        self.nodes.clear();
        freed
    }

    fn shape(&self, id: usize) -> String {
        let node = self.node(id);
        let children = |dom: &Self, id: usize| {
            dom.node(id)
                .children
                .iter()
                .map(|&child| dom.shape(child))
                .collect::<Vec<_>>()
                .join(",")
        };
        match &node.kind {
            Kind::Document => format!("#document({})", children(self, id)),
            Kind::DocumentType { name, public_id, system_id } => {
                format!(
                    "<!doctype {} {:?} {:?}>",
                    text_of(name),
                    text_of(public_id),
                    text_of(system_id)
                )
            }
            Kind::DocumentFragment => format!("#fragment({})", children(self, id)),
            Kind::ShadowRoot { mode, .. } => {
                let mode = match mode {
                    RustFfiHtmlShadowRootMode::Open => "open",
                    RustFfiHtmlShadowRootMode::Closed => "closed",
                };
                format!("#shadow({mode})({})", children(self, id))
            }
            Kind::Text(text) => format!("{:?}", text_of(text)),
            Kind::Comment(data) => format!("<!--{}-->", text_of(data)),
            Kind::Element { namespace_, local_name, attributes, .. } => {
                let prefix = match namespace_ {
                    RustFfiHtmlNamespace::Html => "",
                    RustFfiHtmlNamespace::MathMl => "math:",
                    RustFfiHtmlNamespace::Svg => "svg:",
                    RustFfiHtmlNamespace::Other => "other:",
                };
                let mut shape = format!("{prefix}{}", text_of(local_name));
                if !attributes.is_empty() {
                    let attributes = attributes
                        .iter()
                        .map(|attribute| {
                            let prefix = match attribute.namespace_ {
                                RustFfiHtmlAttributeNamespace::None => String::new(),
                                RustFfiHtmlAttributeNamespace::XLink => "xlink:".to_string(),
                                RustFfiHtmlAttributeNamespace::Xml => "xml:".to_string(),
                                RustFfiHtmlAttributeNamespace::Xmlns => "xmlns:".to_string(),
                                RustFfiHtmlAttributeNamespace::Other => "other:".to_string(),
                            };
                            let _ = &attribute.prefix;
                            format!(
                                "{prefix}{}={:?}",
                                text_of(&attribute.local_name),
                                text_of(&attribute.value)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    shape.push_str(&format!("[{attributes}]"));
                }
                if let Some(content) = node.template_content {
                    shape.push_str(&format!("=>{}", self.shape(content)));
                }
                if let Some(shadow) = node.shadow_root {
                    shape.push_str(&format!("+{}", self.shape(shadow)));
                }
                if !node.children.is_empty() {
                    shape.push_str(&format!("({})", children(self, id)));
                }
                shape
            }
        }
    }
}

// The HostParser context is the fixture itself. The fixture never calls
// back into the parser (no script runs), so no host call re-enters while
// a reference derived here is live. The returned reference is bound to
// the borrow of the HostParser it came from, so a safe caller cannot
// extend it past that borrow (no &'static, no overlapping aliases from
// two calls: dom_mut's &mut borrow excludes any other live reference).
fn dom_ref<'a>(host: &'a HostParser<'_>) -> &'a Dom {
    // SAFETY: The context is the live fixture the run's HostParser was
    // constructed against (see host_parser), and it outlives 'a because
    // the HostParser's own lifetime is the borrow of that fixture.
    unsafe { &*host.context().cast::<Dom>().as_ptr() }
}

fn dom_mut<'a>(host: &'a mut HostParser<'_>) -> &'a mut Dom {
    // SAFETY: As dom_ref; &mut HostParser is the tree builder's proof
    // that this call is the only user of the run.
    unsafe { &mut *host.context().cast::<Dom>().as_ptr() }
}

/// The run host for one tree-builder run, constructed against a borrow
/// of the arena: by lifetime elision the returned HostParser carries
/// that borrow's lifetime, so the context cannot outlive the fixture
/// and nothing else can use the fixture while the run holds it.
/// Callers pass a disjoint field borrow (`&mut self.dom`) so
/// construction/tokenizer stay usable.
fn host_parser(dom: &mut Dom) -> HostParser<'_> {
    let context = NonNull::new(&raw mut *dom).expect("fixture").cast::<c_void>();
    // SAFETY: The context is `dom`, mutably borrowed for the returned
    // HostParser's lifetime; the HostParser is consumed by the run it
    // is made for, inside that borrow, and the fixture is used by
    // nothing else during that run.
    unsafe { HostParser::new(context) }
}

static HOST: TreeHost = TreeHost {
    document_node: |host| {
        let dom = dom_ref(host);
        dom.handle(dom.document)
    },
    document_html_element: |host| {
        let dom = dom_ref(host);
        let document_element = dom
            .node(dom.document)
            .children
            .iter()
            .copied()
            .find(|&child| matches!(dom.node(child).kind, Kind::Element { .. }))?;
        matches!(
            dom.node(document_element).kind,
            Kind::Element { namespace_: RustFfiHtmlNamespace::Html, .. }
        )
        .then(|| dom.handle(document_element))
    },
    set_document_quirks_mode: |host, mode| {
        dom_mut(host).quirks_mode = Some(mode);
    },
    // This fixture is never an iframe srcdoc document.
    document_is_iframe_srcdoc_document: |_| false,
    log_parse_error: |_| {},
    parse_errors_enabled: || true,
    create_document_type: |host, name, public_id, system_id| {
        let dom = dom_mut(host);
        let id = dom.create(Kind::DocumentType {
            name: units(name),
            public_id: units(public_id),
            system_id: units(system_id),
        });
        dom.handle(id)
    },
    create_comment: |host, data| {
        let dom = dom_mut(host);
        let id = dom.create(Kind::Comment(units(data)));
        dom.handle(id)
    },
    insert_text: |host, location: AdjustedInsertionLocation, text: TreeText<'_>| {
        let dom = dom_mut(host);
        let parent = dom.id(location.parent);
        let text_units = units(text.text());
        assert!(!text.is_ascii() || text_units.iter().all(|&unit| unit <= 0x7f));
        dom.insert_text(parent, location.offset, &text_units);
    },
    add_missing_attribute: |host, element, local_name: &HtmlName, value| {
        let dom = dom_mut(host);
        let id = dom.id(element);
        let Kind::Element { attributes, .. } = &mut dom.node_mut(id).kind else {
            panic!("add_missing_attribute on a non-element");
        };
        let local_name = local_name.to_utf16();
        if !attributes.iter().any(|attribute| {
            attribute.namespace_ == RustFfiHtmlAttributeNamespace::None
                && attribute.local_name == local_name
        }) {
            attributes.push(Attribute {
                local_name,
                prefix: None,
                namespace_: RustFfiHtmlAttributeNamespace::None,
                value: units(value),
            });
        }
    },
    remove_node: |host, node| {
        let dom = dom_mut(host);
        let id = dom.id(node);
        dom.remove(id);
    },
    handle_element_popped: |host, element| {
        let dom = dom_mut(host);
        let _ = dom.id(element);
        dom.elements_popped += 1;
    },
    set_script_source_line: |host, element, source_line_number| {
        let dom = dom_mut(host);
        let id = dom.id(element);
        dom.node_mut(id).script_source_line = Some(source_line_number);
    },
    mark_script_already_started: |host, element| {
        let dom = dom_mut(host);
        let id = dom.id(element);
        dom.node_mut(id).script_already_started = true;
    },
    parent_node: |host, node| {
        let dom = dom_ref(host);
        dom.node(dom.id(node)).parent.map(|parent| dom.handle(parent))
    },
    element_cannot_be_inserted: |host, target_parent, element| {
        let dom = dom_ref(host);
        let (target_parent, element) = (dom.id(target_parent), dom.id(element));
        dom.node(element).parent.is_some()
            || dom.is_host_including_inclusive_ancestor(element, target_parent)
            || (dom.node(target_parent).kind == Kind::Document
                && dom.has_element_child(target_parent))
    },
    node_index: |host, node| {
        let dom = dom_ref(host);
        dom.index_in_parent(dom.id(node))
    },
    create_element: |host, element: ElementForToken<'_>| {
        let dom = dom_mut(host);
        // The intended parent and duplicate-attribute flag are inputs to
        // production element creation (custom elements, form owner);
        // the fixture records the form association and creates the node.
        let _ = dom.id(element.intended_parent);
        let form_element = element.form_element.map(|form| dom.id(form));
        let attributes = element
            .attributes
            .iter()
            .map(|attribute| Attribute {
                local_name: attribute.local_name.to_utf16(),
                prefix: attribute.prefix.map(units),
                namespace_: attribute.namespace_,
                value: units(attribute.value),
            })
            .collect();
        let id = dom.create(Kind::Element {
            namespace_: element.namespace_,
            namespace_uri: element.namespace_uri.map(<[u16]>::to_vec),
            local_name: element.local_name.to_utf16(),
            attributes,
        });
        dom.node_mut(id).form_element = form_element;
        dom.handle(id)
    },
    append_child: |host, parent, child| {
        let dom = dom_mut(host);
        let (parent, child) = (dom.id(parent), dom.id(child));
        dom.insert_before(parent, child, None);
    },
    insert_node: |host, location, child, queue_custom_element_reactions| {
        let dom = dom_mut(host);
        let (parent, child) = (dom.id(location.parent), dom.id(child));
        if queue_custom_element_reactions {
            // Recorded, not run: no custom elements are defined in the
            // fixture, so a production queue would invoke nothing.
            dom.custom_element_reactions_queued += 1;
        }
        dom.record_insertion(InsertionCall::InsertNode, parent, location.offset);
        let reference_child = dom.child_at_offset(parent, location.offset);
        dom.insert_before(parent, child, reference_child);
    },
    reinsert_last_node: |host, location, last_node| {
        let dom = dom_mut(host);
        let (parent, last_node) = (dom.id(location.parent), dom.id(last_node));
        dom.record_insertion(InsertionCall::ReinsertLastNode, parent, location.offset);
        let reference_child = dom.child_at_offset(parent, location.offset);
        dom.remove(last_node);
        let can_be_inserted = !dom.is_host_including_inclusive_ancestor(last_node, parent)
            && (dom.node(parent).kind != Kind::Document || !dom.has_element_child(parent))
            && reference_child.is_none_or(|reference| dom.node(reference).parent == Some(parent));
        if can_be_inserted {
            dom.insert_before(parent, last_node, reference_child);
        }
    },
    move_all_children: |host, from, to| {
        let dom = dom_mut(host);
        let (from, to) = (dom.id(from), dom.id(to));
        for child in dom.node(from).children.clone() {
            dom.insert_before(to, child, None);
        }
    },
    template_content: |host, element| {
        let dom = dom_mut(host);
        let element = dom.id(element);
        if dom.node(element).template_content.is_none() {
            let content = dom.create(Kind::DocumentFragment);
            dom.node_mut(content).fragment_host = Some(element);
            dom.node_mut(element).template_content = Some(content);
        }
        dom.handle(dom.node(element).template_content.expect("template content"))
    },
    attach_declarative_shadow_root: |host, init: DeclarativeShadowRootInit| {
        let dom = dom_mut(host);
        let host_id = dom.id(init.host);
        if dom.node(host_id).shadow_root.is_some() {
            return None;
        }
        let shadow = dom.create(Kind::ShadowRoot {
            mode: init.mode,
            slot_assignment: init.slot_assignment,
            clonable: init.clonable,
            serializable: init.serializable,
            delegates_focus: init.delegates_focus,
            keep_custom_element_registry_null: init.keep_custom_element_registry_null,
        });
        dom.node_mut(shadow).fragment_host = Some(host_id);
        dom.node_mut(host_id).shadow_root = Some(shadow);
        Some(dom.handle(shadow))
    },
    set_template_content: |host, element, content| {
        let dom = dom_mut(host);
        let (element, content) = (dom.id(element), dom.id(content));
        assert!(
            matches!(dom.node(content).kind, Kind::DocumentFragment | Kind::ShadowRoot { .. }),
            "template content is a fragment"
        );
        dom.node_mut(element).template_content = Some(content);
    },
    is_shadow_host: |host, node| {
        let dom = dom_ref(host);
        dom.node(dom.id(node)).shadow_root.is_some()
    },
    sanitizer_action: |host, element| {
        let dom = dom_ref(host);
        let _ = dom.id(element);
        // No sanitizer is configured for this fixture; the parser only
        // asks when one is, so this records rather than decides.
        dom.sanitizer_actions_asked.set(dom.sanitizer_actions_asked.get() + 1);
        SanitizerAction::Keep
    },
    child_at_index: |host, parent, index| {
        let dom = dom_ref(host);
        dom.node(dom.id(parent)).children.get(index).copied().map(|child| dom.handle(child))
    },
    declarative_shadow_root_attributes: |host, element| {
        let dom = dom_ref(host);
        let Kind::Element { attributes, .. } = &dom.node(dom.id(element)).kind else {
            return 0;
        };
        let value = |name: &str| {
            attributes
                .iter()
                .find(|attribute| {
                    attribute.namespace_ == RustFfiHtmlAttributeNamespace::None
                        && text_of(&attribute.local_name) == name
                })
                .map(|attribute| text_of(&attribute.value))
        };
        let mut flags = 0;
        match value("shadowrootmode").as_deref() {
            Some("open") => flags |= SHADOW_ROOT_MODE_OPEN,
            Some("closed") => flags |= SHADOW_ROOT_MODE_CLOSED,
            _ => {}
        }
        if value("shadowrootdelegatesfocus").is_some() {
            flags |= SHADOW_ROOT_DELEGATES_FOCUS;
        }
        if value("shadowrootserializable").is_some() {
            flags |= SHADOW_ROOT_SERIALIZABLE;
        }
        if value("shadowrootslotassignment").as_deref() == Some("manual") {
            flags |= SHADOW_ROOT_SLOT_ASSIGNMENT_MANUAL;
        }
        if value("shadowrootclonable").is_some() {
            flags |= SHADOW_ROOT_CLONABLE;
        }
        if value("shadowrootcustomelementregistry").is_some() {
            flags |= SHADOW_ROOT_CUSTOM_ELEMENT_REGISTRY;
        }
        flags
    },
    set_script_text_from_parser: |host, element| {
        let dom = dom_mut(host);
        let id = dom.id(element);
        dom.node_mut(id).script_text_from_parser = true;
    },
};

/// One parse: tree construction, tokenizer and fixture. Field order
/// is drop order: construction (which holds TreeNodes into the arena)
/// and the tokenizer drop before `dom` frees the arena, including on
/// an early exit that drops the Parser without `finish`. `finish`
/// also drops them explicitly before teardown.
struct Parser {
    construction: TreeConstruction,
    tokenizer: HtmlTokenizer,
    allow_declarative_shadow_roots: bool,
    pending_scripts: Vec<usize>,
    pending_meta_elements: Vec<usize>,
    dom: Box<Dom>,
}

impl Parser {
    fn new(allow_declarative_shadow_roots: bool) -> Self {
        let mut tokenizer = HtmlTokenizer::new(Utf16View::Latin1(&[]));
        tokenizer.set_input_stream_closed(false);
        Self {
            construction: TreeConstruction::default(),
            tokenizer,
            allow_declarative_shadow_roots,
            pending_scripts: Vec::new(),
            pending_meta_elements: Vec::new(),
            dom: Box::new(Dom::new()),
        }
    }

    fn run(&mut self, stop_at_insertion_point: bool) {
        loop {
            // Disjoint field borrows: the run host borrows only `dom`
            // for the duration of this one run (it is consumed by
            // TreeConstruction::run, so the borrow ends before the
            // pending-element handling below touches `dom` again),
            // while construction/tokenizer are separate fields.
            let host = host_parser(&mut self.dom);
            let construction = &raw mut self.construction;
            let tokenizer = &raw mut self.tokenizer;
            let allow_declarative_shadow_roots = self.allow_declarative_shadow_roots;
            // SAFETY: construction and tokenizer are live fields of
            // self, disjoint from the `dom` borrow `host` carries,
            // HOST is the fixture's host, and every node in the
            // construction state is owned by self.dom.
            let result = unsafe {
                TreeConstruction::run(
                    construction,
                    &HOST,
                    tokenizer,
                    host,
                    true,
                    allow_declarative_shadow_roots,
                    stop_at_insertion_point,
                )
            };
            match result {
                RunResult::Ok => return,
                RunResult::ExecuteScript => {
                    let script = self.construction.take_pending_script().expect("pending script");
                    // Recorded, not executed: no JS runs in the fixture.
                    // Resuming is what a host does after a script that
                    // did not write into the document.
                    self.pending_scripts.push(self.dom.id(script));
                }
                RunResult::ExecuteSvgScript => {
                    let script =
                        self.construction.take_pending_svg_script().expect("pending SVG script");
                    self.pending_scripts.push(self.dom.id(script));
                }
                RunResult::ProcessMetaElement => {
                    let meta = self
                        .construction
                        .take_pending_meta_element()
                        .expect("pending meta element");
                    // Recorded; the encoding declaration is not acted on.
                    self.pending_meta_elements.push(self.dom.id(meta));
                }
            }
        }
    }

    /// Network input: incremental chunks through the real tokenizer,
    /// running the tree builder after each chunk. Storage selection
    /// mirrors upstream parser/tests.rs `append_and_close` at the pin:
    /// a chunk whose code units all fit in a byte is handed over as
    /// Latin1 (the café case), a wider chunk as Utf16 (the
    /// em-dash/emoji case) — never Utf16 unconditionally.
    fn feed(&mut self, chunks: &[&str]) {
        for chunk in chunks {
            let code_units: Vec<u16> = chunk.encode_utf16().collect();
            if code_units.iter().all(|&code_unit| code_unit <= 0xff) {
                let bytes: Vec<u8> = code_units.iter().map(|&code_unit| code_unit as u8).collect();
                self.tokenizer.append_input(Utf16View::Latin1(&bytes));
            } else {
                self.tokenizer.append_input(Utf16View::Utf16(&code_units));
            }
            self.run(false);
        }
    }

    /// Network input as raw UTF-16 code units, running the tree
    /// builder after each chunk. Unlike `feed(&[&str])`, a chunk
    /// boundary can fall between the halves of a surrogate pair: the
    /// pinned tokenizer pauses before a trailing high surrogate while
    /// the input stream is open (`should_pause_before_next_input_character`:
    /// "Network input can wait for the next chunk"), so the pair is
    /// completed by the next chunk rather than replaced.
    fn feed_utf16(&mut self, chunks: &[&[u16]]) {
        for chunk in chunks {
            self.tokenizer.append_input(Utf16View::Utf16(chunk));
            self.run(false);
        }
    }

    fn close(&mut self) {
        self.tokenizer.insert_eof();
        self.run(false);
        // As in run(): the host borrows only `dom`, disjoint from
        // construction, and is consumed by the call.
        let host = host_parser(&mut self.dom);
        let construction = &raw mut self.construction;
        // SAFETY: As run().
        unsafe { TreeConstruction::pop_all_open_elements(construction, &HOST, host) };
    }

    fn shape(&self) -> String {
        self.dom.shape(self.dom.document)
    }

    fn body(&self) -> usize {
        let html = *self.dom.node(self.dom.document).children.last().expect("html element");
        self.dom.node(html).children[1]
    }

    fn finish(self) -> (usize, usize) {
        // Every node the construction state still keeps alive must be
        // arena-owned; then parser and tokenizer drop before teardown.
        let mut visited = 0;
        self.construction.visit_nodes(|node| {
            let _ = self.dom.id(node);
            visited += 1;
        });
        let Parser { dom, construction, tokenizer, .. } = self;
        drop(construction);
        drop(tokenizer);
        (dom.teardown(), visited)
    }
}

fn parse(chunks: &[&str]) -> Parser {
    let mut parser = Parser::new(false);
    parser.feed(chunks);
    parser.close();
    parser
}

fn parse_shadow(chunks: &[&str]) -> Parser {
    let mut parser = Parser::new(true);
    parser.feed(chunks);
    parser.close();
    parser
}

/// Script-created parser, as in upstream tests.rs: input is written at
/// the insertion point (Utf16, as upstream `write` does) and the
/// builder stops there.
fn script_created(markup: &str) -> Parser {
    let mut parser = Parser::new(false);
    parser.tokenizer.update_insertion_point();
    let code_units: Vec<u16> = markup.encode_utf16().collect();
    parser.tokenizer.insert_input_at_insertion_point(Utf16View::Utf16(&code_units));
    parser.run(true);
    parser.close();
    parser
}

fn explicit_insertions(parser: &Parser) -> Vec<Insertion> {
    parser
        .dom
        .insertions
        .iter()
        .copied()
        .filter(|insertion| insertion.explicit_offset.is_some())
        .collect()
}

pub fn html_tree_fixture() {
    // Upstream test: every flat sibling of a script-created parser is
    // appended, with no explicit-offset insertion.
    {
        const SIBLING_COUNT: usize = 5000;
        let markup = format!("{}<span>PASS</span>", "<span></span>".repeat(SIBLING_COUNT));
        let parser = script_created(&markup);
        let body = parser.body();
        let insertions_into_body =
            parser.dom.insertions.iter().filter(|insertion| insertion.parent == body).count();
        assert_eq!(insertions_into_body, SIBLING_COUNT + 1);
        assert!(explicit_insertions(&parser).is_empty());
        let children = &parser.dom.node(body).children;
        assert_eq!(children.len(), SIBLING_COUNT + 1);
        assert!(
            children
                .iter()
                .all(|&child| parser.dom.node(child).element_name().as_deref() == Some("span"))
        );
        assert_eq!(parser.dom.shape(*children.last().expect("last span")), "span(\"PASS\")");
        let (freed, _) = parser.finish();
        assert!(freed > SIBLING_COUNT);
    }

    // Upstream test: a foster-parented element is inserted before the
    // table at an explicit offset.
    {
        let parser = script_created("<table><b>fostered</b></table>");
        let body = parser.body();
        assert_eq!(
            explicit_insertions(&parser),
            [Insertion { call: InsertionCall::InsertNode, parent: body, explicit_offset: Some(0) }]
        );
        assert_eq!(parser.shape(), "#document(html(head,body(b(\"fostered\"),table)))");
        parser.finish();
    }

    // Upstream test: foster-parented text likewise.
    {
        let parser = script_created("<table>fostered</table>");
        let body = parser.body();
        let fostered = explicit_insertions(&parser);
        assert!(!fostered.is_empty());
        assert!(fostered.iter().all(
            |insertion| insertion.call == InsertionCall::InsertText && insertion.parent == body
        ));
        assert_eq!(parser.shape(), "#document(html(head,body(\"fostered\",table)))");
        parser.finish();
    }

    // Upstream test: text is one node however the tokenizer emits it.
    // `feed` preserves upstream `append_and_close`'s storage choice:
    // the café input (every code unit <= 0xff) goes in as Latin1, the
    // wide inputs as Utf16.
    for (markup, expected) in [
        (
            "<p>plain<p>caf\u{e9}\nau lait",
            "#document(html(head,body(p(\"plain\"),p(\"caf\u{e9}\\nau lait\"))))",
        ),
        (
            "<p>plain<p>wide \u{2014} \u{1f600}!",
            "#document(html(head,body(p(\"plain\"),p(\"wide \u{2014} \u{1f600}!\"))))",
        ),
        (
            "<p>a &amp; b &lt;<p>x\r\ny\rz<p>&amp;<p>\u{1f600} first",
            "#document(html(head,body(p(\"a & b <\"),p(\"x\\ny\\nz\"),p(\"&\"),p(\"\u{1f600} first\"))))",
        ),
    ] {
        let parser = parse(&[markup]);
        assert_eq!(parser.shape(), expected, "{markup:?}");
        parser.finish();
    }

    // Insertion modes, doctype, attributes and incremental input:
    // chunks split a tag and an entity, and raw UTF-16 chunks split
    // U+1F600 between its high surrogate 0xD83D (end of one chunk,
    // tree builder run with the pair incomplete) and its low
    // surrogate 0xDE00 (start of the next). A `&str` chunk could not
    // express that boundary, so this goes through `feed_utf16`.
    {
        let mut parser = Parser::new(false);
        parser.feed(&[
            "<!DOCTYPE html><html lang=\"en\"><head><title>T</title></head><bo",
            "dy class=\"c\">A&am",
        ]);
        let mut up_to_high_surrogate: Vec<u16> = "p;B ".encode_utf16().collect();
        up_to_high_surrogate.push(0xd83d);
        let mut from_low_surrogate: Vec<u16> = vec![0xde00];
        from_low_surrogate.extend("</body></html>".encode_utf16());
        assert_eq!(up_to_high_surrogate.last(), Some(&0xd83d));
        assert_eq!(from_low_surrogate.first(), Some(&0xde00));
        parser.feed_utf16(&[&up_to_high_surrogate, &from_low_surrogate]);
        parser.close();
        assert_eq!(parser.dom.quirks_mode, Some(RustFfiHtmlQuirksMode::No));
        assert_eq!(
            parser.shape(),
            "#document(<!doctype html \"\" \"\">,html[lang=\"en\"](head(title(\"T\")),body[class=\"c\"](\"A&B \u{1f600}\")))"
        );
        parser.finish();
    }

    // Quirks and limited-quirks from the doctype public/system ids.
    for (markup, mode) in [
        (
            "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.01 Transitional//EN\"><p>x",
            RustFfiHtmlQuirksMode::Yes,
        ),
        (
            "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.01 Transitional//EN\" \"http://www.w3.org/TR/html4/strict.dtd\"><p>x",
            RustFfiHtmlQuirksMode::Limited,
        ),
        ("<p>x", RustFfiHtmlQuirksMode::Yes),
    ] {
        let parser = parse(&[markup]);
        assert_eq!(parser.dom.quirks_mode, Some(mode), "{markup:?}");
        parser.finish();
    }

    // Adoption agency: misnested formatting elements are cloned and
    // reparented, and a furthest block is moved out of the formatting
    // element.
    {
        let parser = parse(&["<p>1<b>2<i>3</b>4</i>5</p>"]);
        assert_eq!(
            parser.shape(),
            "#document(html(head,body(p(\"1\",b(\"2\",i(\"3\")),i(\"4\"),\"5\"))))"
        );
        parser.finish();
        let parser = parse(&["<b><div>text</b>more</div>"]);
        assert_eq!(parser.shape(), "#document(html(head,body(b,div(b(\"text\"),\"more\"))))");
        parser.finish();
    }

    // Active formatting elements are reconstructed in the next block.
    {
        let parser = parse(&["<p><b>one<p>two"]);
        assert_eq!(parser.shape(), "#document(html(head,body(p(b(\"one\")),p(b(\"two\")))))");
        parser.finish();
    }

    // A second html/body tag contributes only its missing attributes.
    {
        let parser = parse(&[
            "<html lang=\"en\"><body class=\"a\"><html dir=\"ltr\" lang=\"fr\"><body id=\"b\" class=\"z\">x",
        ]);
        assert_eq!(
            parser.shape(),
            "#document(html[lang=\"en\" dir=\"ltr\"](head,body[class=\"a\" id=\"b\"](\"x\")))"
        );
        parser.finish();
    }

    // Comments before the html element belong to the document; after
    // the body they belong to the html element.
    {
        let parser = parse(&["<!--before--><p>x</p></body><!--after-->"]);
        assert_eq!(
            parser.shape(),
            "#document(<!--before-->,html(head,body(p(\"x\")),<!--after-->))"
        );
        parser.finish();
    }

    // Template contents live in the template's DocumentFragment, not
    // as children of the template element.
    {
        let parser = parse(&["<p>before</p><template><tr><td>cell</td></tr></template>"]);
        assert_eq!(
            parser.shape(),
            "#document(html(head,body(p(\"before\"),template=>#fragment(tr(td(\"cell\"))))))"
        );
        parser.finish();
    }

    // Declarative shadow root: the template's contents become the
    // host's shadow root and the template itself is not inserted.
    {
        let parser = parse_shadow(&[
            "<div><template shadowrootmode=\"open\" shadowrootdelegatesfocus><p>shadow</p></template>light</div>",
        ]);
        assert_eq!(
            parser.shape(),
            "#document(html(head,body(div+#shadow(open)(p(\"shadow\"))(\"light\"))))"
        );
        parser.finish();
    }

    // Foreign content keeps its namespace, attribute namespaces are
    // adjusted, and HTML integration points switch back.
    {
        let parser = parse(&[
            "<svg><circle r=\"1\" xlink:href=\"#a\"/><foreignObject><div>html</div></foreignObject></svg><math><mi>x</mi></math>",
        ]);
        assert_eq!(
            parser.shape(),
            "#document(html(head,body(svg:svg(svg:circle[r=\"1\" xlink:href=\"#a\"],svg:foreignObject(div(\"html\"))),math:math(math:mi(\"x\")))))"
        );
        parser.finish();
    }

    // Script and meta boundaries stop the run; the fixture records the
    // pending element and resumes without executing or re-decoding.
    {
        let parser = parse(&["<meta charset=\"utf-8\"><script>var x = 1;</script><p>done"]);
        assert_eq!(parser.pending_meta_elements.len(), 1);
        assert_eq!(parser.pending_scripts.len(), 1);
        let script = parser.pending_scripts[0];
        assert_eq!(parser.dom.node(script).element_name().as_deref(), Some("script"));
        assert!(parser.dom.node(script).script_source_line.is_some());
        assert!(!parser.dom.node(script).script_already_started);
        assert_eq!(
            parser.shape(),
            "#document(html(head(meta[charset=\"utf-8\"],script(\"var x = 1;\")),body(p(\"done\"))))"
        );
        parser.finish();
    }

    // Form association is recorded on elements created for the form.
    {
        let parser = parse(&["<form><input name=\"q\"></form>"]);
        assert_eq!(parser.shape(), "#document(html(head,body(form(input[name=\"q\"]))))");
        let body = parser.body();
        let form = parser.dom.node(body).children[0];
        let input = parser.dom.node(form).children[0];
        assert_eq!(parser.dom.node(input).form_element, Some(form));
        parser.finish();
    }

    // Frameset insertion mode replaces the body.
    {
        let parser =
            parse(&["<frameset cols=\"20%,80%\"><frame src=\"a\"><frame src=\"b\"></frameset>"]);
        assert_eq!(
            parser.shape(),
            "#document(html(head,frameset[cols=\"20%,80%\"](frame[src=\"a\"],frame[src=\"b\"])))"
        );
        parser.finish();
    }

    // RCDATA: markup inside textarea is text.
    {
        let parser = parse(&["<textarea><b>not bold</b></textarea>"]);
        assert_eq!(parser.shape(), "#document(html(head,body(textarea(\"<b>not bold</b>\"))))");
        parser.finish();
    }

    println!(
        "r9 actual LibWeb HTML tree construction: upstream foster/text/sibling cases, insertion modes, adoption agency, active formatting, quirks, template/shadow, foreign content ok (native DOM host fixture, no script/layout)"
    );
}
