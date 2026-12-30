// r9 guest fixture for the pinned upstream LibHTTP core TUs (#193)
// and Header/HeaderList closure (#250). This file is hand-written r9
// test code, not upstream. Everything it asserts runs in vendored
// upstream HTTP.cpp/Method.cpp/StructuredFields.cpp/Header.cpp/
// HeaderList.cpp (tools/ladybird/ladybird/LibHTTP, byte-identical at
// the Ladybird pin) linked against the genuine libhttp_rust crate
// (#204) through the real cbindgen RustFFI.h, the pinned LibTextCodec
// C++ wrappers (#257) for isomorphic_encode, and the genuine LibIPC
// Encoder/Decoder data wire from the checksum-verified archive (the
// #216 stdipc closure; codec only, no transport — r9 IPC is 9P). No
// upstream HTTP logic is reimplemented here; the independent r9-native
// HTTP/1.x framing and transport tests live in http-net*.cpp.
#include "http-net.h"
#include <AK/GenericLexer.h>
#include <AK/MemoryStream.h>
#include <AK/Utf16View.h>
#include <LibHTTP/HTTP.h>
#include <LibHTTP/Header.h>
#include <LibHTTP/HeaderList.h>
#include <LibHTTP/Method.h>
#include <LibHTTP/Status.h>
#include <LibHTTP/StructuredFields.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/Encoder.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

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

