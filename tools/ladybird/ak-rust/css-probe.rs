use libweb_css_syntax::{
    css_tokenizer::{TokenizerInput, filter_code_points, trim_component_value_boundary_whitespace},
    lexer::{Kind, Lexer, flag, name_of, number_of, string_of, url_of},
};

fn text(input: TokenizerInput<'_>) -> Vec<u16> {
    let mut result = Vec::new();
    input.append_to(&mut result);
    result
}

pub fn css_fixture() {
    // Input preprocessing + original lexer, with comments and CSS escapes.
    // No parser interning or C++ fly-string callbacks are used.
    let input = b"c\\6flor /*c*/ -12.5px 25% #abc \"a\\20 b\" url(a.png) url(a b) \"bad\r\n";
    let filtered = filter_code_points(TokenizerInput::Latin1(input));
    let TokenizerInput::Utf16(units) = filtered.as_input() else {
        // CRLF preprocessing may retain Latin-1 storage; select UTF-16
        // below to make both branches explicit without changing content.
        let widened = text(filtered.as_input());
        check_units(&widened);
        return finish_fixture();
    };
    check_units(units);
    finish_fixture();
}

fn check_units(units: &[u16]) {
    let mut lexer = Lexer::new(units);
    let ident = lexer.next();
    assert_eq!(ident.kind, Kind::Ident);
    assert!(ident.has(flag::ESCAPED));
    assert_eq!(text(name_of(units, ident).input()), "color".encode_utf16().collect::<Vec<_>>());

    let dimension = lexer.next();
    assert_eq!(dimension.kind, Kind::Dimension);
    assert!(dimension.has(flag::COMMENT_BEFORE));
    assert!(dimension.has(flag::SPACE_BEFORE));
    assert!(dimension.has(flag::SIGNED));
    let (start, end) = dimension.number_range();
    assert_eq!(number_of(&units[start..end]), -12.5);
    assert_eq!(text(name_of(units, dimension).input()), "px".encode_utf16().collect::<Vec<_>>());
    let percentage = lexer.next();
    assert_eq!(percentage.kind, Kind::Percentage);
    let (start, end) = percentage.number_range();
    assert_eq!(number_of(&units[start..end]), 25.0);
    let hash = lexer.next();
    assert_eq!(hash.kind, Kind::Hash);
    assert!(hash.has(flag::ID));
    assert_eq!(text(name_of(units, hash).input()), "abc".encode_utf16().collect::<Vec<_>>());
    let string = lexer.next();
    assert_eq!(string.kind, Kind::String);
    assert_eq!(text(string_of(units, string).input()), "a b".encode_utf16().collect::<Vec<_>>());
    let url = lexer.next();
    assert_eq!(url.kind, Kind::Url);
    assert_eq!(text(url_of(units, url).input()), "a.png".encode_utf16().collect::<Vec<_>>());
    assert_eq!(lexer.next().kind, Kind::BadUrl);
    assert_eq!(lexer.next().kind, Kind::BadString);
    assert_eq!(lexer.next().kind, Kind::EndOfFile);
}

fn finish_fixture() {
    // This function calls the real libwebcommon Infra ASCII whitespace
    // helper and uses the actual CSS tokenizer to track component boundaries.
    let open: Vec<u16> = " \tcalc(1px  ".encode_utf16().collect();
    let closed: Vec<u16> = " \tcalc(1px) \r\n".encode_utf16().collect();
    assert_eq!(
        trim_component_value_boundary_whitespace(&open),
        "calc(1px  ".encode_utf16().collect::<Vec<_>>()
    );
    assert_eq!(
        trim_component_value_boundary_whitespace(&closed),
        "calc(1px)".encode_utf16().collect::<Vec<_>>()
    );
    println!(
        "r9 actual LibWeb CSS lexer: preprocessing, escaped identifiers, dimensions, percentages, hash, string, URL, malformed tokens and Infra whitespace ok"
    );
}
