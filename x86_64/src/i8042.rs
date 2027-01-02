//! i8042 keyboard source: first polled q35 witness, derived from pinned
//! Plan 9 pc/kbd.c (kbdinit, inready, outready, i8042intr, kbdputsc).
//! No user-facing device, interrupt routing, or text composition yet.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Escape,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Digit0,
    Minus,
    Equal,
    Backspace,
    Tab,
    Q,
    W,
    E,
    R,
    T,
    Y,
    U,
    I,
    O,
    P,
    LeftBracket,
    RightBracket,
    Enter,
    LeftControl,
    A,
    S,
    D,
    F,
    G,
    H,
    J,
    K,
    L,
    Semicolon,
    Apostrophe,
    Grave,
    LeftShift,
    Backslash,
    Z,
    X,
    C,
    V,
    B,
    N,
    M,
    Comma,
    Period,
    Slash,
    RightShift,
    KeypadMultiply,
    LeftAlt,
    Space,
    CapsLock,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    NumLock,
    ScrollLock,
    Keypad7,
    Keypad8,
    Keypad9,
    KeypadMinus,
    Keypad4,
    Keypad5,
    Keypad6,
    KeypadPlus,
    Keypad1,
    Keypad2,
    Keypad3,
    Keypad0,
    KeypadPeriod,
    F11,
    F12,
    KeypadEnter,
    RightControl,
    KeypadSlash,
    PrintScreen,
    RightAlt,
    Home,
    Up,
    PageUp,
    Left,
    Right,
    End,
    Down,
    PageDown,
    Insert,
    Delete,
    LeftMeta,
    RightMeta,
    Menu,
    Pause,
}

