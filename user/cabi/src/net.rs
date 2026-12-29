//! Native mixed C++ client access to the existing r9 /net files.
//! An opaque pointer is only an in-process owner of the two file handles;
//! it never crosses a service boundary or acts as a transport.
use core::net::Ipv4Addr;
use core::{ptr, slice, str};
use libc::net::{TcpConnection, dial_tcp, valid_dns_name};

fn host_is_valid(host: &str) -> bool {
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    // Numeric-looking malformed IPv4 cannot be reinterpreted as a DNS
    // name (including leading zeros and the trailing-root-dot case).
    valid_dns_name(host) && !host.bytes().all(|c| c.is_ascii_digit() || c == b'.')
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_http_valid_host(host: *const u8, len: usize) -> bool {
    if host.is_null() || len == 0 || len > 254 {
        return false;
    }
    // SAFETY: caller supplies len readable bytes for the duration of the call.
    str::from_utf8(unsafe { slice::from_raw_parts(host, len) }).is_ok_and(host_is_valid)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_http_dial(host: *const u8, len: usize, port: u16) -> *mut TcpConnection {
    // SAFETY: same borrowed bytes contract as r9_http_valid_host.
    if !unsafe { r9_http_valid_host(host, len) } || port == 0 {
        return ptr::null_mut();
    }
    // SAFETY: the preceding validation confirmed a valid UTF-8 string.
    let host = unsafe { str::from_utf8_unchecked(slice::from_raw_parts(host, len)) };
    match dial_tcp(host, port) {
        Ok(conn) => Box::into_raw(Box::new(conn)),
        Err(_) => ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_http_read(conn: *mut TcpConnection, buf: *mut u8, len: usize) -> isize {
    if conn.is_null() || buf.is_null() || len > isize::MAX as usize {
        return -1;
    }
    // SAFETY: live, exclusively borrowed owner; caller supplies writable bytes.
    let result = unsafe { (&mut *conn).read(slice::from_raw_parts_mut(buf, len)) };
    result.map_or(-1, |n| n as isize)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_http_write(conn: *mut TcpConnection, buf: *const u8, len: usize) -> isize {
    if conn.is_null() || buf.is_null() || len > isize::MAX as usize {
        return -1;
    }
    // SAFETY: live, exclusively borrowed owner; caller supplies readable bytes.
    let result = unsafe { (&mut *conn).write(slice::from_raw_parts(buf, len)) };
    result.map_or(-1, |n| n as isize)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_http_close(conn: *mut TcpConnection) {
    if !conn.is_null() {
        // SAFETY: exactly one owner, returned by r9_http_dial, closes once.
        drop(unsafe { Box::from_raw(conn) });
    }
}
