//! Ladybird's tab file system, after acme's window file system: the
//! browser serves a 9P tree with a directory per tab, so browsing is
//! scriptable from rc with cat and echo, and the GUI chrome, when it
//! comes, is one client of the same tree.
//!
//! The tree:
//!
//! ```text
//! new                 open to create a tab; reading it gives the id
//! tabs/               the open tabs, by id
//! tabs/<id>/url       read the current URL; write one to navigate
//! tabs/<id>/title     the page title
//! tabs/<id>/body      the page as text
//! tabs/<id>/html      the page source
//! tabs/<id>/ctl       write back, forward, reload, stop or close
//! tabs/<id>/event     navigation and load events, one per line
//! tabs/<id>/history   visited URLs, one per line, current marked *
//! cookies             the cookie jar, one cookie per line
//! bookmarks           bookmarked pages, one per line
//! ```
//!
//! `history` is read-only: each line is two spaces and a URL, or
//! `* ` and the URL the tab stands on; ctl back/forward move the
//! mark.  `cookies` reads as `host name=value` lines; writing such
//! a line sets or replaces that cookie, writing `host name=` with
//! an empty value deletes it.  `bookmarks` reads as `url title`
//! lines (title may be empty); writing one adds or replaces the
//! bookmark for that URL, writing `-url` removes it.  Both are
//! in-memory only: nothing persists across a reboot yet.  Cookies
//! are sent on fetch and stored from `Set-Cookie` response headers,
//! scoped by exact host match only — no domain, path or expiry
//! semantics yet.  This engine is HTTP-only, so a `Secure` cookie
//! is refused rather than stripped and sent over plaintext.  Those
//! are the honest limits of the minimal semantics.
//!
//! Fetching goes through a [`Transport`]: in the guest that is Plan 9
//! networking — dial through `/net` clone/ctl/data files, names
//! resolved by the DNS file server (`ndb/dns` model) — never sockets
//! and never an embedded resolver, per the design on r9 #88.  The
//! contracts are posted (#89/#90) and the client side is
//! libc::net::dial_tcp (#98); Dot's guest `/net` transport
//! (#89/#94) and DNS server (#90/#95) are not landed yet, so the
//! transport is a trait: the guest implementation dials through
//! dial_tcp and fails honestly until those files exist in the
//! guest, tests use a fixture, and the tab file interface does not
//! change when the guest services land.  The engine behind it is minimal for the MVP — HTTP fetch and
//! text extraction — until the Ladybird/Lagom phases of #88 catch up;
//! `about:` pages are served locally, as a browser serves them.
//! Chunked bodies are decoded and redirects followed (bounded,
//! cookies stored per hop); decoded and per-chain bodies count
//! against one response cap.
//!
//! This is the logic apart from its system calls, so it can be
//! tested on the host; main.rs is the service and the `/net`
//! transport.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use jetstream_9p::core as p9;
use jetstream_wireformat::{Data, WireFormat};

/// The largest 9P message, as r9's MAXRPC: a header plus the 8192
/// bytes a read or write carries.
pub const MAXRPC: usize = 24 + 8192;
const IOHDRSZ: u32 = 24;

/// Redirect hops followed before a navigation fails: enough for
/// real chains, bounded so a loop is an error, not a hang.
pub const MAX_REDIRECTS: usize = 5;

/// A fetched page: the status line's code and the body bytes.
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// The `Location` header, for redirects; the browser follows
    /// it (bounded), resolving it against the request URL.
    pub location: Option<String>,
    /// `Set-Cookie` header values, as `name=value` pairs with any
    /// attributes stripped; the browser stores them host-scoped.
    /// A `Secure` cookie is dropped here, not stripped: this
    /// engine is HTTP-only and must not send it over plaintext.
    pub set_cookies: Vec<String>,
}

/// How a page is fetched.  The one implementation in the guest dials
/// through `/net` and asks the DNS file server; a test's fixture
/// answers from memory.  An error is the string the write to `url`
/// fails with, as a 9P write carries its error back.
pub trait Transport {
    /// Fetch `url`, sending `cookie_header` (the jar's cookies for
    /// the URL's exact host, `name=value; name=value`) as the
    /// request's Cookie header when it is not empty.
    fn fetch(&mut self, url: &str, cookie_header: &str) -> Result<Response, String>;
}

/// A parsed URL: the scheme, host, port and path a fetch needs.
/// Only http and about are understood; https waits for TLS in the
/// Ladybird phases, and says so rather than failing obscurely.
#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_url(text: &str) -> Result<Url, String> {
    let text = text.trim();
    // The authority and path are copied verbatim into the HTTP
    // request (Host header and request line), so an interior
    // control or space would inject headers or split the request
    // line: reject ASCII controls and whitespace anywhere in the
    // trimmed URL, before any dialing.  ASCII whitespace other
    // than space is already a control.  Percent-encoded bytes
    // (%20, %0d%0a) are not decoded and stay allowed.  Checking
    // the whole URL also keeps controls out of about: names and
    // the tab event log, which record the URL per line.
    if text.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return Err("bad url: control or whitespace".into());
    }
    // A scheme prefix (RFC 3986: ALPHA *( ALPHA / DIGIT / "+" /
    // "-" / "." ) ":") before any '/', '?' or '#' makes this an
    // absolute URI, however it is spelled: about:tabs and
    // mailto:someone@example.test are schemes, not relative
    // paths, and are judged here rather than merged against a
    // base.  Schemes are case-insensitive and stored lowercase.
    let Some(scheme) = scheme_prefix(text) else {
        return Err("bad url".into());
    };
    let after_scheme = &text[scheme.len() + 1..];
    if scheme.eq_ignore_ascii_case("about") {
        return Ok(Url {
            scheme: "about".into(),
            host: String::new(),
            port: 0,
            path: after_scheme.to_string(),
        });
    }
    if scheme.eq_ignore_ascii_case("https") {
        return Err("https: no TLS yet".into());
    }
    if !scheme.eq_ignore_ascii_case("http") {
        return Err(format!("unsupported scheme: {scheme}"));
    }
    let rest = after_scheme.strip_prefix("//").ok_or("bad url: http needs //authority")?;
    // The authority ends at the first '/' or '?': a query-only
    // URL (http://host?x=1, as a redirect Location may supply)
    // has no path segment, so the request path is "/" with the
    // query attached, not a hostname containing "?x=1".
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) if rest.as_bytes()[i] == b'/' => (rest[..i].to_string(), rest[i..].to_string()),
        Some(i) => (rest[..i].to_string(), format!("/{}", &rest[i..])),
        None => (rest.to_string(), "/".to_string()),
    };
    if authority.is_empty() {
        return Err("bad url: no host".into());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => {
            (h.to_string(), p.parse::<u16>().map_err(|_| "bad url: bad port")?)
        }
        _ => (authority, 80),
    };
    Ok(Url { scheme: scheme.to_ascii_lowercase(), host, port, path })
}

/// The scheme of an absolute URI or scheme-prefixed reference:
/// the text before the first ':', when it is a valid RFC 3986
/// scheme and the ':' comes before any '/', '?' or '#'.  A
/// relative reference has none: its first segment may not
/// contain a ':', so `a:b` is scheme `a`, while `./a:b`,
/// `a/b:c` and `?next=a:b` are relative.
fn scheme_prefix(text: &str) -> Option<&str> {
    let colon = text.find(':')?;
    if text[..colon].find(['/', '?', '#']).is_some() {
        return None;
    }
    let scheme = &text[..colon];
    if !scheme.is_empty()
        && scheme.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        Some(scheme)
    } else {
        None
    }
}

/// The HTTP request for `url`, as HTTP/1.0 with the host named, so a
/// fixture server and a real one answer the same way.
pub fn http_request(url: &Url) -> String {
    http_request_with_cookies(url, "")
}

/// As [`http_request`], with a Cookie header when `cookie_header`
/// is not empty.  The header value comes from the browser's jar,
/// whose writes share the validation below; it is checked again
/// here, at the boundary, and an invalid value is omitted whole
/// rather than copied into the request, so it cannot inject
/// further headers.
pub fn http_request_with_cookies(url: &Url, cookie_header: &str) -> String {
    let cookie = if cookie_header.is_empty() || !valid_cookie_header(cookie_header) {
        String::new()
    } else {
        format!("Cookie: {cookie_header}\r\n")
    };
    format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: ladybird-r9\r\n{cookie}\r\n",
        url.path, url.host
    )
}

/// Write all of `bytes` through `write`, looping over partial
/// writes, as a /net data file may accept only part of a write.
/// A zero write is an error, not a spin.
pub fn write_all_with(
    bytes: &[u8],
    mut write: impl FnMut(&[u8]) -> Result<usize, String>,
) -> Result<(), String> {
    let mut rest = bytes;
    while !rest.is_empty() {
        match write(rest)? {
            0 => return Err("write: zero write".into()),
            n if n > rest.len() => return Err("write: overlong write".into()),
            n => rest = &rest[n..],
        }
    }
    Ok(())
}

/// The one response budget: the largest HTTP response read into
/// memory, headers included.  The peer controls how much it sends
/// before closing, and the guest heap is small (and never freed),
/// so an uncapped read would let any server exhaust it.  The same
/// cap bounds a chunked body's decoded bytes and the sum of
/// bodies across a redirect chain, so neither chunks nor hops
/// grow memory past what a plain body obeys.  256 KiB is far over
/// the MVP fixture page; a larger reply fails the navigation
/// with an error instead of truncating silently.
pub const MAX_RESPONSE: usize = 256 * 1024;

/// Read through `read` until it reports EOF (zero), as an HTTP/1.0
/// response ends when the peer closes.  A response over
/// [`MAX_RESPONSE`] is an error, checked before each append so
/// many short reads cannot grow past the cap either.
pub fn read_to_end_with(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, String>,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match read(&mut buf)? {
            0 => return Ok(out),
            n if n > buf.len() => return Err("read: overlong read".into()),
            n => {
                if out.len().checked_add(n).is_none_or(|total| total > MAX_RESPONSE) {
                    return Err(format!("read: response over {MAX_RESPONSE} bytes"));
                }
                out.extend_from_slice(&buf[..n]);
            }
        }
    }
}

/// The deterministic MVP guest fixture: the page the guest smoke
/// fetches through /net/dns and /net/tcp from the in-guest
/// fixture servers (#115), writing FIXTURE_URL to a tab's url and
/// expecting FIXTURE_TEXT in its body.  On the host the Fixture
/// transport serves the same response.
pub const FIXTURE_URL: &str = "http://fixture.r9.test/";
pub const FIXTURE_RESPONSE: &[u8] = b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n\
    <html><head><title>Fixture</title></head>\
    <body><h1>r9 fixture</h1><p>Fetched through /net.</p></body></html>";
pub const FIXTURE_TEXT: &str = "r9 fixture\nFetched through /net.\n";

