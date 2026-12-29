// r9 guest fixture for the pinned upstream LibHTTP core TUs (#193).
// This file is hand-written r9 test code, not upstream. Everything it
// asserts runs in vendored upstream HTTP.cpp/Method.cpp/
// StructuredFields.cpp (tools/ladybird/upstream/LibHTTP, byte-identical
// at the Ladybird pin) linked against the genuine libhttp_rust crate
// (#204): HTTP::is_token delegates to upstream FFI::http_is_token from
// the real cbindgen RustFFI.h. No HTTP logic is reimplemented here.
#include <AK/GenericLexer.h>
#include <LibHTTP/HTTP.h>
#include <LibHTTP/Method.h>
#include <LibHTTP/Status.h>
#include <LibHTTP/StructuredFields.h>
#include <stdio.h>
#include <stdlib.h>

namespace {
void expect(bool ok, char const* message)
{
    if (!ok) {
        fputs(message, stderr);
        fputc('\n', stderr);
        abort();
    }
}
}

extern "C" int r9_mixed_main(int, char const* const*)
{
    // HTTP::is_token -> genuine libhttp_rust http_is_token.
    expect(HTTP::is_token("Content-Length"sv), "is_token header name");
    expect(HTTP::is_token("!#$%&'*+-.^_`|~012azAZ"sv), "is_token tchars");
    expect(!HTTP::is_token(""sv), "is_token empty");
    expect(!HTTP::is_token("bad token"sv), "is_token space");
    expect(!HTTP::is_token("bad(token"sv), "is_token paren");
    expect(!HTTP::is_token("bad/token"sv), "is_token slash");
    expect(!HTTP::is_token("bad\x7f" "token"sv), "is_token DEL");

    // Upstream collect_an_http_quoted_string (Fetch spec).
    {
        GenericLexer lexer { "\"a\\\"b\\\\c\" rest"sv };
        auto value = HTTP::collect_an_http_quoted_string(lexer, HTTP::HttpQuotedStringExtractValue::Yes);
        expect(value == "a\"b\\c"sv, "quoted-string extract");
        expect(lexer.remaining() == " rest"sv, "quoted-string lexer position");
    }
    {
        GenericLexer lexer { "\"a\\\"b\""sv };
        auto value = HTTP::collect_an_http_quoted_string(lexer);
        expect(value == "\"a\\\"b\""sv, "quoted-string verbatim");
    }
    {
        GenericLexer lexer { "\"unterminated"sv };
        auto value = HTTP::collect_an_http_quoted_string(lexer, HTTP::HttpQuotedStringExtractValue::Yes);
        expect(value == "unterminated"sv, "quoted-string unterminated");
    }

    // Upstream Method.cpp.
    expect(HTTP::is_method("GET"sv) && HTTP::is_method("M-SEARCH"sv), "is_method");
    expect(!HTTP::is_method(""sv) && !HTTP::is_method("GE T"sv), "is_method rejects");
    expect(HTTP::normalize_method("get"sv) == "GET"sv, "normalize get");
    expect(HTTP::normalize_method("Delete"sv) == "DELETE"sv, "normalize delete");
    expect(HTTP::normalize_method("purge"sv) == "purge"sv, "normalize custom unchanged");
    expect(HTTP::is_cors_safelisted_method("POST"sv) && !HTTP::is_cors_safelisted_method("PUT"sv)
            && !HTTP::is_cors_safelisted_method("post"sv),
        "cors safelisted");
    expect(HTTP::is_forbidden_method("trace"sv) && HTTP::is_forbidden_method("CONNECT"sv)
            && !HTTP::is_forbidden_method("GET"sv),
        "forbidden method");

    // Upstream Status.h.
    expect(HTTP::is_valid_status_code(100) && HTTP::is_valid_status_code(599)
            && !HTTP::is_valid_status_code(99) && !HTTP::is_valid_status_code(600),
        "status code range");
    expect(HTTP::reason_phrase_for_code(200) == "OK"sv, "reason 200");
    expect(HTTP::reason_phrase_for_code(404) == "Not Found"sv, "reason 404");
    expect(HTTP::reason_phrase_for_code(418) == "I'm a teapot"sv, "reason 418");
    expect(HTTP::reason_phrase_for_code(599) == "Internal Server Error"sv, "reason class fallback");

    // Upstream StructuredFields.cpp (RFC 9651), incl. AK Base64.
    {
        auto list = HTTP::StructuredFields::parse<HTTP::StructuredFields::List>(
            "1, 2.5, \"str\", token, ?1, :aGk=:, @1234567890"sv);
        expect(!list.is_error() && list.value().size() == 7, "sf list parses");
        auto const& items = list.value();
        expect(items[0].get<HTTP::StructuredFields::Item>().bare_item.get<i64>() == 1, "sf integer");
        expect(items[1].get<HTTP::StructuredFields::Item>().bare_item.get<double>() == 2.5, "sf decimal");
        expect(items[2].get<HTTP::StructuredFields::Item>().bare_item.get<ByteString>() == "str"sv, "sf string");
        expect(items[3].get<HTTP::StructuredFields::Item>().bare_item.get<HTTP::StructuredFields::Token>().value == "token"sv, "sf token");
        expect(items[4].get<HTTP::StructuredFields::Item>().bare_item.get<bool>(), "sf boolean");
        auto const& bytes = items[5].get<HTTP::StructuredFields::Item>().bare_item.get<ByteBuffer>();
        expect(bytes.size() == 2 && bytes[0] == 'h' && bytes[1] == 'i', "sf byte sequence");
        expect(items[6].get<HTTP::StructuredFields::Item>().bare_item.get<HTTP::StructuredFields::Date>().value == 1234567890, "sf date");
    }
    {
        auto dict = HTTP::StructuredFields::parse<HTTP::StructuredFields::Dictionary>("a=1, b=?0, c"sv);
        expect(!dict.is_error() && dict.value().size() == 3, "sf dictionary parses");
        expect(dict.value().get("a"sv)->get<HTTP::StructuredFields::Item>().bare_item.get<i64>() == 1, "sf dict a");
        expect(!dict.value().get("b"sv)->get<HTTP::StructuredFields::Item>().bare_item.get<bool>(), "sf dict b");
        expect(dict.value().get("c"sv)->get<HTTP::StructuredFields::Item>().bare_item.get<bool>(), "sf dict bare member is true");
    }
    {
        auto item = HTTP::StructuredFields::parse<HTTP::StructuredFields::Item>("42;param=token;flag"sv);
        expect(!item.is_error() && item.value().bare_item.get<i64>() == 42, "sf item");
        expect(item.value().parameters.size() == 2, "sf item parameters");
        expect(item.value().parameters.get("flag"sv)->get<bool>(), "sf parameter flag");
    }
    expect(HTTP::StructuredFields::parse<HTTP::StructuredFields::List>("1,,2"sv).is_error(), "sf list rejects empty member");
    expect(HTTP::StructuredFields::parse<HTTP::StructuredFields::Item>("\"unterminated"sv).is_error(), "sf item rejects unterminated string");
    expect(HTTP::StructuredFields::parse<HTTP::StructuredFields::Dictionary>("A=1"sv).is_error(), "sf dictionary rejects uppercase key");

    puts("r9 actual LibHTTP C++ core: is_token via libhttp_rust, quoted-string, method, status and structured fields ok");
    return 0;
}