impl Key {
    fn decode(code: u8, extended: bool) -> Option<Self> {
        Some(if extended {
            match code {
                0x1c => Self::KeypadEnter,
                0x1d => Self::RightControl,
                0x35 => Self::KeypadSlash,
                0x37 => Self::PrintScreen,
                0x38 => Self::RightAlt,
                0x47 => Self::Home,
                0x48 => Self::Up,
                0x49 => Self::PageUp,
                0x4b => Self::Left,
                0x4d => Self::Right,
                0x4f => Self::End,
                0x50 => Self::Down,
                0x51 => Self::PageDown,
                0x52 => Self::Insert,
                0x53 => Self::Delete,
                0x5b => Self::LeftMeta,
                0x5c => Self::RightMeta,
                0x5d => Self::Menu,
                _ => return None,
            }
        } else {
            match code {
                0x01 => Self::Escape,
                0x02 => Self::Digit1,
                0x03 => Self::Digit2,
                0x04 => Self::Digit3,
                0x05 => Self::Digit4,
                0x06 => Self::Digit5,
                0x07 => Self::Digit6,
                0x08 => Self::Digit7,
                0x09 => Self::Digit8,
                0x0a => Self::Digit9,
                0x0b => Self::Digit0,
                0x0c => Self::Minus,
                0x0d => Self::Equal,
                0x0e => Self::Backspace,
                0x0f => Self::Tab,
                0x10 => Self::Q,
                0x11 => Self::W,
                0x12 => Self::E,
                0x13 => Self::R,
                0x14 => Self::T,
                0x15 => Self::Y,
                0x16 => Self::U,
                0x17 => Self::I,
                0x18 => Self::O,
                0x19 => Self::P,
                0x1a => Self::LeftBracket,
                0x1b => Self::RightBracket,
                0x1c => Self::Enter,
                0x1d => Self::LeftControl,
                0x1e => Self::A,
                0x1f => Self::S,
                0x20 => Self::D,
                0x21 => Self::F,
                0x22 => Self::G,
                0x23 => Self::H,
                0x24 => Self::J,
                0x25 => Self::K,
                0x26 => Self::L,
                0x27 => Self::Semicolon,
                0x28 => Self::Apostrophe,
                0x29 => Self::Grave,
                0x2a => Self::LeftShift,
                0x2b => Self::Backslash,
                0x2c => Self::Z,
                0x2d => Self::X,
                0x2e => Self::C,
                0x2f => Self::V,
                0x30 => Self::B,
                0x31 => Self::N,
                0x32 => Self::M,
                0x33 => Self::Comma,
                0x34 => Self::Period,
                0x35 => Self::Slash,
                0x36 => Self::RightShift,
                0x37 => Self::KeypadMultiply,
                0x38 => Self::LeftAlt,
                0x39 => Self::Space,
                0x3a => Self::CapsLock,
                0x3b => Self::F1,
                0x3c => Self::F2,
                0x3d => Self::F3,
                0x3e => Self::F4,
                0x3f => Self::F5,
                0x40 => Self::F6,
                0x41 => Self::F7,
                0x42 => Self::F8,
                0x43 => Self::F9,
                0x44 => Self::F10,
                0x45 => Self::NumLock,
                0x46 => Self::ScrollLock,
                0x47 => Self::Keypad7,
                0x48 => Self::Keypad8,
                0x49 => Self::Keypad9,
                0x4a => Self::KeypadMinus,
                0x4b => Self::Keypad4,
                0x4c => Self::Keypad5,
                0x4d => Self::Keypad6,
                0x4e => Self::KeypadPlus,
                0x4f => Self::Keypad1,
                0x50 => Self::Keypad2,
                0x51 => Self::Keypad3,
                0x52 => Self::Keypad0,
                0x53 => Self::KeypadPeriod,
                0x57 => Self::F11,
                0x58 => Self::F12,
                _ => return None,
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transition {
    Press,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyEvent {
    key: Key,
    transition: Transition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prefix {
    None,
    Extended,
    Pause(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DecodeError {
    UnsupportedCode,
    MalformedSequence,
}

struct Decoder {
    prefix: Prefix,
}

impl Decoder {
    const fn new() -> Self {
        Self { prefix: Prefix::None }
    }

    /// Decode translated set-one bytes, preserving physical key identity and
    /// both transitions. Unsupported/reserved codes are rejected, not text.
    fn push(&mut self, byte: u8) -> Result<Option<KeyEvent>, DecodeError> {
        let prefix = core::mem::replace(&mut self.prefix, Prefix::None);
        match prefix {
            Prefix::Pause(i) => {
                const TAIL: [u8; 5] = [0x1d, 0x45, 0xe1, 0x9d, 0xc5];
                if TAIL.get(i) != Some(&byte) {
                    return Err(DecodeError::MalformedSequence);
                }
                if i + 1 == TAIL.len() {
                    // Pause is a make-only key in set one.
                    return Ok(Some(KeyEvent { key: Key::Pause, transition: Transition::Press }));
                }
                self.prefix = Prefix::Pause(i + 1);
                return Ok(None);
            }
            Prefix::None if byte == 0xe0 => {
                self.prefix = Prefix::Extended;
                return Ok(None);
            }
            Prefix::None if byte == 0xe1 => {
                self.prefix = Prefix::Pause(0);
                return Ok(None);
            }
            Prefix::Extended if matches!(byte, 0xe0 | 0xe1) => {
                return Err(DecodeError::MalformedSequence);
            }
            // PrintScreen's synthetic extended Shift is not a real key.
            Prefix::Extended if matches!(byte, 0x2a | 0xaa) => return Ok(None),
            _ => {}
        }
        let key = Key::decode(byte & 0x7f, prefix == Prefix::Extended)
            .ok_or(DecodeError::UnsupportedCode)?;
        let transition = if byte & 0x80 != 0 { Transition::Release } else { Transition::Press };
        Ok(Some(KeyEvent { key, transition }))
    }
}

/// Physical pointer buttons as independent booleans, not a global draw mask.
/// No Shift-remapping, acceleration, wheel extension, or focus policy here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Buttons {
    left: bool,
    right: bool,
    middle: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PointerEvent {
    dx: i16,
    dy: i16,
    buttons: Buttons,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseState {
    Header,
    X(u8),
    Y { header: u8, x: u8 },
}

struct MouseDecoder {
    state: MouseState,
}

impl MouseDecoder {
    const fn new() -> Self {
        Self { state: MouseState::Header }
    }

    /// Standard three-byte streaming packet, from pc/mouse.c ps2mouseputc.
    /// Overflow or an invalid synchronization header fails closed. Convert
    /// physical positive-up PS/2 y into the screen's positive-down delta.
    fn push(&mut self, byte: u8) -> Result<Option<PointerEvent>, DecodeError> {
        let state = core::mem::replace(&mut self.state, MouseState::Header);
        match state {
            MouseState::Header => {
                if byte & 0xc8 != 0x08 {
                    return Err(DecodeError::MalformedSequence);
                }
                self.state = MouseState::X(byte);
                Ok(None)
            }
            MouseState::X(header) => {
                self.state = MouseState::Y { header, x: byte };
                Ok(None)
            }
            MouseState::Y { header, x } => {
                let delta =
                    |b: u8, sign: u8| i16::from(b) - if header & sign != 0 { 256 } else { 0 };
                Ok(Some(PointerEvent {
                    dx: delta(x, 0x10),
                    dy: -delta(byte, 0x20),
                    buttons: Buttons {
                        left: header & 1 != 0,
                        right: header & 2 != 0,
                        middle: header & 4 != 0,
                    },
                }))
            }
        }
    }
}

#[cfg(all(feature = "input-smoke", not(test)))]
mod hardware {
    use super::{Buttons, Decoder, Key, KeyEvent, MouseDecoder, PointerEvent, Transition};
    use crate::pio;

    const DATA: u16 = 0x60;
    const STATUS_COMMAND: u16 = 0x64;
    const OUTPUT_FULL: u8 = 0x01;
    const INPUT_FULL: u8 = 0x02;
    const AUX_DATA: u8 = 0x20;
    const ERROR_BITS: u8 = 0xc0;
    const TRANSLATE_SET_ONE: u8 = 1 << 6;
    const AUX_DISABLED: u8 = 1 << 5;
    const KBD_DISABLED: u8 = 1 << 4;
    const SYS_FLAG: u8 = 1 << 2;
    const AUX_IRQ: u8 = 1 << 1;
    const KBD_IRQ: u8 = 1;

    #[derive(Clone, Copy)]
    #[repr(u8)]
    enum ControllerCommand {
        DisableKeyboard = 0xad,
        DisableAuxiliary = 0xa7,
        ReadConfiguration = 0x20,
        WriteConfiguration = 0x60,
        EnableKeyboard = 0xae,
        EnableAuxiliary = 0xa8,
        WriteAuxiliary = 0xd4,
    }

    #[derive(Clone, Copy)]
    #[repr(u8)]
    enum KeyboardCommandByte {
        DisableScanning = 0xf5,
        SelectScanSet = 0xf0,
        ScanSetTwo = 2,
        EnableScanning = 0xf4,
    }
    #[derive(Clone, Copy)]
    #[repr(u8)]
    enum MouseCommand {
        Defaults = 0xf6,
        Streaming = 0xea,
        Enable = 0xf4,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum DevicePort {
        Keyboard,
        Auxiliary,
    }

    const POLLS: usize = 100_000;
    const EVENT_POLLS: usize = 100_000_000;

    #[derive(Debug)]
    pub(super) enum Error {
        ControllerTimeout,
        DeviceFault,
        UnexpectedSource,
        UnexpectedReply,
        InvalidScan,
        UnexpectedEvent,
        UnexpectedPointerEvent,
    }

    // The opt-in boot fixture owns the controller exclusively on the BSP,
    // with CPU IRQs masked. Neither port is accessed by ordinary boot.
    fn status() -> u8 {
        // SAFETY: the fixture exclusively owns the i8042 status port.
        unsafe { pio::inb(STATUS_COMMAND) }
    }
    fn wait_write() -> Result<(), Error> {
        for _ in 0..POLLS {
            if status() & INPUT_FULL == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(Error::ControllerTimeout)
    }
    fn write(port: u16, value: u8) -> Result<(), Error> {
        wait_write()?;
        // SAFETY: only the boot fixture owns these controller ports.
        unsafe { pio::outb(port, value) };
        Ok(())
    }
    fn command(value: ControllerCommand) -> Result<(), Error> {
        write(STATUS_COMMAND, value as u8)
    }
    fn read_device(port: DevicePort, polls: usize) -> Result<u8, Error> {
        for _ in 0..polls {
            let s = status();
            if s & OUTPUT_FULL != 0 {
                // SAFETY: status indicated a pending byte, fixture is sole reader.
                let b = unsafe { pio::inb(DATA) };
                if s & ERROR_BITS != 0 {
                    return Err(Error::DeviceFault);
                }
                let source =
                    if s & AUX_DATA != 0 { DevicePort::Auxiliary } else { DevicePort::Keyboard };
                if source != port {
                    return Err(Error::UnexpectedSource);
                }
                return Ok(b);
            }
            core::hint::spin_loop();
        }
        Err(Error::ControllerTimeout)
    }
    fn keyboard_command(value: KeyboardCommandByte) -> Result<(), Error> {
        for _ in 0..3 {
            write(DATA, value as u8)?;
            match read_device(DevicePort::Keyboard, POLLS)? {
                0xfa => return Ok(()), // ACK
                0xfe => continue,      // bounded RESEND
                _ => return Err(Error::UnexpectedReply),
            }
        }
        Err(Error::UnexpectedReply)
    }
    fn initialize() -> Result<(), Error> {
        // Quiesce both ports, then drain pending firmware/BIOS bytes. This
        // is a polled witness: IRQ routing is not implemented in r9 yet.
        command(ControllerCommand::DisableKeyboard)?;
        command(ControllerCommand::DisableAuxiliary)?;
        wait_write()?;
        for _ in 0..32 {
            if status() & OUTPUT_FULL == 0 {
                break;
            }
            // SAFETY: bounded deliberate startup discard, exclusive ports.
            unsafe { pio::inb(DATA) };
        }
        if status() & OUTPUT_FULL != 0 {
            return Err(Error::ControllerTimeout);
        }
        command(ControllerCommand::ReadConfiguration)?;
        let mut config = read_device(DevicePort::Keyboard, POLLS)?;
        // Preserve unrelated firmware bits; request translated set one,
        // enable keyboard, disable auxiliary and both controller IRQs.
        config = (config | TRANSLATE_SET_ONE | AUX_DISABLED | SYS_FLAG)
            & !(KBD_DISABLED | AUX_IRQ | KBD_IRQ);
        command(ControllerCommand::WriteConfiguration)?;
        write(DATA, config)?;
        command(ControllerCommand::EnableKeyboard)?;
        keyboard_command(KeyboardCommandByte::DisableScanning)?; // disabled scanning for configuration
        keyboard_command(KeyboardCommandByte::SelectScanSet)?;
        keyboard_command(KeyboardCommandByte::ScanSetTwo)?; // device set two, controller translation set one
        keyboard_command(KeyboardCommandByte::EnableScanning)?; // enable scanning
        Ok(())
    }
    fn mouse_command(value: MouseCommand) -> Result<(), Error> {
        for _ in 0..3 {
            command(ControllerCommand::WriteAuxiliary)?;
            write(DATA, value as u8)?;
            match read_device(DevicePort::Auxiliary, POLLS)? {
                0xfa => return Ok(()),
                0xfe => continue,
                _ => return Err(Error::UnexpectedReply),
            }
        }
        Err(Error::UnexpectedReply)
    }

    fn pointer_witness() -> Result<(), Error> {
        // Re-read the controller config, now enable the auxiliary source
        // without enabling external IRQs; both ports still owned by BSP.
        command(ControllerCommand::ReadConfiguration)?;
        let config =
            read_device(DevicePort::Keyboard, POLLS)? & !(AUX_DISABLED | AUX_IRQ | KBD_IRQ);
        command(ControllerCommand::WriteConfiguration)?;
        write(DATA, config)?;
        command(ControllerCommand::EnableAuxiliary)?;
        mouse_command(MouseCommand::Defaults)?;
        mouse_command(MouseCommand::Streaming)?;
        mouse_command(MouseCommand::Enable)?;
        port::println!("x86-64 i8042: pointer ready, standard 3-byte streaming, polling");
        let clear = Buttons { left: false, right: false, middle: false };
        let expected = [
            PointerEvent { dx: 5, dy: 0, buttons: clear },
            PointerEvent { dx: 0, dy: 3, buttons: clear },
            PointerEvent { dx: -7, dy: 0, buttons: clear },
            PointerEvent { dx: 0, dy: -2, buttons: clear },
            PointerEvent { dx: 0, dy: 0, buttons: Buttons { left: true, ..clear } },
            PointerEvent { dx: 0, dy: 0, buttons: clear },
        ];
        let mut decoder = MouseDecoder::new();
        let mut i = 0;
        for _ in 0..18 {
            let raw = read_device(DevicePort::Auxiliary, EVENT_POLLS)?;
            if let Some(event) = decoder.push(raw).map_err(|_| Error::InvalidScan)? {
                if expected.get(i) != Some(&event) {
                    return Err(Error::UnexpectedPointerEvent);
                }
                i += 1;
                port::println!("x86-64 i8042: {event:?}");
            }
        }
        if i != expected.len() {
            return Err(Error::UnexpectedPointerEvent);
        }
        port::println!("x86-64 i8042: native pointer motion + button witness ok");
        Ok(())
    }

    pub(super) fn witness() -> Result<(), Error> {
        initialize()?;
        port::println!("x86-64 i8042: keyboard ready, translated set 1, polling");
        let mut decoder = Decoder::new();
        let expected = [
            KeyEvent { key: Key::A, transition: Transition::Press },
            KeyEvent { key: Key::A, transition: Transition::Release },
            KeyEvent { key: Key::LeftShift, transition: Transition::Press },
            KeyEvent { key: Key::LeftShift, transition: Transition::Release },
            KeyEvent { key: Key::Up, transition: Transition::Press },
            KeyEvent { key: Key::Up, transition: Transition::Release },
        ];
        let mut i = 0;
        // Eight actual set-one bytes: make, break, make, break, e0+make,
        // e0+break. Bound both the number of reads and each read's waits.
        for _ in 0..8 {
            let raw = read_device(DevicePort::Keyboard, EVENT_POLLS)?;
            if let Some(event) = decoder.push(raw).map_err(|_| Error::InvalidScan)? {
                if expected.get(i) != Some(&event) {
                    return Err(Error::UnexpectedEvent);
                }
                i += 1;
                port::println!("x86-64 i8042: {event:?}");
            }
        }
        if i != expected.len() {
            return Err(Error::UnexpectedEvent);
        }
        port::println!("x86-64 i8042: native make/break + extended key witness ok");
        pointer_witness()
    }
}

#[cfg(all(feature = "input-smoke", not(test)))]
pub(crate) fn smoke() {
    if let Err(error) = hardware::witness() {
        port::println!("x86-64 i8042: native input witness failed: {error:?}");
        panic!("i8042 native input witness");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transitions_and_prefixes() {
        let mut d = Decoder::new();
        for (byte, expected) in [
            (0x1e, Some(KeyEvent { key: Key::A, transition: Transition::Press })),
            (0x9e, Some(KeyEvent { key: Key::A, transition: Transition::Release })),
            (0xe0, None),
            (0x48, Some(KeyEvent { key: Key::Up, transition: Transition::Press })),
            (0xe0, None),
            (0xc8, Some(KeyEvent { key: Key::Up, transition: Transition::Release })),
        ] {
            assert_eq!(d.push(byte), Ok(expected));
        }
    }
    #[test]
    fn malformed_prefix_drops_partial_state() {
        let mut d = Decoder::new();
        assert_eq!(d.push(0xe0), Ok(None));
        assert_eq!(d.push(0xe1), Err(DecodeError::MalformedSequence));
        assert_eq!(d.push(0x00), Err(DecodeError::UnsupportedCode));
        assert_eq!(d.push(0x1e), Ok(Some(KeyEvent { key: Key::A, transition: Transition::Press })));
    }
    #[test]
    fn print_screen_fake_shift_and_pause() {
        let mut d = Decoder::new();
        for b in [0xe0, 0x2a, 0xe0] {
            assert_eq!(d.push(b), Ok(None));
        }
        assert_eq!(
            d.push(0x37),
            Ok(Some(KeyEvent { key: Key::PrintScreen, transition: Transition::Press }))
        );
        for b in [0xe1, 0x1d, 0x45, 0xe1, 0x9d] {
            assert_eq!(d.push(b), Ok(None));
        }
        assert_eq!(
            d.push(0xc5),
            Ok(Some(KeyEvent { key: Key::Pause, transition: Transition::Press }))
        );
        assert_eq!(d.push(0xe1), Ok(None));
        assert_eq!(d.push(0x7f), Err(DecodeError::MalformedSequence));
    }
    #[test]
    fn mouse_packets_signed_and_partial() {
        let mut d = MouseDecoder::new();
        assert_eq!(d.push(0x38), Ok(None)); // x and y sign set
        assert_eq!(d.push(0xfb), Ok(None));
        let clear = Buttons { left: false, right: false, middle: false };
        assert_eq!(d.push(0xfd), Ok(Some(PointerEvent { dx: -5, dy: 3, buttons: clear })));
        assert_eq!(d.push(0x0f), Ok(None)); // all physical buttons
        assert_eq!(d.push(0), Ok(None));
        assert_eq!(
            d.push(0),
            Ok(Some(PointerEvent {
                dx: 0,
                dy: 0,
                buttons: Buttons { left: true, right: true, middle: true }
            }))
        );
    }
    #[test]
    fn mouse_invalid_header_and_overflow() {
        let mut d = MouseDecoder::new();
        for b in [0, 0x48, 0x88, 0xc8] {
            assert_eq!(d.push(b), Err(DecodeError::MalformedSequence));
        }
        assert_eq!(d.push(0x08), Ok(None)); // recovery on new valid header
        assert_eq!(d.push(0), Ok(None));
        assert!(d.push(0).unwrap().is_some());
    }
}