/// A response's status, body, Set-Cookie pairs and Location from
/// the raw bytes.  A `Transfer-Encoding: chunked` body is decoded
/// (chunk extensions and trailers ignored, but the trailer section
/// must terminate); a malformed chunk, a reply with no header end,
/// or a decoded body past [`MAX_RESPONSE`] is an error, not a page.
pub fn parse_response(raw: &[u8]) -> Result<Response, String> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("bad http response")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let raw_body = &raw[split + 4..];
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("bad http status")?;
    let mut set_cookies = Vec::new();
    let mut location = None;
    let mut chunked = false;
    for line in head.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name.eq_ignore_ascii_case("set-cookie") {
            // name=value only; attributes (Path, Expires, ...)
            // are not honoured yet, as the module docs say —
            // except Secure, which is honoured by refusal: this
            // engine is HTTP-only, so the cookie is dropped whole
            // rather than stripped and later sent over plaintext.
            if has_secure_attribute(value) {
                continue;
            }
            let pair = value.split(';').next().unwrap_or("").trim();
            if pair.contains('=') {
                set_cookies.push(pair.to_string());
            }
        } else if name.eq_ignore_ascii_case("location") {
            location = Some(value.to_string());
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.split(',').any(|t| t.trim().eq_ignore_ascii_case("chunked"))
        {
            chunked = true;
        }
    }
    let body = if chunked { decode_chunked(raw_body)? } else { raw_body.to_vec() };
    if body.len() > MAX_RESPONSE {
        return Err("http response too large".into());
    }
    Ok(Response { status, body, location, set_cookies })
}

