// Exercise actual parsed declarations, not synthetic CSS values or a shadow
// custom-property map. No registry or var() evaluation is claimed here.
pub(crate) fn verify_native_custom_property_store() {
    use libweb_css_parser::css::parser::syntax_parser::ParsedRulePayload;
    use libweb_css_parser::css::{
        css_tokenizer::TokenizerInput,
        parser::{syntax_parser::parse_shared_stylesheet, value_parser::ParseContext},
    };
    fn name(text: &str) -> Utf16FlyString {
        Utf16FlyString::from_utf16(&text.encode_utf16().collect::<Vec<_>>())
    }
    fn parsed(source: &str, parent: Option<Arc<CustomPropertyStore>>) -> Arc<CustomPropertyStore> {
        let context = ParseContext::default();
        let sheet =
            parse_shared_stylesheet(TokenizerInput::Latin1(source.as_bytes()), Some(&context));
        let root = sheet.roots.as_slice()[0];
        let ParsedRulePayload::Style { declaration_block, .. } =
            &sheet.rules.as_slice()[root as usize].payload
        else {
            panic!("expected a parsed style rule");
        };
        let declarations = declaration_block.custom_properties();
        let held: Vec<_> = declarations
            .iter()
            .map(|property| {
                (
                    Utf16FlyString::from_utf16(property.name.units()),
                    property.declaration.important,
                    RetainedStyleValueData::from_arc(property.declaration.value.clone()),
                )
            })
            .collect();
        assert!(!held.is_empty());
        let pointers = held
            .iter()
            .map(|(name, important, value)| {
                (name.raw_identity(), *important, value.pointer().cast())
            })
            .collect();
        // SAFETY: All names and retained values are live until cascaded_child
        // has retained them; the returned store must outlive this parser.
        unsafe { CustomPropertyStore::cascaded_child(parent, pointers) }
    }
    let a = name("--a");
    let b = name("--b");
    let c = name("--c");
    let needs = name("--needs");
    let root = parsed("html { --a: 12px; --b: blue !important; --needs: var(--a); }", None);
    assert_eq!(
        root.declared_names().as_slice(),
        &[a.raw_identity(), b.raw_identity(), needs.raw_identity()]
    );
    assert!(root.get(b.raw_identity()).unwrap().important);
    assert_eq!(root.resolved_value_identity(&needs), None);
    assert_eq!(root.resolved_value_identity(&c), Some(0));
    assert_eq!(
        root.resolved_value_identity(&a),
        Some(root.get(a.raw_identity()).unwrap().value.pointer() as usize)
    );
    let same = parsed("html { --a: 12px; --b: blue !important; --needs: var(--a); }", None);
    let reordered = parsed("html { --b: blue !important; --a: 12px; --needs: var(--a); }", None);
    assert!(CustomPropertyStore::hold_the_same_values(&root, &same));
    assert!(CustomPropertyStore::hold_the_same_values(&same, &root));
    assert!(!CustomPropertyStore::hold_the_same_values(&root, &reordered));
    let child = parsed("p { --a: 14px; --c: red; }", Some(root.clone()));
    assert!(child.parent().is_none(), "original small-store absorption");
    assert_eq!(child.declared_names().as_slice(), &[a.raw_identity(), c.raw_identity()]);
    assert!(!child.declares(b.raw_identity()));
    assert!(child.get(b.raw_identity()).unwrap().important);
    assert!(
        child.get(a.raw_identity()).unwrap().value != root.get(a.raw_identity()).unwrap().value
    );
    assert_eq!(
        child.get(b.raw_identity()).unwrap().value.pointer(),
        root.get(b.raw_identity()).unwrap().value.pointer()
    );

    // Exercise the upstream animation overlay ownership and rebase algorithms,
    // without pretending this fixture runs keyframe sampling.
    let sample = Arc::new(CustomPropertyStore::animation_overlay(
        [(a.raw_identity(), child.get(a.raw_identity()).unwrap().clone())].into_iter(),
        Some(root.clone()),
    ));
    assert!(!sample.follows_animated_font());
    assert!(Arc::ptr_eq(sample.chain_parent().unwrap(), &root));
    assert_eq!(
        sample.get(a.raw_identity()).unwrap().value.pointer(),
        child.get(a.raw_identity()).unwrap().value.pointer()
    );
    let following = Arc::new(CustomPropertyStore::overlay_following_animated_font(
        [(c.raw_identity(), child.get(c.raw_identity()).unwrap().clone())].into_iter(),
        Some(sample.clone()),
    ));
    assert!(following.follows_animated_font());
    assert!(Arc::ptr_eq(following.sampled_beneath_animated_font().unwrap(), &sample));
    assert_eq!(following.declared_count_with_sampled_beneath_animated_font(), 2);
    let rebased = following.animation_overlay_over(Some(&root));
    assert!(Arc::ptr_eq(&sample, &rebased));
    assert!(!rebased.holds(&c));

    // Larger stores preserve the parent chain until the actual upstream
    // ancestral bound is reached, then flatten while preserving live values.
    let mut previous = root.clone();
    let mut flattened = false;
    for depth in 0..=u32::from(MAX_ANCESTOR_COUNT) {
        let css = format!(
            "p {{ {} }}",
            (0..9).map(|i| format!("--depth-{depth}-{i}: {depth}px;")).collect::<String>()
        );
        let current = parsed(&css, Some(previous));
        assert!(current.ancestor_count < MAX_ANCESTOR_COUNT);
        if depth > 2 && current.parent().is_none() {
            flattened = true;
        }
        previous = current;
    }
    assert!(flattened);
    assert_eq!(
        previous.get(a.raw_identity()).unwrap().value.pointer(),
        root.get(a.raw_identity()).unwrap().value.pointer()
    );
    assert!(previous.holds(&name("--depth-0-8")));
    assert!(previous.holds(&name("--depth-32-8")));
    let weak = Arc::downgrade(&previous);
    drop(previous);
    assert!(weak.upgrade().is_none());
    println!(
        "r9 actual custom property store: parsed values, inheritance, bounded chains and overlay ownership ok"
    );
}
