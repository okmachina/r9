// Actual pinned upstream LibJS parser proof. No JS execution or regex engine
// integration is claimed. The embedding callback refuses regex literals rather
// than validating them with a substitute.
use ak::Zone;
use libjs_parser::{
    base::{Mode, Parser, RegexCheckError},
    columns::tag,
    intern::Interner,
};

fn unavailable_regex<'z>(
    _zone: &'z Zone,
    _pattern: &[u16],
    _flags: &[u16],
) -> Result<(), RegexCheckError<'z>> {
    Err(RegexCheckError::Invalid("r9 regex validation is not integrated"))
}

pub fn parse_fixture(stack_limit: usize) {
    let zone = Zone::new(16 << 20, c"r9-js-parser");
    let initial = Interner::initial(&zone);
    // Actual Unicode ID_Start/Continue via the native ICU4X adapter:
    // Greek, a combining character in a name, and a supplementary letter.
    let source: Vec<u16> = std::hint::black_box(
        "let π = 1; let e\u{0301} = 2; let \u{10400} = 3; async function f(x) { class C { method() { return `v=${x}`; } } return await x; }",
    ).encode_utf16().collect();
    let mut parser = Parser::new(
        &zone,
        &source,
        false,
        Mode::Full,
        &initial.tables(),
        unavailable_regex,
        Some(stack_limit),
    );
    let root = parser.parse_program();
    assert!(parser.err.is_none(), "upstream parser rejected a valid script");
    assert_eq!(parser.ast.tag[root as usize], tag::PROGRAM);
    for expected in [tag::FUNCTION_DECL, tag::CLASS_DECL, tag::TEMPLATE, tag::AWAIT] {
        assert!(parser.ast.tag.contains(&expected), "missing actual AST tag {expected}");
    }
    for expected in ["π", "e\u{0301}", "\u{10400}"] {
        assert!(
            (0..parser.interner.len())
                .any(|i| parser.interner.text(i as u32) == expected.as_bytes()),
            "missing actual interned identifier {expected}"
        );
    }
    assert!(parser.index.start.len() >= 2);
    // Each case must produce an actual diagnostic, not success.
    for invalid in ["let = ;", "let \u{0301}bad = 1;", "let x = /x/;"] {
        let source: Vec<u16> = std::hint::black_box(invalid).encode_utf16().collect();
        let mut parser = Parser::new(
            &zone,
            &source,
            false,
            Mode::Full,
            &initial.tables(),
            unavailable_regex,
            Some(stack_limit),
        );
        parser.parse_program();
        let err = parser.err.expect("invalid/unsupported source accepted");
        assert!(!err.message.is_empty());
        assert!(err.pos <= source.len() as u32);
        if invalid.contains('/') {
            assert!(err.message.contains("r9 regex validation is not integrated"));
        }
    }
    println!(
        "r9 actual LibJS parser: Unicode identifiers, function/class/template/await AST and diagnostics ok (no JS execution)"
    );
}