/// Decode a chunked body: hex size lines (extensions after `;`
/// ignored), each chunk followed by CRLF, a zero chunk then
/// trailers to the end.  Anything malformed, or a decoded total
/// past [`MAX_RESPONSE`], is an error — the cap is checked as
/// chunks accumulate, before copying a chunk that breaks it.
fn decode_chunked(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = raw;
    loop {
        let eol = rest.windows(2).position(|w| w == b"\r\n").ok_or("bad chunked body")?;
        let size_text = String::from_utf8_lossy(&rest[..eol]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "bad chunk size")?;
        rest = &rest[eol + 2..];
        if size == 0 {
            // The trailer section must terminate: an immediate
            // CRLF (no trailers) or trailer lines ending in an
            // empty line.  A body cut off at `0\r\n` is
            // malformed, not a complete page.
            if rest.starts_with(b"\r\n") || rest.windows(4).any(|w| w == b"\r\n\r\n") {
                return Ok(out);
            }
            return Err("bad chunked body".into());
        }
        if size > MAX_RESPONSE - out.len() {
            return Err("http response too large".into());
        }
        if rest.len() < size + 2 || &rest[size..size + 2] != b"\r\n" {
            return Err("bad chunked body".into());
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

/// RFC 3986 section 5.2.4 dot-segment removal.  Only `.` and
/// `..` segments are folded; empty segments (consecutive
/// slashes) are meaningful path segments and are preserved, as
/// is a trailing slash left by a terminal `.` or `..`.
fn remove_dot_segments(path: &str) -> String {
    fn pop_last_segment(out: &mut String) {
        if let Some(i) = out.rfind('/') {
            out.truncate(i);
        }
    }
    let mut input = path;
    let mut out = String::new();
    while !input.is_empty() {
        if let Some(rest) = input.strip_prefix("../").or_else(|| input.strip_prefix("./")) {
            input = rest;
        } else if input.starts_with("/./") {
            input = &input[2..];
        } else if input == "/." {
            input = "/";
        } else if input.starts_with("/../") {
            input = &input[3..];
            pop_last_segment(&mut out);
        } else if input == "/.." {
            input = "/";
            pop_last_segment(&mut out);
        } else if input == "." || input == ".." {
            input = "";
        } else {
            // Move the first segment, including a leading slash,
            // up to but not including the next slash.  An empty
            // segment moves as a bare slash, so `//` survives.
            let start = usize::from(input.starts_with('/'));
            let end = input[start..].find('/').map_or(input.len(), |i| start + i);
            out.push_str(&input[..end]);
            input = &input[end..];
        }
    }
    out
}

/// Dot-segment removal on a `path[?query]` string: the query is
/// split off first and reattached verbatim, so dot segments and
/// empty segments inside query values are never rewritten.
fn normalize_path_query(path_query: &str) -> String {
    match path_query.split_once('?') {
        Some((path, query)) => format!("{}?{query}", remove_dot_segments(path)),
        None => remove_dot_segments(path_query),
    }
}

/// Dot-segment removal on the path of an authority URL given as
/// `prefix` (through `://`) plus `rest` (authority and beyond).
/// A URL with no path, or only a query, has nothing to fold and
/// is returned with its query untouched.
fn normalize_authority_url(prefix: &str, rest: &str) -> String {
    match rest.find(['/', '?']) {
        Some(i) if rest.as_bytes()[i] == b'/' => {
            format!("{prefix}{}{}", &rest[..i], normalize_path_query(&rest[i..]))
        }
        _ => format!("{prefix}{rest}"),
    }
}

/// Resolve a redirect `Location` against the URL that produced
/// it: absolute, scheme-relative (`//host/path`), absolute-path
/// (`/path`) and relative-path (`page`, `../page`) forms, with
/// any fragment dropped, as a fragment is never sent.  Every
/// form gets the same RFC 3986 dot-segment removal on its path
/// (empty segments preserved, query values untouched).  The
/// result is a URL string for the next fetch; parse_url judges it.
pub fn resolve_location(base: &Url, location: &str) -> String {
    let location = location.trim().split('#').next().unwrap_or("");
    // A scheme prefix at the very start makes the reference
    // absolute, with or without "//": about:tabs, mailto:...
    // and data:... are never merged as relative paths against
    // the base (which would fetch them from the base host and
    // bypass parse_url's about/unsupported-scheme refusal).
    // Authority forms get dot-segment removal; opaque forms
    // are returned as spelled for parse_url to judge.  A
    // relative reference may still contain "://" or a ':'
    // later, e.g. in a query value (/login?next=http://x/).
    if let Some(scheme) = scheme_prefix(location) {
        let after_scheme = &location[scheme.len() + 1..];
        if let Some(rest) = after_scheme.strip_prefix("//") {
            return normalize_authority_url(&location[..scheme.len() + 3], rest);
        }
        return location.to_string();
    }
    let authority =
        if base.port == 80 { base.host.clone() } else { format!("{}:{}", base.host, base.port) };
    if location.is_empty() {
        // An empty or fragment-only reference keeps the base
        // path and query exactly (RFC 3986 section 5.2.2).
        return format!("{}://{authority}{}", base.scheme, base.path);
    }
    if let Some(rest) = location.strip_prefix("//") {
        return normalize_authority_url(&format!("{}://", base.scheme), rest);
    }
    if location.starts_with('/') {
        return format!("{}://{authority}{}", base.scheme, normalize_path_query(location));
    }
    // Relative to the base path's directory, merged then folded
    // so ../ cannot walk above the root and empty segments in
    // either the base directory or the reference survive.
    let base_path = base.path.split(['?', '#']).next().unwrap_or("/");
    let (rel_path, query) = match location.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (location, None),
    };
    if rel_path.is_empty() {
        // A bare ?query keeps the base path.
        let mut out = format!("{}://{authority}{base_path}", base.scheme);
        if let Some(q) = query {
            out.push('?');
            out.push_str(q);
        }
        return out;
    }
    let dir = match base_path.rfind('/') {
        Some(i) => &base_path[..i + 1],
        None => "/",
    };
    let mut out = format!(
        "{}://{authority}{}",
        base.scheme,
        remove_dot_segments(&format!("{dir}{rel_path}"))
    );
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

/// The page title: the `<title>` element's text, or empty.
pub fn page_title(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let Some(start) = lower.find("<title>") else { return String::new() };
    let rest = &html[start + 7..];
    let end = lower[start + 7..].find("</title>").unwrap_or(rest.len());
    decode_entities(rest[..end].trim())
}

/// The page as text: tags dropped, script and style with them,
/// entities decoded, runs of blank lines folded.  The minimal
/// engine's rendering, until Ladybird's replaces it.
pub fn page_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    loop {
        let Some(lt) = rest.find('<') else {
            out.push_str(&decode_entities(rest));
            break;
        };
        out.push_str(&decode_entities(&rest[..lt]));
        let tag = &rest[lt..];
        let Some(gt) = tag.find('>') else { break };
        let name: String = tag[1..gt]
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        rest = &tag[gt + 1..];
        match name.as_str() {
            "script" | "style" | "title" if !tag.starts_with("</") => {
                let close = format!("</{name}>");
                let lower = rest.to_ascii_lowercase();
                match lower.find(&close) {
                    Some(i) => rest = &rest[i + close.len()..],
                    None => break,
                }
            }
            "p" | "br" | "div" | "li" | "h1" | "h2" | "h3" | "tr" => out.push('\n'),
            _ => {}
        }
    }
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

/// One tab: its history, where in it the tab stands, and the page
/// there, as acme's window holds its body.
struct Tab {
    id: u64,
    history: Vec<String>,
    at: usize,
    title: String,
    body: String,
    html: String,
    events: String,
}

impl Tab {
    fn new(id: u64) -> Tab {
        Tab {
            id,
            history: Vec::new(),
            at: 0,
            title: String::new(),
            body: String::new(),
            html: String::new(),
            events: format!("{id} new\n"),
        }
    }

    fn url(&self) -> &str {
        self.history.get(self.at).map_or("", String::as_str)
    }
}

/// A cookie name is an RFC 6265 token: ASCII alphanumerics and
/// `!#$%&'*+-.^_`|~`, nothing else — no separators, controls,
/// DEL, whitespace or non-ASCII bytes.
fn valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// A cookie value is RFC 6265 cookie-octets: printable ASCII
/// except space, `"`, `,`, `;` and `\\` — so no controls (NUL,
/// BEL, CR, LF included), DEL or non-ASCII bytes.  The empty
/// value is valid: it deletes, on both the local and the peer
/// path.
fn valid_cookie_value(value: &str) -> bool {
    value.bytes().all(|b| matches!(b, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e))
}

/// The one validation both cookie ingress paths share — a local
/// jar write and a received `Set-Cookie` — so neither can store
/// what the other refuses, and nothing invalid reaches the
/// outgoing Cookie header.
fn valid_cookie(name: &str, value: &str) -> bool {
    valid_cookie_name(name) && valid_cookie_value(value)
}

/// A whole Cookie header value, `name=value; name=value`, each
/// pair valid as above.  Checked again where the request is
/// built, at the boundary.
fn valid_cookie_header(header: &str) -> bool {
    header.split("; ").all(|pair| match pair.split_once('=') {
        Some((name, value)) => valid_cookie(name, value) && !value.is_empty(),
        None => false,
    })
}

/// Whether a `Set-Cookie` header value carries a `Secure`
/// attribute, in any case, with or without a value.  The first
/// `;`-separated part is the pair itself (a cookie value cannot
/// contain `;`), the rest are attributes.
fn has_secure_attribute(set_cookie: &str) -> bool {
    set_cookie.split(';').skip(1).any(|attr| {
        attr.trim().split('=').next().unwrap_or("").trim().eq_ignore_ascii_case("secure")
    })
}

/// The browser: its tabs and the transport pages are fetched
/// through.  One connection is served at a time, as r9's exportfs
/// serves one, so the state needs no lock.
pub struct Browser {
    transport: Box<dyn Transport>,
    tabs: Vec<Tab>,
    next_id: u64,
    /// The cookie jar: (host, name, value), in set order.
    cookies: Vec<(String, String, String)>,
    /// Bookmarks: (url, title), in added order.
    bookmarks: Vec<(String, String)>,
}

impl Browser {
    pub fn new(transport: Box<dyn Transport>) -> Browser {
        Browser {
            transport,
            tabs: Vec::new(),
            next_id: 1,
            cookies: Vec::new(),
            bookmarks: Vec::new(),
        }
    }

    fn tab(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// Create a tab and return its id, as opening acme's new file
    /// creates a window.
    fn new_tab(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab::new(id));
        id
    }

    /// The Cookie header for `host`: the jar's cookies for that
    /// exact host, in set order.  No domain matching yet.
    fn cookie_header(&self, host: &str) -> String {
        self.cookies
            .iter()
            .filter(|(h, name, value)| h == host && valid_cookie(name, value))
            .map(|(_, name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Store a response's Set-Cookie pairs for `host`, replacing
    /// same-name cookies; an empty value deletes, as a cookies
    /// file write does.  Malformed pairs are dropped, not fatal:
    /// a bad header must not fail the page load.
    fn store_cookies(&mut self, host: &str, pairs: &[String]) {
        for pair in pairs {
            // A Secure cookie is skipped whole, leaving any
            // existing cookie in place: this engine is HTTP-only
            // and must not strip the attribute and send the
            // cookie over plaintext.  parse_response drops these
            // too; this is the same refusal for pairs that reach
            // the jar by any other route.
            if has_secure_attribute(pair) {
                continue;
            }
            let pair = pair.split(';').next().unwrap_or("");
            let Some((name, value)) = pair.split_once('=') else { continue };
            let (name, value) = (name.trim(), value.trim());
            // The shared validation, as a local jar write gets: a
            // name that is not a token or a value with a control,
            // DEL, space, `;` or non-ASCII byte would otherwise be
            // copied verbatim into the next request's Cookie
            // header (an embedded CR survives line splitting), so
            // a malformed pair is dropped whole, leaving any
            // existing cookie in place.
            if !valid_cookie(name, value) {
                continue;
            }
            self.cookies.retain(|(h, n, _)| !(h == host && n == name));
            if !value.is_empty() {
                self.cookies.push((host.into(), name.into(), value.into()));
            }
        }
    }

    /// Fetch `url` through the transport with the jar's cookies
    /// for each hop's host, storing any Set-Cookie pairs back per
    /// hop — even on a redirect or non-2xx reply, as a browser
    /// does.  Redirects (301/302/303/307/308 with a Location) are
    /// followed up to [`MAX_REDIRECTS`] hops, resolving relative
    /// Locations; bodies across the chain count against
    /// [`MAX_RESPONSE`] together.  Returns the page and the final
    /// URL, which is where the tab stands.
    fn fetch_page(
        &mut self,
        parsed: &Url,
        url: &str,
    ) -> Result<(String, String, String, String), String> {
        let mut parsed = parsed.clone();
        let mut url = url.to_string();
        let mut total = 0usize;
        for hop in 0..=MAX_REDIRECTS {
            let header = self.cookie_header(&parsed.host);
            let response = self.transport.fetch(&url, &header)?;
            self.store_cookies(&parsed.host, &response.set_cookies);
            total += response.body.len();
            if total > MAX_RESPONSE {
                return Err("http response too large".into());
            }
            if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
                let Some(location) = &response.location else {
                    return Err(format!("http {} without location", response.status));
                };
                if hop == MAX_REDIRECTS {
                    return Err("too many redirects".into());
                }
                url = resolve_location(&parsed, location);
                parsed = parse_url(&url)?;
                if parsed.scheme == "about" {
                    return Err("redirect to about: refused".into());
                }
                continue;
            }
            if !(200..300).contains(&response.status) {
                return Err(format!("http {}", response.status));
            }
            let html = String::from_utf8_lossy(&response.body).into_owned();
            return Ok((page_title(&html), page_text(&html), html, url));
        }
        Err("too many redirects".into())
    }

    /// Navigate tab `id` to `url`, fetching the page.  A failed
    /// fetch leaves the tab where it was and the error is the
    /// write's, as a browser keeps the old page on a failed load.
    fn navigate(&mut self, id: u64, url: &str) -> Result<(), String> {
        let parsed = parse_url(url)?;
        let (title, body, html, final_url) = if parsed.scheme == "about" {
            let html = about_page(&parsed.path, &self.tabs, url.trim(), id);
            (format!("about:{}", parsed.path), page_text(&html), html, url.trim().to_string())
        } else {
            self.fetch_page(&parsed, url.trim())?
        };
        let tab = self.tab_mut(id).ok_or("no such tab")?;
        tab.history.truncate(tab.at + usize::from(!tab.history.is_empty()));
        tab.history.push(final_url.clone());
        tab.at = tab.history.len() - 1;
        tab.title = title;
        tab.body = body;
        tab.html = html;
        tab.events.push_str(&format!("{id} load {final_url}\n"));
        Ok(())
    }

    /// A write to `cookies`: `host name=value` sets or replaces,
    /// `host name=` deletes.  Anything else is an error, so a
    /// script learns its line was not a cookie.
    fn write_cookie(&mut self, text: &str) -> Result<(), String> {
        if text.trim().contains('\n') {
            return Err("bad cookie: one cookie per write".into());
        }
        let (host, rest) = text.trim().split_once(' ').ok_or("bad cookie: want host name=value")?;
        let (name, value) =
            rest.trim().split_once('=').ok_or("bad cookie: want host name=value")?;
        // The shared validation, as a received Set-Cookie gets:
        // the name must be a token and the value cookie-octets,
        // so a local write cannot store a control, DEL, `;` or
        // non-ASCII byte the peer path would refuse and then have
        // it copied into the outgoing Cookie header.  The host is
        // held to the same printable, separator-free shape, so it
        // cannot corrupt the jar's one-cookie-per-line reading.
        if host.is_empty()
            || !host.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b'='))
            || !valid_cookie(name, value)
        {
            return Err("bad cookie: want host name=value".into());
        }
        self.cookies.retain(|(h, n, _)| !(h == host && n == name));
        if !value.is_empty() {
            self.cookies.push((host.into(), name.into(), value.into()));
        }
        Ok(())
    }

    /// A write to `bookmarks`: `url title` adds or replaces by
    /// URL, `-url` removes.  The URL must parse, as a bookmark a
    /// tab cannot navigate to is a typo, not a bookmark.
    fn write_bookmark(&mut self, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.contains('\n') {
            return Err("bad bookmark: one bookmark per write".into());
        }
        if let Some(url) = text.strip_prefix('-') {
            let before = self.bookmarks.len();
            self.bookmarks.retain(|(u, _)| u != url.trim());
            if self.bookmarks.len() == before {
                return Err("no such bookmark".into());
            }
            return Ok(());
        }
        let (url, title) = match text.split_once(char::is_whitespace) {
            Some((u, t)) => (u, t.trim()),
            None => (text, ""),
        };
        parse_url(url)?;
        self.bookmarks.retain(|(u, _)| u != url);
        self.bookmarks.push((url.into(), title.into()));
        Ok(())
    }

    /// A ctl write: back, forward, reload, stop or close, as acme's
    /// ctl takes its verbs.  Stop has nothing in flight to stop —
    /// a fetch is synchronous in the MVP — and says so in the event
    /// log rather than pretending.
    fn ctl(&mut self, id: u64, verb: &str) -> Result<(), String> {
        match verb.trim() {
            "close" => {
                let pos = self.tabs.iter().position(|t| t.id == id).ok_or("no such tab")?;
                self.tabs.remove(pos);
                Ok(())
            }
            "stop" => {
                let tab = self.tab_mut(id).ok_or("no such tab")?;
                tab.events.push_str(&format!("{id} stop\n"));
                Ok(())
            }
            "back" | "forward" | "reload" => {
                let tab = self.tab(id).ok_or("no such tab")?;
                let to = match verb.trim() {
                    "back" => tab.at.checked_sub(1).ok_or("no back")?,
                    "forward" => {
                        if tab.at + 1 >= tab.history.len() {
                            return Err("no forward".into());
                        }
                        tab.at + 1
                    }
                    _ => {
                        if tab.history.is_empty() {
                            return Err("nothing to reload".into());
                        }
                        tab.at
                    }
                };
                let url = tab.history[to].clone();
                // Fetch first, move only on success, as navigate does.
                let parsed = parse_url(&url)?;
                let (title, body, html, final_url) = if parsed.scheme == "about" {
                    let html = about_page(&parsed.path, &self.tabs, url.trim(), id);
                    (format!("about:{}", parsed.path), page_text(&html), html, url.clone())
                } else {
                    self.fetch_page(&parsed, &url)?
                };
                let tab = self.tab_mut(id).ok_or("no such tab")?;
                tab.at = to;
                tab.history[to] = final_url.clone();
                tab.title = title;
                tab.body = body;
                tab.html = html;
                tab.events.push_str(&format!("{id} load {final_url}\n"));
                Ok(())
            }
            other => Err(format!("bad ctl verb: {other}")),
        }
    }
}

/// An about: page, served locally: about:tabs lists the open tabs,
/// anything else is about:blank's empty page.
fn about_page(name: &str, tabs: &[Tab], current: &str, current_id: u64) -> String {
    match name {
        "tabs" => {
            let mut html =
                String::from("<html><head><title>tabs</title></head><body><h1>tabs</h1>");
            for tab in tabs {
                let shown = if tab.id == current_id { current } else { tab.url() };
                html.push_str(&format!("<p>{} {}</p>", tab.id, shown));
            }
            html.push_str("</body></html>");
            html
        }
        _ => "<html><head><title>about:blank</title></head><body></body></html>".into(),
    }
}

/// Where a fid stands in the tree.
#[derive(Clone, Copy, PartialEq)]
enum Node {
    Root,
    New,
    Tabs,
    Cookies,
    Bookmarks,
    Tab(u64),
    File(u64, &'static str),
}

const TAB_FILES: [&str; 7] = ["url", "title", "body", "html", "ctl", "event", "history"];

impl Node {
    fn qid(&self) -> p9::Qid {
        let (ty, path) = match self {
            Node::Root => (p9::P9_QTDIR, 0),
            Node::New => (p9::P9_QTFILE, 1),
            Node::Tabs => (p9::P9_QTDIR, 2),
            Node::Cookies => (p9::P9_QTFILE, 3),
            Node::Bookmarks => (p9::P9_QTFILE, 4),
            Node::Tab(id) => (p9::P9_QTDIR, 0x100 + id * 16),
            Node::File(id, name) => {
                let i = TAB_FILES.iter().position(|f| f == name).unwrap_or(0) as u64;
                (p9::P9_QTFILE, 0x100 + id * 16 + 1 + i)
            }
        };
        p9::Qid { ty, version: 0, path }
    }

    fn name(&self) -> String {
        match self {
            Node::Root => "/".into(),
            Node::New => "new".into(),
            Node::Tabs => "tabs".into(),
            Node::Cookies => "cookies".into(),
            Node::Bookmarks => "bookmarks".into(),
            Node::Tab(id) => format!("{id}"),
            Node::File(_, name) => name.to_string(),
        }
    }

    fn mode(&self) -> u32 {
        match self {
            Node::Root | Node::Tabs | Node::Tab(_) => p9::P9_DMDIR | 0o555,
            Node::New => 0o444,
            Node::Cookies | Node::Bookmarks => 0o644,
            Node::File(_, "url" | "ctl") => 0o644,
            Node::File(..) => 0o444,
        }
    }
}

/// One served connection: the browser, the negotiated message size,
/// and the fids, as exportfs's Fid table is.  A fid opened on `new`
/// remembers the tab it created, so reading it gives that id.
/// One fid: its number, where it stands, its open access and the
/// tab its open created, if it stands on `new`.  The access is
/// the Topen mode's OREAD/OWRITE/ORDWR, retained so a Tread on a
/// write-only fid and a Twrite on a read-only one are refused
/// rather than served; `None` is a fid not yet opened.
type Fid = (u32, Node, Option<u8>, Option<u64>);

pub struct Server {
    browser: Browser,
    msize: u32,
    fids: Vec<Fid>,
}

impl Server {
    pub fn new(browser: Browser) -> Server {
        Server { browser, msize: MAXRPC as u32, fids: Vec::new() }
    }

    fn fid(&self, fid: u32) -> Result<&Fid, String> {
        self.fids.iter().find(|(f, ..)| *f == fid).ok_or_else(|| "Bad fid".into())
    }

    fn stat_of(&self, node: Node) -> p9::Stat {
        let length = self.content(node, None).map_or(0, |c| c.len() as u64);
        p9::Stat {
            ty: 'L' as u16,
            dev: 0,
            qid: node.qid(),
            mode: node.mode(),
            atime: 0,
            mtime: 0,
            length,
            name: node.name(),
            uid: "ladybird".into(),
            gid: "ladybird".into(),
            muid: "ladybird".into(),
        }
    }

    /// A file's bytes, or a directory's stat records.  `new` reads
    /// as the id of the tab its open created.
    fn content(&self, node: Node, created: Option<u64>) -> Option<Vec<u8>> {
        match node {
            Node::Root => {
                Some(self.dir_bytes(&[Node::New, Node::Tabs, Node::Cookies, Node::Bookmarks]))
            }
            Node::Tabs => {
                let nodes: Vec<Node> = self.browser.tabs.iter().map(|t| Node::Tab(t.id)).collect();
                Some(self.dir_bytes(&nodes))
            }
            Node::Tab(id) => {
                self.browser.tab(id)?;
                let nodes: Vec<Node> = TAB_FILES.iter().map(|f| Node::File(id, f)).collect();
                Some(self.dir_bytes(&nodes))
            }
            Node::New => Some(format!("{}\n", created.unwrap_or(0)).into_bytes()),
            Node::Cookies => Some(
                self.browser
                    .cookies
                    .iter()
                    .map(|(h, n, v)| format!("{h} {n}={v}\n"))
                    .collect::<String>()
                    .into_bytes(),
            ),
            Node::Bookmarks => Some(
                self.browser
                    .bookmarks
                    .iter()
                    .map(
                        |(u, t)| {
                            if t.is_empty() { format!("{u}\n") } else { format!("{u} {t}\n") }
                        },
                    )
                    .collect::<String>()
                    .into_bytes(),
            ),
            Node::File(id, name) => {
                let tab = self.browser.tab(id)?;
                let text = match name {
                    "url" => format!("{}\n", tab.url()),
                    "title" => format!("{}\n", tab.title),
                    "body" => tab.body.clone(),
                    "html" => tab.html.clone(),
                    "event" => tab.events.clone(),
                    "history" => tab
                        .history
                        .iter()
                        .enumerate()
                        .map(
                            |(i, u)| {
                                if i == tab.at { format!("* {u}\n") } else { format!("  {u}\n") }
                            },
                        )
                        .collect(),
                    _ => String::new(),
                };
                Some(text.into_bytes())
            }
        }
    }

    fn dir_bytes(&self, nodes: &[Node]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for node in nodes {
            let stat = self.stat_of(*node);
            let mut buf = alloc::vec![0u8; stat.byte_size() as usize];
            let mut out: &mut [u8] = &mut buf;
            if stat.encode(&mut out).is_ok() {
                bytes.extend_from_slice(&buf);
            }
        }
        bytes
    }

    /// One step of a walk from `node` by `elem`, or the error a
    /// short walk reports.
    fn step(&self, node: Node, elem: &str) -> Result<Node, String> {
        match (node, elem) {
            (_, "..") => Ok(match node {
                Node::File(id, _) => Node::Tab(id),
                Node::Tab(_) => Node::Tabs,
                _ => Node::Root,
            }),
            (Node::Root, "new") => Ok(Node::New),
            (Node::Root, "tabs") => Ok(Node::Tabs),
            (Node::Root, "cookies") => Ok(Node::Cookies),
            (Node::Root, "bookmarks") => Ok(Node::Bookmarks),
            (Node::Tabs, id) => {
                let id: u64 = id.parse().map_err(|_| "file does not exist".to_string())?;
                self.browser.tab(id).map(|_| Node::Tab(id)).ok_or("file does not exist".into())
            }
            (Node::Tab(id), name) => TAB_FILES
                .iter()
                .find(|f| **f == name)
                .map(|f| Node::File(id, f))
                .ok_or("file does not exist".into()),
            _ => Err("file does not exist".into()),
        }
    }

    /// Dispatch one T-message, as exportfs's fcalls table does.
    pub fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage {
        match msg {
            p9::Tmessage::Version { msize, version } => {
                if version != p9::VERSION_9P2000 {
                    return err("Bad 9P2000 version");
                }
                if msize < IOHDRSZ {
                    return err("bad msize");
                }
                self.msize = msize.min(MAXRPC as u32);
                p9::Rmessage::Version { msize: self.msize, version: p9::VERSION_9P2000.into() }
            }
            p9::Tmessage::Auth { .. } => err("ladybird: authentication not required"),
            p9::Tmessage::Flush { .. } => p9::Rmessage::Flush,
            p9::Tmessage::Attach { fid, .. } => {
                if self.fid(fid).is_ok() {
                    return err("Fid already in use");
                }
                self.fids.push((fid, Node::Root, None, None));
                p9::Rmessage::Attach { qid: Node::Root.qid() }
            }
            p9::Tmessage::Walk { fid, newfid, wname } => self.walk(fid, newfid, &wname),
            p9::Tmessage::Open { fid, mode } => self.open(fid, mode),
            p9::Tmessage::Create { .. } => err("not supported"),
            p9::Tmessage::Read { fid, offset, count } => self.read(fid, offset, count),
            p9::Tmessage::Write { fid, offset: _, data } => self.write(fid, &data),
            p9::Tmessage::Clunk { fid } => match self.fids.iter().position(|(f, ..)| *f == fid) {
                Some(pos) => {
                    self.fids.remove(pos);
                    p9::Rmessage::Clunk
                }
                None => err("Bad fid"),
            },
            p9::Tmessage::Remove { fid } => self.remove(fid),
            p9::Tmessage::Stat { fid } => match self.fid(fid) {
                Ok((_, node, _, _)) => p9::Rmessage::Stat { stat: self.stat_of(*node) },
                Err(e) => err(&e),
            },
            p9::Tmessage::Wstat { .. } => err("not supported"),
        }
    }

    fn walk(&mut self, fid: u32, newfid: u32, wname: &[String]) -> p9::Rmessage {
        let Ok((_, mut node, _, _)) = self.fid(fid).copied() else {
            return err("Bad fid");
        };
        if newfid != fid && self.fid(newfid).is_ok() {
            return err("Fid already in use");
        }
        let mut qids = Vec::new();
        let mut walk_err = None;
        for elem in wname.iter().take(16) {
            match self.step(node, elem) {
                Ok(next) => {
                    node = next;
                    qids.push(node.qid());
                }
                Err(e) => {
                    walk_err = Some(e);
                    break;
                }
            }
        }
        if wname.len() > 16 && walk_err.is_none() {
            walk_err = Some("Too many path elements".into());
        }
        if qids.is_empty() && !wname.is_empty() {
            return err(&walk_err.unwrap_or_else(|| "file does not exist".into()));
        }
        if walk_err.is_none() {
            if newfid == fid {
                if let Some(slot) = self.fids.iter_mut().find(|(f, ..)| *f == fid) {
                    slot.1 = node;
                    slot.2 = None;
                    slot.3 = None;
                }
            } else {
                self.fids.push((newfid, node, None, None));
            }
        }
        p9::Rmessage::Walk { qid: qids }
    }

    fn open(&mut self, fid: u32, mode: u8) -> p9::Rmessage {
        let Ok((_, node, access, _)) = self.fid(fid).copied() else {
            return err("Bad fid");
        };
        if access.is_some() {
            return err("Fid already opened");
        }
        let access = mode & 3;
        // OEXEC is not an access this tree serves, as ndbdns's
        // server refuses it too; the fid keeps the access it was
        // opened with, below.
        if access == p9::P9_OEXEC {
            return err("permission denied");
        }
        let writable =
            matches!(node, Node::File(_, "url" | "ctl") | Node::Cookies | Node::Bookmarks);
        if access != p9::P9_OREAD && !writable {
            return err("permission denied");
        }
        if node.qid().ty & p9::P9_QTDIR != 0 && access != p9::P9_OREAD {
            return err("is a directory");
        }
        // Opening new creates the tab, as acme's does; the fid
        // remembers it so a read gives its id.
        let created = if node == Node::New { Some(self.browser.new_tab()) } else { None };
        if let Some(slot) = self.fids.iter_mut().find(|(f, ..)| *f == fid) {
            slot.2 = Some(access);
            slot.3 = created;
        }
        p9::Rmessage::Open { qid: node.qid(), iounit: self.msize - IOHDRSZ }
    }

    fn read(&mut self, fid: u32, offset: u64, count: u32) -> p9::Rmessage {
        let Ok((_, node, access, created)) = self.fid(fid).copied() else {
            return err("Bad fid");
        };
        // OREAD or ORDWR only: a write-only fid is not readable,
        // however the client got it opened.
        if !matches!(access, Some(p9::P9_OREAD | p9::P9_ORDWR)) {
            return err(if access.is_none() { "fid not open" } else { "fid not readable" });
        }
        let Some(content) = self.content(node, created) else {
            return err("file does not exist");
        };
        let start = (offset as usize).min(content.len());
        let end = (start + count.min(self.msize - IOHDRSZ) as usize).min(content.len());
        p9::Rmessage::Read { data: Data(content[start..end].to_vec()) }
    }

    fn write(&mut self, fid: u32, data: &Data) -> p9::Rmessage {
        let Ok((_, node, access, _)) = self.fid(fid).copied() else {
            return err("Bad fid");
        };
        // OWRITE or ORDWR only: a read-only fid is not writable,
        // however the client got it opened.
        if !matches!(access, Some(p9::P9_OWRITE | p9::P9_ORDWR)) {
            return err(if access.is_none() { "fid not open" } else { "fid not writable" });
        }
        let text = String::from_utf8_lossy(&data.0).into_owned();
        let result = match node {
            Node::File(id, "url") => self.browser.navigate(id, &text),
            Node::File(id, "ctl") => self.browser.ctl(id, &text),
            Node::Cookies => self.browser.write_cookie(&text),
            Node::Bookmarks => self.browser.write_bookmark(&text),
            _ => Err("permission denied".into()),
        };
        match result {
            Ok(()) => p9::Rmessage::Write { count: data.0.len() as u32 },
            Err(e) => err(&e),
        }
    }

    fn remove(&mut self, fid: u32) -> p9::Rmessage {
        let Ok((_, node, _, _)) = self.fid(fid).copied() else {
            return err("Bad fid");
        };
        // Removing a tab's directory closes the tab, as removing an
        // acme window's does.
        let Node::Tab(id) = node else {
            return err("not supported");
        };
        match self.browser.ctl(id, "close") {
            Ok(()) => {
                if let Some(pos) = self.fids.iter().position(|(f, ..)| *f == fid) {
                    self.fids.remove(pos);
                }
                p9::Rmessage::Remove
            }
            Err(e) => err(&e),
        }
    }
}

fn err(e: &str) -> p9::Rmessage {
    p9::Rmessage::Error { ename: e.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixture transport: one page, by URL, from memory.  This is
    /// the stub the MVP tests run against until Dot's /net and DNS
    /// land; the tab interface above it is the real one.
    struct Fixture;

    impl Transport for Fixture {
        fn fetch(&mut self, url: &str, _cookie_header: &str) -> Result<Response, String> {
            match url {
                FIXTURE_URL => parse_response(FIXTURE_RESPONSE),
                "http://example.test/" => Ok(Response {
                    status: 200,
                    body: b"<html><head><title>Hello &amp; welcome</title>\
                            <style>p{}</style></head><body><h1>Hello</h1>\
                            <p>First page.</p><script>var x=1;</script></body></html>"
                        .to_vec(),
                    set_cookies: Vec::new(),
                    location: None,
                }),
                "http://example.test/two" => Ok(Response {
                    status: 200,
                    body: b"<title>Two</title><p>Second page.</p>".to_vec(),
                    set_cookies: Vec::new(),
                    location: None,
                }),
                _ => Err("dial: no such host".into()),
            }
        }
    }

    /// A recording fixture: notes the Cookie header each fetch
    /// carried, and answers with Set-Cookie pairs to store.
    struct CookieFixture {
        seen: alloc::rc::Rc<core::cell::RefCell<Vec<(String, String)>>>,
    }

    impl Transport for CookieFixture {
        fn fetch(&mut self, url: &str, cookie_header: &str) -> Result<Response, String> {
            self.seen.borrow_mut().push((url.into(), cookie_header.into()));
            let set_cookies = match url {
                "http://example.test/" => {
                    alloc::vec!["session=abc; Path=/; HttpOnly".into(), "theme=dark".into()]
                }
                "http://other.test/" => alloc::vec!["session=zzz".into()],
                _ => Vec::new(),
            };
            Ok(Response {
                status: 200,
                body: b"<title>P</title><p>page</p>".to_vec(),
                location: None,
                set_cookies,
            })
        }
    }

    fn server() -> Server {
        let mut s = Server::new(Browser::new(Box::new(Fixture)));
        assert!(matches!(
            s.dispatch(p9::Tmessage::Version { msize: MAXRPC as u32, version: "9P2000".into() }),
            p9::Rmessage::Version { .. }
        ));
        assert!(matches!(
            s.dispatch(p9::Tmessage::Attach {
                fid: 0,
                afid: p9::NOFID,
                uname: "eve".into(),
                aname: "".into(),
            }),
            p9::Rmessage::Attach { .. }
        ));
        s
    }

    fn walk(s: &mut Server, newfid: u32, names: &[&str]) -> p9::Rmessage {
        s.dispatch(p9::Tmessage::Walk {
            fid: 0,
            newfid,
            wname: names.iter().map(|n| n.to_string()).collect(),
        })
    }

    fn read(s: &mut Server, fid: u32) -> String {
        match s.dispatch(p9::Tmessage::Read { fid, offset: 0, count: 8192 }) {
            p9::Rmessage::Read { data } => String::from_utf8_lossy(&data.0).into_owned(),
            other => panic!("not a read: {other:?}"),
        }
    }

    fn write(s: &mut Server, fid: u32, text: &str) -> p9::Rmessage {
        s.dispatch(p9::Tmessage::Write { fid, offset: 0, data: Data(text.as_bytes().to_vec()) })
    }

    fn open(s: &mut Server, fid: u32, mode: u8) {
        assert!(
            matches!(s.dispatch(p9::Tmessage::Open { fid, mode }), p9::Rmessage::Open { .. }),
            "open fid {fid}"
        );
    }

    #[test]
    fn new_creates_a_tab_and_url_navigates() {
        let mut s = server();
        walk(&mut s, 1, &["new"]);
        open(&mut s, 1, 0);
        assert_eq!(read(&mut s, 1), "1\n", "opening new creates tab 1");
        walk(&mut s, 2, &["tabs", "1", "url"]);
        open(&mut s, 2, 2);
        assert!(matches!(write(&mut s, 2, "http://example.test/\n"), p9::Rmessage::Write { .. }));
        assert_eq!(read(&mut s, 2), "http://example.test/\n");
        walk(&mut s, 3, &["tabs", "1", "title"]);
        open(&mut s, 3, 0);
        assert_eq!(read(&mut s, 3), "Hello & welcome\n");
        walk(&mut s, 4, &["tabs", "1", "body"]);
        open(&mut s, 4, 0);
        assert_eq!(read(&mut s, 4), "Hello\nFirst page.\n", "script and style dropped");
        walk(&mut s, 5, &["tabs", "1", "event"]);
        open(&mut s, 5, 0);
        assert_eq!(read(&mut s, 5), "1 new\n1 load http://example.test/\n");
    }

    #[test]
    fn ctl_back_forward_reload_close() {
        let mut s = server();
        walk(&mut s, 1, &["new"]);
        open(&mut s, 1, 0);
        walk(&mut s, 2, &["tabs", "1", "url"]);
        open(&mut s, 2, 2);
        write(&mut s, 2, "http://example.test/");
        write(&mut s, 2, "http://example.test/two");
        walk(&mut s, 3, &["tabs", "1", "ctl"]);
        open(&mut s, 3, 1);
        assert!(matches!(write(&mut s, 3, "back"), p9::Rmessage::Write { .. }));
        assert_eq!(read(&mut s, 2), "http://example.test/\n");
        assert!(matches!(write(&mut s, 3, "forward"), p9::Rmessage::Write { .. }));
        assert_eq!(read(&mut s, 2), "http://example.test/two\n");
        assert!(matches!(write(&mut s, 3, "reload"), p9::Rmessage::Write { .. }));
        assert!(matches!(write(&mut s, 3, "stop"), p9::Rmessage::Write { .. }));
        assert!(matches!(write(&mut s, 3, "dance"), p9::Rmessage::Error { .. }));
        assert!(matches!(write(&mut s, 3, "close"), p9::Rmessage::Write { .. }));
        // A walk to the closed tab is a short walk: tabs walks, 1
        // does not, as a 9P walk reports it.
        let p9::Rmessage::Walk { qid } = walk(&mut s, 4, &["tabs", "1"]) else {
            panic!("a short walk");
        };
        assert_eq!(qid.len(), 1, "the closed tab is gone");
    }

    #[test]
    fn failed_navigation_keeps_the_page() {
        let mut s = server();
        walk(&mut s, 1, &["new"]);
        open(&mut s, 1, 0);
        walk(&mut s, 2, &["tabs", "1", "url"]);
        open(&mut s, 2, 2);
        write(&mut s, 2, "http://example.test/");
        let reply = write(&mut s, 2, "http://nowhere.test/");
        assert_eq!(
            reply,
            p9::Rmessage::Error { ename: "dial: no such host".into() },
            "the transport's error is the write's"
        );
        assert_eq!(read(&mut s, 2), "http://example.test/\n", "still on the old page");
        let reply = write(&mut s, 2, "https://example.test/");
        assert_eq!(reply, p9::Rmessage::Error { ename: "https: no TLS yet".into() });
    }

    #[test]
    fn about_tabs_is_served_locally() {
        let mut s = server();
        walk(&mut s, 1, &["new"]);
        open(&mut s, 1, 0);
        walk(&mut s, 2, &["tabs", "1", "url"]);
        open(&mut s, 2, 2);
        assert!(matches!(write(&mut s, 2, "about:tabs"), p9::Rmessage::Write { .. }));
        walk(&mut s, 3, &["tabs", "1", "body"]);
        open(&mut s, 3, 0);
        assert_eq!(read(&mut s, 3), "tabs\n1 about:tabs\n");
    }

    #[test]
    fn directories_list_stat_records() {
        let mut s = server();
        walk(&mut s, 1, &["new"]);
        open(&mut s, 1, 0);
        walk(&mut s, 2, &[]);
        open(&mut s, 2, 0);
        let root = read(&mut s, 2);
        assert!(
            root.contains("new")
                && root.contains("tabs")
                && root.contains("cookies")
                && root.contains("bookmarks"),
            "root lists the tree"
        );
        walk(&mut s, 3, &["tabs"]);
        open(&mut s, 3, 0);
        assert!(read(&mut s, 3).contains('1'), "tabs lists tab 1");
        walk(&mut s, 4, &["tabs", "1"]);
        open(&mut s, 4, 0);
        let tab = read(&mut s, 4);
        for name in TAB_FILES {
            assert!(tab.contains(name), "tab lists {name}");
        }
    }

    #[test]
    fn history_marks_where_the_tab_stands() {
        let mut s = server();
        walk(&mut s, 1, &["new"]);
        open(&mut s, 1, 0);
        walk(&mut s, 2, &["tabs", "1", "url"]);
        open(&mut s, 2, 2);
        walk(&mut s, 3, &["tabs", "1", "history"]);
        open(&mut s, 3, 0);
        assert_eq!(read(&mut s, 3), "", "no history before navigating");
        write(&mut s, 2, "http://example.test/");
        write(&mut s, 2, "http://example.test/two");
        assert_eq!(read(&mut s, 3), "  http://example.test/\n* http://example.test/two\n");
        walk(&mut s, 4, &["tabs", "1", "ctl"]);
        open(&mut s, 4, 1);
        write(&mut s, 4, "back");
        assert_eq!(read(&mut s, 3), "* http://example.test/\n  http://example.test/two\n");
    }

    #[test]
    fn cookies_set_replace_delete() {
        let mut s = server();
        walk(&mut s, 1, &["cookies"]);
        open(&mut s, 1, 2);
        assert_eq!(read(&mut s, 1), "");
        assert!(matches!(write(&mut s, 1, "example.test session=abc"), p9::Rmessage::Write { .. }));
        assert!(matches!(write(&mut s, 1, "example.test theme=dark"), p9::Rmessage::Write { .. }));
        assert_eq!(read(&mut s, 1), "example.test session=abc\nexample.test theme=dark\n");
        write(&mut s, 1, "example.test session=xyz");
        assert_eq!(
            read(&mut s, 1),
            "example.test theme=dark\nexample.test session=xyz\n",
            "replace moves to the end"
        );
        write(&mut s, 1, "example.test session=");
        assert_eq!(read(&mut s, 1), "example.test theme=dark\n", "empty value deletes");
        assert!(matches!(write(&mut s, 1, "nonsense"), p9::Rmessage::Error { .. }));
        assert!(
            matches!(
                write(&mut s, 1, "example.test a=1\nexample.test b=2\n"),
                p9::Rmessage::Error { .. }
            ),
            "embedded newlines rejected, not stored in the value"
        );
    }

    #[test]
    fn bookmarks_add_replace_remove() {
        let mut s = server();
        walk(&mut s, 1, &["bookmarks"]);
        open(&mut s, 1, 2);
        assert!(matches!(
            write(&mut s, 1, "http://example.test/ Hello page"),
            p9::Rmessage::Write { .. }
        ));
        assert!(matches!(write(&mut s, 1, "about:tabs"), p9::Rmessage::Write { .. }));
        assert_eq!(read(&mut s, 1), "http://example.test/ Hello page\nabout:tabs\n");
        write(&mut s, 1, "http://example.test/ Renamed");
        assert_eq!(read(&mut s, 1), "about:tabs\nhttp://example.test/ Renamed\n");
        write(&mut s, 1, "-about:tabs");
        assert_eq!(read(&mut s, 1), "http://example.test/ Renamed\n");
        assert!(
            matches!(write(&mut s, 1, "-about:tabs"), p9::Rmessage::Error { .. }),
            "removing twice errors"
        );
        assert!(matches!(write(&mut s, 1, "not-a-url Title"), p9::Rmessage::Error { .. }));
        assert!(
            matches!(
                write(&mut s, 1, "about:tabs One\nabout:blank Two\n"),
                p9::Rmessage::Error { .. }
            ),
            "embedded newlines rejected, not stored in the title"
        );
    }

    #[test]
    fn url_and_http_parsing() {
        let url = parse_url("http://example.test:8080/a?b=c").expect("a url");
        assert_eq!(url.host, "example.test");
        assert_eq!(url.port, 8080);
        assert_eq!(url.path, "/a?b=c");
        assert!(http_request(&url).starts_with("GET /a?b=c HTTP/1.0\r\nHost: example.test\r\n"));
        let response = parse_response(b"HTTP/1.0 404 Not Found\r\n\r\nnope").expect("a response");
        assert_eq!(response.status, 404);
        assert_eq!(response.body, b"nope");
        assert!(parse_url("example.test").is_err(), "no scheme");
        assert_eq!(page_title("<TITLE>x</TITLE>"), "x");
    }

    #[test]
    fn query_only_authority_url() {
        // '?' terminates the authority: http://host?x=1 has host
        // "host" and request path "/?x=1", with or without a
        // port — not a hostname containing the query, and not a
        // bad-port error when a port is present.
        for (text, host, port) in [
            ("http://other.test?x=1", "other.test", 80),
            ("http://other.test:8080?x=1", "other.test", 8080),
        ] {
            let url = parse_url(text).expect("query-only authority");
            assert_eq!(url.host, host, "{text}");
            assert_eq!(url.port, port, "{text}");
            assert_eq!(url.path, "/?x=1", "{text}");
            assert!(
                http_request(&url).starts_with("GET /?x=1 HTTP/1.0\r\nHost: other.test\r\n"),
                "{text}"
            );
        }
        assert!(parse_url("http://?x=1").is_err(), "still no host");
        // Both Location forms that can carry a query-only
        // authority — absolute and scheme-relative, each with
        // and without a port — resolve to a URL parse_url reads
        // the same way.
        let base = parse_url("http://example.test/a/b/page").expect("base");
        for (location, port) in [
            ("http://other.test?x=1", 80),
            ("http://other.test:8080?x=1", 8080),
            ("//other.test?x=1", 80),
            ("//other.test:8080?x=1", 8080),
        ] {
            let resolved = resolve_location(&base, location);
            let url = parse_url(&resolved).expect("resolved query-only authority");
            assert_eq!(url.host, "other.test", "{location} -> {resolved}");
            assert_eq!(url.port, port, "{location} -> {resolved}");
            assert_eq!(url.path, "/?x=1", "{location} -> {resolved}");
        }
    }
    #[test]
    fn url_rejects_controls_and_whitespace() {
        // The authority lands in the Host header and the path in
        // the request line, verbatim: CR, LF or a space in either
        // is header/request injection, rejected before dialing.
        for bad in [
            "http://fixture.r9.test/a\r\nX-Test: injected",
            "http://fixture.r9.test/a\nX-Test: injected",
            "http://fixture.r9.test/a b",
            "http://fixture.r9.test/a\tb",
            "http://fix ture.r9.test/",
            "http://fixture.r9.test\r\nX-Test: injected/",
            "http://fixture.r9.test:80\r/",
            "http://fixture.r9.test/\u{7f}",
            "http://fixture.r9.test/\u{1}",
            "about:ta bs",
        ] {
            assert!(parse_url(bad).is_err(), "rejected: {bad:?}");
        }
        // Trailing whitespace is the echo that wrote the url file,
        // trimmed as before; percent-encoded bytes are not decoded.
        assert!(parse_url("http://fixture.r9.test/\n").is_ok());
        let url = parse_url("http://fixture.r9.test/a%20b%0d%0a").expect("encoded bytes");
        assert_eq!(url.path, "/a%20b%0d%0a");
    }

    #[test]
    fn read_to_end_caps_the_response() {
        // Exactly the cap, in short reads, is a page; one byte
        // over, however the reads are split, is an error rather
        // than growth until the guest heap runs out.
        let mut sent = 0;
        let raw = read_to_end_with(|buf| {
            if sent >= MAX_RESPONSE {
                return Ok(0);
            }
            let n = 7.min(buf.len()).min(MAX_RESPONSE - sent);
            buf[..n].fill(b'x');
            sent += n;
            Ok(n)
        })
        .expect("a response at the cap");
        assert_eq!(raw.len(), MAX_RESPONSE);
        let mut reads = 0;
        let err = read_to_end_with(|buf| {
            reads += 1;
            buf[..7].fill(b'x');
            Ok(7)
        })
        .expect_err("a response over the cap");
        assert_eq!(err, format!("read: response over {MAX_RESPONSE} bytes"));
        assert!(reads > MAX_RESPONSE / 7, "many short reads hit the cap: {reads}");
    }

    #[test]
    fn partial_writes_and_reads_loop() {
        // A data file accepting three bytes at a time still gets
        // the whole request; a zero write errors instead of spinning.
        let mut sent = Vec::new();
        write_all_with(b"GET / HTTP/1.0\r\n\r\n", |bytes| {
            let n = bytes.len().min(3);
            sent.extend_from_slice(&bytes[..n]);
            Ok(n)
        })
        .expect("write all");
        assert_eq!(sent, b"GET / HTTP/1.0\r\n\r\n");
        assert!(write_all_with(b"x", |_| Ok(0)).is_err());
        let mut chunks: &[&[u8]] = &[b"HTTP/1.0 200 OK\r\n\r\n", b"bo", b"dy"];
        let raw = read_to_end_with(|buf| {
            let Some((first, rest)) = chunks.split_first() else {
                return Ok(0);
            };
            chunks = rest;
            buf[..first.len()].copy_from_slice(first);
            Ok(first.len())
        })
        .expect("read to end");
        assert_eq!(parse_response(&raw).expect("a response").body, b"body");
    }

    #[test]
    fn fixture_page_is_the_guest_smoke_page() {
        // The page the guest smoke will fetch by name once /net and
        // DNS land in the guest; here the fixture transport serves
        // it, so the expected body text is pinned either way.
        let mut fixture = Fixture;
        let response = fixture.fetch(FIXTURE_URL, "").expect("the fixture page");
        assert_eq!(response.status, 200);
        assert_eq!(page_text(&String::from_utf8_lossy(&response.body)), FIXTURE_TEXT);
    }

    #[test]
    fn cookies_sent_and_stored_on_fetch() {
        let seen = alloc::rc::Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut b = Browser::new(Box::new(CookieFixture { seen: seen.clone() }));
        let id = b.new_tab();
        // First fetch: empty jar, no Cookie header; the reply's
        // Set-Cookie pairs land in the jar, attributes stripped.
        b.navigate(id, "http://example.test/").expect("navigate");
        assert_eq!(seen.borrow()[0], ("http://example.test/".into(), String::new()));
        assert_eq!(b.cookie_header("example.test"), "session=abc; theme=dark");
        // Second fetch to the same host sends them; another host
        // gets none of example.test's and stores its own.
        b.navigate(id, "http://example.test/two").expect("navigate");
        assert_eq!(seen.borrow()[1].1, "session=abc; theme=dark");
        b.navigate(id, "http://other.test/").expect("navigate");
        assert_eq!(seen.borrow()[2].1, "", "exact host match only");
        assert_eq!(b.cookie_header("other.test"), "session=zzz");
        assert_eq!(b.cookie_header("example.test"), "session=abc; theme=dark");
        // A cookie written through the jar is sent too, and a
        // semicolon in a value is rejected rather than injected.
        b.write_cookie("example.test extra=1").expect("write cookie");
        assert!(b.cookie_header("example.test").contains("extra=1"));
        assert!(b.write_cookie("example.test bad=a; b=c").is_err());
        // A Set-Cookie value with an embedded control is dropped
        // whole, not stored to be copied into the next request's
        // Cookie header, and does not replace the good cookie.
        b.store_cookies(
            "example.test",
            &["session=a\rb".into(), "theme=da\x07rk".into(), "new=x\ny".into()],
        );
        assert_eq!(b.cookie_header("example.test"), "session=abc; theme=dark; extra=1");
    }

    #[test]
    fn chunked_decoding() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n                    5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nX-Trailer: t\r\n\r\n";
        let response = parse_response(raw).expect("chunked");
        assert_eq!(response.body, b"hello world");
        // Malformed chunks and oversize decoded bodies error.
        assert!(
            parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\nhi\r\n")
                .is_err()
        );
        assert!(
            parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhi\r\n")
                .is_err()
        );
        let big = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
            MAX_RESPONSE + 1
        );
        assert_eq!(
            parse_response(big.as_bytes()).err().as_deref(),
            Some("http response too large")
        );
        // Malformed termination: a zero chunk with no final
        // CRLF/trailer terminator is not a complete body.
        assert!(
            parse_response(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n"
            )
            .is_err()
        );
        assert!(parse_response(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\nX-T: t\r\n"
        )
        .is_err());
        // Many tiny chunks still hit the one decoded cap: the
        // budget is cumulative, not per chunk.
        let mut tiny = String::from("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
        for _ in 0..=MAX_RESPONSE / 16 {
            tiny.push_str("10\r\n0123456789abcdef\r\n");
        }
        tiny.push_str("0\r\n\r\n");
        assert_eq!(
            parse_response(tiny.as_bytes()).err().as_deref(),
            Some("http response too large")
        );
        // Location is captured case-insensitively.
        let r = parse_response(b"HTTP/1.0 302 Found\r\nlocation: /two\r\n\r\n").expect("redir");
        assert_eq!(r.location.as_deref(), Some("/two"));
    }

    #[test]
    fn location_resolution() {
        let base = parse_url("http://example.test/a/b/page?x=1").expect("base");
        assert_eq!(resolve_location(&base, "http://other.test/z"), "http://other.test/z");
        assert_eq!(resolve_location(&base, "//other.test/z"), "http://other.test/z");
        assert_eq!(resolve_location(&base, "/top"), "http://example.test/top");
        assert_eq!(resolve_location(&base, "next"), "http://example.test/a/b/next");
        assert_eq!(resolve_location(&base, "../up"), "http://example.test/a/up");
        assert_eq!(resolve_location(&base, "../../root"), "http://example.test/root");
        assert_eq!(resolve_location(&base, "?y=2"), "http://example.test/a/b/page?y=2");
        assert_eq!(resolve_location(&base, "next#frag"), "http://example.test/a/b/next");
        // Empty and fragment-only references keep the base
        // query; an explicit ?query replaces it (above).
        assert_eq!(resolve_location(&base, "#section"), "http://example.test/a/b/page?x=1");
        assert_eq!(resolve_location(&base, ""), "http://example.test/a/b/page?x=1");
        // A URL in a query value does not make the reference
        // absolute.
        assert_eq!(
            resolve_location(&base, "/login?next=http://other.test/"),
            "http://example.test/login?next=http://other.test/"
        );
        // Terminal dot segments keep the directory slash.
        assert_eq!(resolve_location(&base, ".."), "http://example.test/a/");
        assert_eq!(resolve_location(&base, "."), "http://example.test/a/b/");
        assert_eq!(resolve_location(&base, "../"), "http://example.test/a/");
        let port = parse_url("http://example.test:8080/a/").expect("port");
        assert_eq!(resolve_location(&port, "b"), "http://example.test:8080/a/b");
        // Dot-segment removal applies to every form, not just
        // relative references: absolute, scheme-relative and
        // absolute-path Locations fold the same way.
        assert_eq!(
            resolve_location(&base, "http://other.test/x/../target"),
            "http://other.test/target"
        );
        assert_eq!(
            resolve_location(&base, "http://other.test/a/./b/../c"),
            "http://other.test/a/c"
        );
        assert_eq!(
            resolve_location(&base, "http://other.test/../target"),
            "http://other.test/target"
        );
        assert_eq!(resolve_location(&base, "//other.test/x/../target"), "http://other.test/target");
        assert_eq!(resolve_location(&base, "//other.test/a/./b"), "http://other.test/a/b");
        assert_eq!(resolve_location(&base, "/x/../target"), "http://example.test/target");
        assert_eq!(resolve_location(&base, "/a/./b/../c"), "http://example.test/a/c");
        assert_eq!(resolve_location(&base, "/x/.."), "http://example.test/");
        assert_eq!(resolve_location(&base, "/x/."), "http://example.test/x/");
        // Empty segments are meaningful and survive in every
        // form, in the base directory and in the reference.
        let gaps = parse_url("http://example.test/a//b/page").expect("gaps");
        assert_eq!(resolve_location(&gaps, "next"), "http://example.test/a//b/next");
        assert_eq!(resolve_location(&gaps, "../up"), "http://example.test/a//up");
        assert_eq!(resolve_location(&base, "next//file"), "http://example.test/a/b/next//file");
        assert_eq!(resolve_location(&base, "next//"), "http://example.test/a/b/next//");
        assert_eq!(resolve_location(&base, "/a//b"), "http://example.test/a//b");
        assert_eq!(resolve_location(&base, "/a//b/../c"), "http://example.test/a//c");
        assert_eq!(resolve_location(&base, "http://other.test/a//b"), "http://other.test/a//b");
        assert_eq!(resolve_location(&base, "//other.test/a//b"), "http://other.test/a//b");
        // Query values are never normalized, whichever form
        // carries them: dot and empty segments there stay put.
        assert_eq!(
            resolve_location(&base, "http://other.test/x/../y?next=/a//../b"),
            "http://other.test/y?next=/a//../b"
        );
        assert_eq!(
            resolve_location(&base, "//other.test/x/../y?next=/a//../b"),
            "http://other.test/y?next=/a//../b"
        );
        assert_eq!(
            resolve_location(&base, "/x/../y?next=/a//../b"),
            "http://example.test/y?next=/a//../b"
        );
        assert_eq!(
            resolve_location(&base, "../y?next=/a//../b"),
            "http://example.test/a/y?next=/a//../b"
        );
        assert_eq!(
            resolve_location(&base, "?next=/a//../b"),
            "http://example.test/a/b/page?next=/a//../b"
        );
        // A scheme prefix without "//" is absolute, never a
        // relative path merged against the base host: it is
        // returned as spelled for parse_url to judge (about
        // refused on redirect, the rest unsupported).
        assert_eq!(resolve_location(&base, "about:tabs"), "about:tabs");
        assert_eq!(resolve_location(&base, "About:tabs"), "About:tabs");
        assert_eq!(
            resolve_location(&base, "mailto:someone@example.test"),
            "mailto:someone@example.test"
        );
        assert_eq!(resolve_location(&base, "data:text/plain,hi"), "data:text/plain,hi");
        assert_eq!(resolve_location(&base, "a+b-c.d:thing"), "a+b-c.d:thing");
        assert_eq!(resolve_location(&base, "http:other.test/z"), "http:other.test/z");
        // A ':' later in the reference is not a scheme: after
        // '/', '?' or a leading "./" it stays relative.
        assert_eq!(resolve_location(&base, "./a:b"), "http://example.test/a/b/a:b");
        assert_eq!(resolve_location(&base, "a/b:c"), "http://example.test/a/b/a/b:c");
        assert_eq!(resolve_location(&base, "?next=a:b"), "http://example.test/a/b/page?next=a:b");
        // parse_url judges the scheme-prefixed forms directly.
        assert_eq!(parse_url("about:tabs").expect("about").scheme, "about");
        assert_eq!(parse_url("About:tabs").expect("about, any case").scheme, "about");
        assert_eq!(
            parse_url("mailto:someone@example.test").err().as_deref(),
            Some("unsupported scheme: mailto")
        );
        assert_eq!(
            parse_url("data:text/plain,hi").err().as_deref(),
            Some("unsupported scheme: data")
        );
        assert!(parse_url("http:other.test/z").is_err(), "http needs an authority");
    }

    /// Redirecting fixture: /old -> relative two (setting a
    /// cookie), /loop -> itself, /gone -> 404.
    struct RedirectFixture {
        seen: alloc::rc::Rc<core::cell::RefCell<Vec<(String, String)>>>,
    }

    impl Transport for RedirectFixture {
        fn fetch(&mut self, url: &str, cookie_header: &str) -> Result<Response, String> {
            self.seen.borrow_mut().push((url.into(), cookie_header.into()));
            let resp = |status, location: Option<&str>, set_cookies: Vec<String>, body: &[u8]| {
                Ok(Response {
                    status,
                    body: body.to_vec(),
                    location: location.map(|l| l.to_string()),
                    set_cookies,
                })
            };
            match url {
                "http://example.test/old" => {
                    resp(302, Some("two"), alloc::vec!["hop=1".into()], b"")
                }
                "http://example.test/two" => {
                    resp(200, None, Vec::new(), b"<title>Two</title><p>landed</p>")
                }
                "http://example.test/loop" => resp(301, Some("/loop"), Vec::new(), b""),
                "http://example.test/gone" => resp(404, None, Vec::new(), b"nope"),
                // Scheme-prefixed Locations without "//": about
                // and mailto must be refused, not fetched from
                // example.test as relative paths.
                "http://example.test/to-about" => resp(302, Some("about:tabs"), Vec::new(), b""),
                "http://example.test/to-mailto" => {
                    resp(302, Some("mailto:someone@example.test"), Vec::new(), b"")
                }
                "http://example.test/to-data" => {
                    resp(302, Some("data:text/plain,hi"), Vec::new(), b"")
                }
                // Query-only authority Locations, absolute and
                // scheme-relative: the next fetch is the raw
                // resolved URL, which parse_url must read as
                // other.test with path /?x=1 (checked there).
                "http://example.test/query-abs" => {
                    resp(302, Some("http://other.test?x=1"), Vec::new(), b"")
                }
                "http://example.test/query-rel" => {
                    resp(302, Some("//other.test:8080?x=1"), Vec::new(), b"")
                }
                "http://other.test?x=1" | "http://other.test:8080?x=1" => {
                    resp(200, None, Vec::new(), b"<title>Query</title><p>landed</p>")
                }
                _ => Err("dial: no such host".into()),
            }
        }
    }

    #[test]
    fn redirects_followed_with_cookies_per_hop() {
        let seen = alloc::rc::Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut b = Browser::new(Box::new(RedirectFixture { seen: seen.clone() }));
        let id = b.new_tab();
        b.navigate(id, "http://example.test/old").expect("redirect lands");
        // The cookie set on the redirect hop is sent on the next.
        assert_eq!(seen.borrow()[1], ("http://example.test/two".into(), "hop=1".into()));
        // The tab stands at the final URL, in history and event.
        let tab = &b.tabs[0];
        assert_eq!(tab.history[tab.at], "http://example.test/two");
        assert!(tab.events.contains("load http://example.test/two"));
        assert_eq!(tab.title, "Two");
        // A loop is bounded and leaves the tab where it was.
        assert_eq!(
            b.navigate(id, "http://example.test/loop").err().as_deref(),
            Some("too many redirects")
        );
        assert_eq!(b.tabs[0].history[b.tabs[0].at], "http://example.test/two");
        assert_eq!(b.navigate(id, "http://example.test/gone").err().as_deref(), Some("http 404"));
        // Query-only authority redirects land, both Location
        // forms, and the tab stands at the resolved URL.
        b.navigate(id, "http://example.test/query-abs").expect("absolute query-only");
        assert_eq!(b.tabs[0].history[b.tabs[0].at], "http://other.test?x=1");
        assert_eq!(b.tabs[0].title, "Query");
        b.navigate(id, "http://example.test/query-rel").expect("scheme-relative query-only");
        assert_eq!(b.tabs[0].history[b.tabs[0].at], "http://other.test:8080?x=1");
        assert_eq!(b.tabs[0].title, "Query");
        // Scheme-prefixed redirect Locations (about:, mailto:,
        // data:) are refused by scheme, with no second fetch:
        // the only request each navigation makes is its own.
        // Merging them as relative paths would fetch
        // http://example.test/about:tabs and friends instead.
        for (from, err) in [
            ("http://example.test/to-about", "redirect to about: refused"),
            ("http://example.test/to-mailto", "unsupported scheme: mailto"),
            ("http://example.test/to-data", "unsupported scheme: data"),
        ] {
            let before = seen.borrow().len();
            assert_eq!(b.navigate(id, from).err().as_deref(), Some(err), "{from}");
            {
                let seen_now = seen.borrow();
                assert_eq!(seen_now.len(), before + 1, "no unexpected fetch for {from}");
                assert_eq!(seen_now[before].0, from);
            }
            assert_eq!(
                b.tabs[0].history[b.tabs[0].at], "http://other.test:8080?x=1",
                "tab unmoved by {from}"
            );
        }
    }

    #[test]
    fn fid_access_is_enforced() {
        // The Topen access is retained per fid: a Twrite on an
        // OREAD fid and a Tread on an OWRITE fid are refused, on
        // cookies and on a tab's url/ctl alike, and the refused
        // write changes nothing.  ORDWR does both, as before.
        let mut s = server();
        walk(&mut s, 1, &["new"]);
        open(&mut s, 1, p9::P9_OREAD);
        assert_eq!(read(&mut s, 1), "1\n");
        // cookies, read-only: readable, not writable.
        walk(&mut s, 2, &["cookies"]);
        open(&mut s, 2, p9::P9_OREAD);
        assert_eq!(read(&mut s, 2), "");
        assert_eq!(
            write(&mut s, 2, "example.test session=abc"),
            p9::Rmessage::Error { ename: "fid not writable".into() }
        );
        assert_eq!(read(&mut s, 2), "", "the refused write stored nothing");
        // cookies, write-only: writable, not readable.
        walk(&mut s, 3, &["cookies"]);
        open(&mut s, 3, p9::P9_OWRITE);
        assert!(matches!(write(&mut s, 3, "example.test session=abc"), p9::Rmessage::Write { .. }));
        assert_eq!(
            s.dispatch(p9::Tmessage::Read { fid: 3, offset: 0, count: 8192 }),
            p9::Rmessage::Error { ename: "fid not readable".into() }
        );
        assert_eq!(read(&mut s, 2), "example.test session=abc\n", "the write landed");
        // url, read-only: a navigate write is refused.
        walk(&mut s, 4, &["tabs", "1", "url"]);
        open(&mut s, 4, p9::P9_OREAD);
        assert_eq!(
            write(&mut s, 4, "http://example.test/"),
            p9::Rmessage::Error { ename: "fid not writable".into() }
        );
        assert_eq!(read(&mut s, 4), "\n", "no navigation happened");
        // url, write-only: navigates, not readable.
        walk(&mut s, 5, &["tabs", "1", "url"]);
        open(&mut s, 5, p9::P9_OWRITE);
        assert!(matches!(write(&mut s, 5, "http://example.test/"), p9::Rmessage::Write { .. }));
        assert_eq!(
            s.dispatch(p9::Tmessage::Read { fid: 5, offset: 0, count: 8192 }),
            p9::Rmessage::Error { ename: "fid not readable".into() }
        );
        assert_eq!(read(&mut s, 4), "http://example.test/\n");
        // ctl, read-only then write-only, the same way.
        walk(&mut s, 6, &["tabs", "1", "ctl"]);
        open(&mut s, 6, p9::P9_OREAD);
        assert_eq!(
            write(&mut s, 6, "stop"),
            p9::Rmessage::Error { ename: "fid not writable".into() }
        );
        walk(&mut s, 7, &["tabs", "1", "ctl"]);
        open(&mut s, 7, p9::P9_OWRITE);
        assert!(matches!(write(&mut s, 7, "stop"), p9::Rmessage::Write { .. }));
        assert_eq!(
            s.dispatch(p9::Tmessage::Read { fid: 7, offset: 0, count: 8192 }),
            p9::Rmessage::Error { ename: "fid not readable".into() }
        );
        // OEXEC is not an access this tree serves, and an unopened
        // fid still reads and writes as "fid not open".
        walk(&mut s, 8, &["cookies"]);
        assert!(matches!(
            s.dispatch(p9::Tmessage::Open { fid: 8, mode: p9::P9_OEXEC }),
            p9::Rmessage::Error { .. }
        ));
        assert_eq!(
            s.dispatch(p9::Tmessage::Read { fid: 8, offset: 0, count: 8192 }),
            p9::Rmessage::Error { ename: "fid not open".into() }
        );
        assert_eq!(
            write(&mut s, 8, "example.test a=1"),
            p9::Rmessage::Error { ename: "fid not open".into() }
        );
    }

    #[test]
    fn cookie_validation_is_shared_local_and_peer() {
        // One validation for both ingress paths: what a local jar
        // write refuses, a received Set-Cookie is dropped for,
        // and vice versa — a name that is not a token, a value
        // that is not cookie-octets.
        let seen = alloc::rc::Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut b = Browser::new(Box::new(CookieFixture { seen }));
        b.write_cookie("example.test session=abc").expect("a good cookie");
        for bad_name in ["a;b", "a\x07b", "a\x7fb", "a b", "a(b", "a/b", "caf\u{e9}", ""] {
            assert!(
                b.write_cookie(&format!("example.test {bad_name}=x")).is_err(),
                "local name refused: {bad_name:?}"
            );
            b.store_cookies("example.test", &[format!("{bad_name}=x")]);
        }
        for bad_value in
            ["a\x07b", "a\x7fb", "a\0b", "a\rb", "a\nb", "a b", "a\"b", "a,b", "a\\b", "caf\u{e9}"]
        {
            assert!(
                b.write_cookie(&format!("example.test session={bad_value}")).is_err(),
                "local value refused: {bad_value:?}"
            );
            b.store_cookies("example.test", &[format!("session={bad_value}")]);
            assert_eq!(
                b.cookie_header("example.test"),
                "session=abc",
                "peer value dropped, good cookie kept: {bad_value:?}"
            );
        }
        // A `;` in a local value is refused (it would split the
        // outgoing header into a second cookie); on the peer path
        // `;` starts the attributes, so it never reaches the
        // value validation at all.
        assert!(b.write_cookie("example.test session=a; b=c").is_err());
        // A control in the local host is refused too, so the jar
        // file's lines cannot be corrupted.
        assert!(b.write_cookie("exam\x07ple.test a=1").is_err());
        assert!(b.write_cookie("example.test;a=1").is_err());
        // Token punctuation in a name and cookie-octets (base64
        // padding included) in a value are fine on both paths.
        b.write_cookie("example.test a-b_c.d=e+f/g==").expect("token and octets");
        b.store_cookies("example.test", &["x!y=z~w".into()]);
        assert_eq!(b.cookie_header("example.test"), "session=abc; a-b_c.d=e+f/g==; x!y=z~w");
        // Secure, in any case or shape, is skipped whole on this
        // HTTP-only engine — never stripped and sent over
        // plaintext — and does not replace or delete the cookie
        // already in the jar.  Other attributes still strip.
        for secure in [
            "session=evil; Secure",
            "session=evil; secure=1",
            "session=evil; Path=/; SECURE",
            "session=; Secure",
            "fresh=1; Secure; HttpOnly",
        ] {
            b.store_cookies("example.test", &[secure.into()]);
        }
        assert_eq!(b.cookie_header("example.test"), "session=abc; a-b_c.d=e+f/g==; x!y=z~w");
        b.store_cookies("example.test", &["theme=dark; Path=/; HttpOnly".into()]);
        assert!(b.cookie_header("example.test").ends_with("theme=dark"));
        // And at the boundary: an invalid Cookie header value is
        // omitted whole from the request, never copied in.
        let url = parse_url("http://example.test/").expect("a url");
        for bad in ["a=b\r\nX-Test: injected", "a=\x07b", "a;b=c", "a b=c", "=c", "a="] {
            assert!(
                !http_request_with_cookies(&url, bad).contains("Cookie:"),
                "invalid header omitted: {bad:?}"
            );
        }
    }

    #[test]
    fn set_cookie_parsing_and_request_header() {
        let raw = b"HTTP/1.0 200 OK\r\nSet-Cookie: a=1; Path=/\r\nset-cookie: b=2\r\n\
                    Set-Cookie: c=3; Secure\r\nSet-Cookie: d=4; Path=/; secure\r\n\
                    X-Other: nope\r\n\r\nbody";
        let response = parse_response(raw).expect("a response");
        // Secure cookies are dropped at parse, not stripped: this
        // engine is HTTP-only.
        assert_eq!(response.set_cookies, ["a=1", "b=2"]);
        let url = parse_url("http://example.test/").expect("a url");
        assert!(http_request_with_cookies(&url, "a=1; b=2").contains("\r\nCookie: a=1; b=2\r\n"));
        assert!(!http_request(&url).contains("Cookie:"));
    }
}
