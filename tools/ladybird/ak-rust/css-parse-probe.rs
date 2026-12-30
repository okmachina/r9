// Real pinned parser, not a tokenizer surrogate. The finite fixture is
// syntax-only: no font-dependent style computation or BlobURL authority.
// Unseeded guests refuse before invoking any parser/cache hash state.
use libweb_css_parser::css::{
    color_resolution::{EMPTY_INPUT, to_color},
    parser::{
        syntax_parser::{ParsedRuleKind, ParsedRulePayload, parse_shared_stylesheet},
        value_parser::{ParseContext, ParseOutcome, parse_css_value_from_source},
    },
    property_metadata::{property_id_from_name, property_name},
    style_compute::px_length_unit,
    style_value::StyleValueData,
};
use libweb_css_syntax::css_tokenizer::TokenizerInput;

#[unsafe(no_mangle)]
extern "C" fn r9_css_parse_probe() -> i32 {
    // Preserve native secure entropy policy; no predictable HashMap key.
    let mut entropy = [0u8; 16];
    if !r9_native::secure_random(&mut entropy) {
        return 0;
    }
    let context = ParseContext::default();
    let width = property_id_from_name(b"width").unwrap();
    assert_eq!(property_name(width), "width");
    let ParseOutcome::Parsed(length) =
        parse_css_value_from_source(&context, width, TokenizerInput::Latin1(b"127px"))
    else {
        panic!("width")
    };
    assert!(
        matches!(&*length, StyleValueData::Length{ value, unit } if *value == 127.0 && *unit == px_length_unit())
    );
    assert!(!matches!(
        parse_css_value_from_source(&context, width, TokenizerInput::Latin1(b"not-a-length")),
        ParseOutcome::Parsed(_)
    ));
    let color = property_id_from_name(b"background-color").unwrap();
    let ParseOutcome::Parsed(value) =
        parse_css_value_from_source(&context, color, TokenizerInput::Latin1(b"#123456"))
    else {
        panic!("color")
    };
    let rgba = to_color(&value, &EMPTY_INPUT).unwrap();
    assert_eq!((rgba.r, rgba.g, rgba.b, rgba.a), (0x12, 0x34, 0x56, 255));
    let sheet = parse_shared_stylesheet(TokenizerInput::Latin1(b"p.note, #main { width:12px; width:invalid; width:127px !important; width:9px; background-color:#123456; unknown-property:wrong; }"), Some(&context));
    assert_eq!(sheet.roots.as_slice().len(), 1);
    let rule = &sheet.rules.as_slice()[sheet.roots.as_slice()[0] as usize];
    assert_eq!(rule.rule_kind, ParsedRuleKind::Qualified);
    let ParsedRulePayload::Style { selectors: Some(selectors), declaration_block } = &rule.payload
    else {
        panic!("typed stylesheet rule")
    };
    let list = sheet.selectors.list(selectors.0);
    assert_eq!(list.len(), 2);
    let specs: Vec<_> = list.iter().map(|s| s.specificity().packed()).collect();
    assert_eq!(specs, [0x101, 0x10000]);
    let declarations = declaration_block.properties();
    assert_eq!(declarations.entries().len(), 2);
    let (mut width_seen, mut color_seen) = (false, false);
    for (entry, value) in declarations.entries().iter().zip(declarations.values()) {
        if entry.property() == width {
            assert!(!width_seen);
            width_seen = true;
            assert!(entry.important());
            assert!(
                matches!(&**value, StyleValueData::Length { value, unit } if *value == 127.0 && *unit == px_length_unit())
            );
        } else if entry.property() == color {
            assert!(!color_seen);
            color_seen = true;
            assert!(!entry.important());
            let rgba = to_color(value, &EMPTY_INPUT).unwrap();
            assert_eq!((rgba.r, rgba.g, rgba.b, rgba.a), (0x12, 0x34, 0x56, 255));
        } else {
            panic!("unexpected declaration");
        }
    }
    assert!(width_seen && color_seen);
    1
}
