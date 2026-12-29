use ak::Utf16View;
use libweb_html_tokenizer::{
    token::{TagId, TokenPayload, TokenType},
    tokenizer::HtmlTokenizer,
};

pub fn html_fixture() {
    // The actual tokenizer consumes incremental UTF-16 input, including
    // a named entity split across feeds. The standalone name representation
    // is the upstream test path, not a C++ fly-string ABI.
    let initial: Vec<u16> =
        "<DIV data-name='a&amp;b' data-name='ignored'>A&NotEqual".encode_utf16().collect();
    let mut tokenizer = HtmlTokenizer::new(Utf16View::Utf16(&initial));
    tokenizer.set_input_stream_closed(false);
    let start = tokenizer.next_token(false, false).expect("start tag");
    assert_eq!(start.token_type, TokenType::StartTag);
    assert!(start.tag_name().equals("div"));
    assert_eq!(start.tag_id(), TagId::for_name("div"));
    assert!(start.had_duplicate_attribute());
    let TokenPayload::Tag { attributes, .. } = start.payload else {
        panic!("tag payload");
    };
    assert_eq!(attributes.len(), 1);
    assert!(attributes[0].local_name.equals("data-name"));
    assert_eq!(attributes[0].value.to_utf16(), "a&b".encode_utf16().collect::<Vec<_>>());
    let mut text = Vec::new();
    while let Some(token) = tokenizer.next_token(false, false) {
        assert_eq!(token.token_type, TokenType::Character);
        text.push(token.code_point);
    }
    tokenizer.parser_did_run();
    let rest: Vec<u16> = "Tilde;&#x1F600;</DIV>".encode_utf16().collect();
    tokenizer.append_input(Utf16View::Utf16(&rest));
    tokenizer.set_input_stream_closed(true);
    loop {
        let token = tokenizer.next_token(false, false).expect("token or end tag");
        if token.token_type == TokenType::EndTag {
            assert!(token.tag_name().equals("div"));
            break;
        }
        assert_eq!(token.token_type, TokenType::Character);
        text.push(token.code_point);
    }
    assert_eq!(text, [u32::from('A'), 0x2242, 0x0338, 0x1f600]);
    assert_eq!(tokenizer.next_token(false, false).expect("EOF").token_type, TokenType::EndOfFile);
    assert!(tokenizer.next_token(false, false).is_none());

    let malformed: Vec<u16> = "&#0;".encode_utf16().collect();
    let mut malformed = HtmlTokenizer::new(Utf16View::Utf16(&malformed));
    malformed.set_input_stream_closed(true);
    let replacement = malformed.next_token(false, false).expect("replacement");
    assert_eq!(replacement.token_type, TokenType::Character);
    assert_eq!(replacement.code_point, 0xfffd);
    assert_eq!(malformed.next_token(false, false).expect("EOF").token_type, TokenType::EndOfFile);
    println!(
        "r9 actual LibWeb HTML tokenizer: tags, attributes, incremental entities, malformed-reference recovery ok (standalone names)"
    );
}
