// Construct the actual rare facts of an ordinary computed style and a
// genuine custom declaration. The extraction does not enable sampled
// derived styles or synthetic animation results.
pub(crate) fn native_style_rare_fixture() -> (Arc<RareStyleFacts>, CustomDeclarations) {
    use crate::css::computed_longhand_table::LonghandTableFlags;
    use crate::css::style::custom_property_cascade::LonghandCustomPropertyReads;
    use libweb_css_parser::css::{
        css_enums::keyword, property_metadata::property_id, style::cascade::CascadeOperator,
    };
    let mut flags = LonghandTableFlags::empty();
    flags.set_important(property_id::WIDTH, true);
    flags.mark_evaluated(property_id::WIDTH);
    let reads =
        ComputationReads { environment_reads: StyleEnvironment::VIEWPORT, ..Default::default() };
    let facts = RareStyleFacts::of_computation(
        InheritableCustomProperties::Held,
        0,
        Arc::new(flags),
        GroupValueFacts::empty(),
        LonghandCustomPropertyReads::None,
        reads,
        DeclarationScopes::new(DeclarationScope::Unscoped, None),
    );
    assert!(facts.table_flags.is_important(property_id::WIDTH));
    assert!(facts.table_flags.is_evaluated(property_id::WIDTH));
    assert!(facts.reads.environment_reads.intersects(StyleEnvironment::VIEWPORT_WIDTH));
    assert!(facts.same_as(&facts.clone()));
    let name: Vec<_> = "--native".encode_utf16().collect();
    let atom = crate::css::style::process_atoms().intern(&name).atom();
    let declaration = CustomDeclaration::new(atom, true, CascadeOperator::Declared);
    let value = RetainedStyleValueData::shared_keyword(keyword::AUTO).clone();
    let declarations = Arc::from([(declaration, value)]);
    (Arc::new(facts), declarations)
}