extern "C" int r9_mixed_main(int argc, char const* const* argv)
{
    if (argc == 2 && strcmp(argv[1], "network") == 0) {
        R9HTTP::native_regressions();
        return 0;
    }
    R9HTTP::parser_regressions();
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

    // Upstream Header.cpp helpers over genuine libhttp_rust FFI.
    expect(HTTP::is_header_name("Content-Length"sv) && !HTTP::is_header_name("bad name"sv)
            && !HTTP::is_header_name(""sv),
        "is_header_name");
    expect(HTTP::is_header_value("text/html"sv) && HTTP::is_header_value(""sv)
            && HTTP::is_header_value("a\tb"sv) && !HTTP::is_header_value("\t padded \t"sv)
            && !HTTP::is_header_value("bad\0value"sv) && !HTTP::is_header_value("bad\nvalue"sv),
        "is_header_value");
    expect(HTTP::normalize_header_value(" \t value \t "sv) == "value"sv, "normalize_header_value trims");
    expect(HTTP::normalize_header_value("   "sv) == ""sv, "normalize_header_value all whitespace");
    expect(HTTP::normalize_header_value("a b"sv) == "a b"sv, "normalize_header_value inner space kept");
    {
        auto split = HTTP::get_decode_and_split_header_value("\"1,2\", 3"sv);
        expect(split.size() == 2 && split[0] == "\"1,2\""sv && split[1] == "3"sv, "get_decode_and_split quoted");
        auto latin1 = HTTP::get_decode_and_split_header_value("\xe9, b"sv);
        expect(latin1.size() == 2 && latin1[0].bytes_as_string_view() == "\xc3\xa9"sv, "get_decode_and_split isomorphic decode");
    }
    {
        Vector<ByteString> names { "B", "a", "b", "A-c" };
        auto set = HTTP::convert_header_names_to_a_sorted_lowercase_set(names.span());
        expect(set.size() == 3 && set[0] == "a"sv && set[1] == "a-c"sv && set[2] == "b"sv,
            "sorted lowercase header name set");
    }
    {
        // extract_header_values: list headers split, others verbatim,
        // malformed list values rejected (upstream Rust test cases).
        auto csp = HTTP::Header { "Content-Security-Policy", " default-src 'self' ,\x0c, img-src * " }.extract_header_values();
        expect(csp.has_value() && csp->size() == 2 && (*csp)[0] == "default-src 'self'"sv && (*csp)[1] == "img-src *"sv,
            "extract_header_values csp");
        auto other = HTTP::Header { "X-Other", "a, b" }.extract_header_values();
        expect(other.has_value() && other->size() == 1 && (*other)[0] == "a, b"sv, "extract_header_values verbatim");
        expect(!HTTP::Header { "Accept-Ranges", "no no" }.extract_header_values().has_value(),
            "extract_header_values malformed rejected");
    }

    // Forbidden request/response headers (Fetch), via libhttp_rust.
    expect(HTTP::is_forbidden_request_header("cookie"sv, ""sv), "forbidden request cookie");
    expect(HTTP::is_forbidden_request_header("Proxy-Authorization"sv, ""sv), "forbidden request proxy-auth");
    expect(HTTP::is_forbidden_request_header("SEC-fetch-mode"sv, ""sv), "forbidden request sec- prefix");
    expect(!HTTP::is_forbidden_request_header("Se"sv, ""sv), "forbidden request short name ok");
    expect(!HTTP::is_forbidden_request_header("X-Custom"sv, "TRACE"sv), "forbidden request custom ok");
    expect(HTTP::is_forbidden_request_header("X-HTTP-Method"sv, "GET, trace"sv), "forbidden request method override trace");
    expect(!HTTP::is_forbidden_request_header("X-Method-Override"sv, "PUT"sv), "forbidden request method override put ok");
    expect(HTTP::is_forbidden_response_header_name("set-cookie2"sv), "forbidden response set-cookie2");
    expect(HTTP::is_forbidden_response_header_name("Set-Cookie"sv), "forbidden response set-cookie");
    expect(!HTTP::is_forbidden_response_header_name("set-cookie3"sv), "forbidden response set-cookie3 ok");

    // Range parsing and content-range building, via libhttp_rust.
    {
        auto range = HTTP::parse_single_range_header_value("bytes=0-9"sv, false);
        expect(range.has_value() && range->start == Optional<u64> { 0 } && range->end == Optional<u64> { 9 }, "range closed");
        range = HTTP::parse_single_range_header_value("bytes=5-"sv, false);
        expect(range.has_value() && range->start == Optional<u64> { 5 } && !range->end.has_value(), "range open end");
        range = HTTP::parse_single_range_header_value("bytes=-5"sv, false);
        expect(range.has_value() && !range->start.has_value() && range->end == Optional<u64> { 5 }, "range suffix");
        expect(!HTTP::parse_single_range_header_value("bytes=-"sv, false).has_value(), "range empty rejected");
        expect(!HTTP::parse_single_range_header_value("bytes=9-0"sv, false).has_value(), "range inverted rejected");
        expect(!HTTP::parse_single_range_header_value("bytes=0-9,"sv, false).has_value(), "range multi rejected");
        expect(!HTTP::parse_single_range_header_value("items=0-9"sv, false).has_value(), "range unit rejected");
        expect(!HTTP::parse_single_range_header_value("bytes = 0 - 9"sv, false).has_value(), "range whitespace strict");
        range = HTTP::parse_single_range_header_value("bytes \t= 0 - 9"sv, true);
        expect(range.has_value() && range->start == Optional<u64> { 0 } && range->end == Optional<u64> { 9 }, "range whitespace allowed");
        expect(HTTP::build_content_range(0, 9, 100) == "bytes 0-9/100"sv, "build_content_range");
    }

    // Header::isomorphic_encode through pinned LibTextCodec C++ (#257):
    // bytes/code points >= 0x80 map to themselves, never UTF-8 expanded.
    {
        auto header = HTTP::Header::isomorphic_encode("X-Test"sv, "caf\xc3\xa9"sv);
        expect(header.name == "X-Test"sv && header.value == "caf\xe9"sv, "isomorphic_encode bytes identity");
        auto utf16 = HTTP::Header::isomorphic_encode("X-Test"sv, u"caf\u00e9"sv);
        expect(utf16.value == "caf\xe9"sv, "isomorphic_encode utf16 identity");
    }

    // Upstream HeaderList.cpp: append/get/set/combine/delete.
    {
        auto list = HTTP::HeaderList::create();
        list->append({ "Accept", "a" });
        list->append({ "X-Other", "x" });
        list->append({ "accept", "b" }); // append reuses first spelling
        expect(list->headers().size() == 3 && list->headers()[2].name == "Accept"sv, "append reuses name spelling");
        expect(list->contains("ACCEPT"sv) && !list->contains("Missing"sv), "contains case-insensitive");
        expect(list->get("ACCEPT"sv) == Optional<ByteString> { "a, b" }, "get joins values");
        expect(!list->get("Missing"sv).has_value(), "get missing is null");
        auto split = list->get_decode_and_split("accept"sv);
        expect(split.has_value() && split->size() == 2 && (*split)[0] == "a"sv && (*split)[1] == "b"sv,
            "get_decode_and_split");
        auto unique = list->unique_names();
        expect(unique.size() == 2 && unique[0] == "Accept"sv && unique[1] == "X-Other"sv, "unique_names");
        list->delete_("accept"sv);
        expect(list->headers().size() == 1 && list->headers()[0].name == "X-Other"sv, "delete_ removes all matching");
    }
    {
        auto list = HTTP::HeaderList::create(Vector<HTTP::Header> { { "X", "0" }, { "A", "1" }, { "B", "2" }, { "a", "3" }, { "A", "4" } });
        list->set({ "a", "5" }); // keeps first position/spelling, drops rest
        expect(list->headers().size() == 3 && list->headers()[1].name == "A"sv && list->headers()[1].value == "5"sv
                && list->headers()[2].name == "B"sv,
            "set keeps first header");
        list->set({ "C", "6" });
        expect(list->headers().size() == 4 && list->headers()[3].name == "C"sv, "set appends when absent");
    }
    {
        auto list = HTTP::HeaderList::create(Vector<HTTP::Header> { { "A", "1" }, { "B", "2" }, { "a", "3" } });
        list->combine({ "a", "4" });
        list->combine({ "C", "5" });
        expect(list->headers().size() == 4 && list->headers()[0].value == "1, 4"sv && list->headers()[2].value == "3"sv
                && list->headers()[3].name == "C"sv,
            "combine joins into first");
    }
    {
        // sort_and_combine via libhttp_rust: sorted lowercase names,
        // values combined, each Set-Cookie kept separate.
        auto list = HTTP::HeaderList::create(Vector<HTTP::Header> {
            { "Set-Cookie", "a=1" }, { "B", "2" }, { "a", "1" }, { "set-cookie", "b=2" }, { "b", "3" } });
        auto sorted = list->sort_and_combine();
        expect(sorted.size() == 4 && sorted[0].name == "a"sv && sorted[0].value == "1"sv
                && sorted[1].name == "b"sv && sorted[1].value == "2, 3"sv
                && sorted[2].name == "set-cookie"sv && sorted[2].value == "a=1"sv
                && sorted[3].name == "set-cookie"sv && sorted[3].value == "b=2"sv,
            "sort_and_combine keeps set-cookie separate");
    }
    {
        auto list = HTTP::HeaderList::create(Vector<HTTP::Header> { { "A", " 1 " }, { "B", "2" } });
        auto normalized = list->with_normalized_values();
        expect(normalized->headers()[0].value == "1"sv && normalized->headers()[1].value == "2"sv,
            "with_normalized_values");
    }

    // extract_header_list_values / extract_length via libhttp_rust.
    {
        auto list = HTTP::HeaderList::create(Vector<HTTP::Header> {
            { "Access-Control-Allow-Headers", "a, b" },
            { "access-control-allow-headers", "c" },
            { "Accept-Ranges", "no no" } });
        auto values = list->extract_header_list_values("Access-Control-Allow-Headers"sv);
        expect(values.has<Vector<ByteString>>() && values.get<Vector<ByteString>>().size() == 3
                && values.get<Vector<ByteString>>()[0] == "a"sv && values.get<Vector<ByteString>>()[2] == "c"sv,
            "extract_header_list_values combines");
        expect(list->extract_header_list_values("Accept-Ranges"sv).has<HTTP::HeaderList::ExtractHeaderParseFailure>(),
            "extract_header_list_values malformed fails");
        expect(list->extract_header_list_values("Missing"sv).has<Empty>(), "extract_header_list_values missing is null");
    }
    {
        auto length_of = [](Vector<HTTP::Header> headers) {
            return HTTP::HeaderList::create(move(headers))->extract_length();
        };
        expect(length_of({}).has<Empty>(), "extract_length absent is null");
        auto length = length_of({ { "Content-Length", "42" } });
        expect(length.has<u64>() && length.get<u64>() == 42, "extract_length value");
        length = length_of({ { "Content-Length", "42, 42" } });
        expect(length.has<u64>() && length.get<u64>() == 42, "extract_length duplicate same value");
        length = length_of({ { "Content-Length", "42" }, { "content-length", "42" } });
        expect(length.has<u64>() && length.get<u64>() == 42, "extract_length duplicate headers same value");
        expect(length_of({ { "Content-Length", "42, 43" } }).has<HTTP::HeaderList::ExtractLengthFailure>(),
            "extract_length duplicate differing values fails");
        expect(length_of({ { "Content-Length", "42" }, { "Content-Length", "43" } })
                .has<HTTP::HeaderList::ExtractLengthFailure>(),
            "extract_length duplicate headers differing fails");
        // Malformed lengths are null upstream (not a length, not failure):
        // the transport (#251) must still reject them as framing errors.
        expect(length_of({ { "Content-Length", "" } }).has<Empty>(), "extract_length empty is null");
        expect(length_of({ { "Content-Length", "+42" } }).has<Empty>(), "extract_length signed is null");
        expect(length_of({ { "Content-Length", "4 2" } }).has<Empty>(), "extract_length spaced is null");
        expect(length_of({ { "Content-Length", "99999999999999999999" } }).has<Empty>(), "extract_length overflow is null");
    }
    {
        auto list = HTTP::HeaderList::create(Vector<HTTP::Header> { { "Content-Range", "bytes 0-9/100" } });
        auto values = list->extract_content_range_values();
        expect(values.has<HTTP::HeaderList::ContentRangeValues>()
                && values.get<HTTP::HeaderList::ContentRangeValues>().first_byte_pos == 0
                && values.get<HTTP::HeaderList::ContentRangeValues>().last_byte_pos == 9
                && values.get<HTTP::HeaderList::ContentRangeValues>().complete_length == Optional<u64> { 100 },
            "extract_content_range_values");
        auto star = HTTP::HeaderList::create(Vector<HTTP::Header> { { "Content-Range", "bytes 5-6/*" } })
                        ->extract_content_range_values();
        expect(star.has<HTTP::HeaderList::ContentRangeValues>()
                && !star.get<HTTP::HeaderList::ContentRangeValues>().complete_length.has_value(),
            "extract_content_range_values star");
        expect(HTTP::HeaderList::create()->extract_content_range_values()
                .has<HTTP::HeaderList::ExtractContentRangeFailure>(),
            "extract_content_range_values absent fails");
    }

    // IPC encode/decode of Header (Header.cpp specializations) over the
    // genuine LibIPC Encoder/Decoder data wire. Codec compatibility
    // only: no transport, connection or descriptor passing (9P is r9 IPC).
    {
        IPC::MessageBuffer buffer;
        IPC::Encoder encoder(buffer);
        auto encoded = encoder.encode(HTTP::Header { "Content-Length", "42" });
        expect(!encoded.is_error(), "ipc encode header");
        expect(buffer.attachments().is_empty(), "ipc encode header no attachments");
        Queue<IPC::Attachment> attachments;
        FixedMemoryStream stream(buffer.data().span());
        IPC::Decoder decoder(stream, attachments);
        auto decoded = decoder.decode<HTTP::Header>();
        expect(!decoded.is_error() && decoded.value().name == "Content-Length"sv && decoded.value().value == "42"sv,
            "ipc decode header round-trip");
        expect(stream.is_eof(), "ipc decode header consumed wire");
        FixedMemoryStream short_stream(buffer.data().span().slice(0, 2));
        IPC::Decoder truncated(short_stream, attachments);
        expect(truncated.decode<HTTP::Header>().is_error(), "ipc decode header truncated rejected");
    }

    puts("r9 actual LibHTTP C++ core and Header/HeaderList: is_token via libhttp_rust, quoted-string, method, status, structured fields, header list append/get/set/combine/sort, extract length/values, forbidden headers, range and IPC header codec ok");
    return 0;
}
