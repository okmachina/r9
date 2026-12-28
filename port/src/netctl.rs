//! Transport-independent Plan 9 network control addresses.
//! The device and transport must validate and apply commands separately.

use core::net::IpAddr;

/// Numeric endpoint accepted by the network device. Name resolution belongs
/// to the DNS service, not the kernel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Endpoint {
    pub ip: IpAddr,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    Connect(Endpoint),
    Announce(Endpoint),
    Hangup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlError {
    Invalid,
}

fn endpoint(s: &str) -> Result<Endpoint, ControlError> {
    let (ip, port) = s.rsplit_once('!').ok_or(ControlError::Invalid)?;
    let ip = ip.parse().map_err(|_| ControlError::Invalid)?;
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ControlError::Invalid);
    }
    let port = port.parse().map_err(|_| ControlError::Invalid)?;
    Ok(Endpoint { ip, port })
}

/// Parse one complete ctl write. No state changes happen during parsing.
pub fn parse_control(s: &str) -> Result<Control, ControlError> {
    let mut words = s.split_ascii_whitespace();
    let cmd = match words.next() {
        Some("connect") => {
            let remote = endpoint(words.next().ok_or(ControlError::Invalid)?)?;
            if remote.port == 0 || remote.ip.is_unspecified() {
                return Err(ControlError::Invalid);
            }
            Control::Connect(remote)
        }
        Some("announce") => {
            Control::Announce(endpoint(words.next().ok_or(ControlError::Invalid)?)?)
        }
        Some("hangup") => Control::Hangup,
        _ => return Err(ControlError::Invalid),
    };
    if words.next().is_some() {
        return Err(ControlError::Invalid);
    }
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_addresses() {
        for addr in ["127.0.0.1", "::1"] {
            let command = alloc::format!("connect {addr}!80");
            assert_eq!(
                parse_control(&command),
                Ok(Control::Connect(Endpoint { ip: addr.parse().unwrap(), port: 80 }))
            );
        }
        assert_eq!(parse_control("hangup\n"), Ok(Control::Hangup));
    }

    #[test]
    fn malformed_commands() {
        for command in [
            "",
            "connect",
            "connect example.org!80",
            "connect 127.0.0.1!65536",
            "connect 127.0.0.1!0",
            "connect 0.0.0.0!80",
            "connect 127.0.0.1!+80",
            "hangup extra",
        ] {
            assert_eq!(parse_control(command), Err(ControlError::Invalid));
        }
    }

    #[test]
    fn announce_ephemeral() {
        assert_eq!(
            parse_control("announce 0.0.0.0!0"),
            Ok(Control::Announce(Endpoint { ip: "0.0.0.0".parse().unwrap(), port: 0 }))
        );
    }
}
