//! Physical keys: the W3C `code` names a viewer sends ("KeyA", "ShiftLeft"), and the key each
//! one is on the host's system.

/// One key: its W3C code, its Linux evdev code, its macOS virtual key code, its Windows virtual
/// key. [`NONE`] where a system has no such key.
struct Key {
    code: &'static str,
    evdev: u16,
    mac: u16,
    win: u16,
}

const fn k(code: &'static str, evdev: u16, mac: u16, win: u16) -> Key {
    Key { code, evdev, mac, win }
}

const NONE: u16 = 0xFFFF;

#[rustfmt::skip]
const KEYS: &[Key] = &[
    k("Escape", 1, 0x35, 0x1B),
    k("Digit1", 2, 0x12, 0x31), k("Digit2", 3, 0x13, 0x32), k("Digit3", 4, 0x14, 0x33),
    k("Digit4", 5, 0x15, 0x34), k("Digit5", 6, 0x17, 0x35), k("Digit6", 7, 0x16, 0x36),
    k("Digit7", 8, 0x1A, 0x37), k("Digit8", 9, 0x1C, 0x38), k("Digit9", 10, 0x19, 0x39),
    k("Digit0", 11, 0x1D, 0x30),
    k("Minus", 12, 0x1B, 0xBD), k("Equal", 13, 0x18, 0xBB), k("Backspace", 14, 0x33, 0x08),
    k("Tab", 15, 0x30, 0x09),
    k("KeyQ", 16, 0x0C, 0x51), k("KeyW", 17, 0x0D, 0x57), k("KeyE", 18, 0x0E, 0x45),
    k("KeyR", 19, 0x0F, 0x52), k("KeyT", 20, 0x11, 0x54), k("KeyY", 21, 0x10, 0x59),
    k("KeyU", 22, 0x20, 0x55), k("KeyI", 23, 0x22, 0x49), k("KeyO", 24, 0x1F, 0x4F),
    k("KeyP", 25, 0x23, 0x50),
    k("BracketLeft", 26, 0x21, 0xDB), k("BracketRight", 27, 0x1E, 0xDD), k("Enter", 28, 0x24, 0x0D),
    k("ControlLeft", 29, 0x3B, 0xA2),
    k("KeyA", 30, 0x00, 0x41), k("KeyS", 31, 0x01, 0x53), k("KeyD", 32, 0x02, 0x44),
    k("KeyF", 33, 0x03, 0x46), k("KeyG", 34, 0x05, 0x47), k("KeyH", 35, 0x04, 0x48),
    k("KeyJ", 36, 0x26, 0x4A), k("KeyK", 37, 0x28, 0x4B), k("KeyL", 38, 0x25, 0x4C),
    k("Semicolon", 39, 0x29, 0xBA), k("Quote", 40, 0x27, 0xDE), k("Backquote", 41, 0x32, 0xC0),
    k("ShiftLeft", 42, 0x38, 0xA0), k("Backslash", 43, 0x2A, 0xDC),
    k("KeyZ", 44, 0x06, 0x5A), k("KeyX", 45, 0x07, 0x58), k("KeyC", 46, 0x08, 0x43),
    k("KeyV", 47, 0x09, 0x56), k("KeyB", 48, 0x0B, 0x42), k("KeyN", 49, 0x2D, 0x4E),
    k("KeyM", 50, 0x2E, 0x4D),
    k("Comma", 51, 0x2B, 0xBC), k("Period", 52, 0x2F, 0xBE), k("Slash", 53, 0x2C, 0xBF),
    k("ShiftRight", 54, 0x3C, 0xA1), k("NumpadMultiply", 55, 0x43, 0x6A), k("AltLeft", 56, 0x3A, 0xA4),
    k("Space", 57, 0x31, 0x20), k("CapsLock", 58, 0x39, 0x14),
    k("F1", 59, 0x7A, 0x70), k("F2", 60, 0x78, 0x71), k("F3", 61, 0x63, 0x72), k("F4", 62, 0x76, 0x73),
    k("F5", 63, 0x60, 0x74), k("F6", 64, 0x61, 0x75), k("F7", 65, 0x62, 0x76), k("F8", 66, 0x64, 0x77),
    k("F9", 67, 0x65, 0x78), k("F10", 68, 0x6D, 0x79),
    k("NumLock", 69, 0x47, 0x90), k("ScrollLock", 70, NONE, 0x91),
    k("Numpad7", 71, 0x59, 0x67), k("Numpad8", 72, 0x5B, 0x68), k("Numpad9", 73, 0x5C, 0x69),
    k("NumpadSubtract", 74, 0x4E, 0x6D),
    k("Numpad4", 75, 0x56, 0x64), k("Numpad5", 76, 0x57, 0x65), k("Numpad6", 77, 0x58, 0x66),
    k("NumpadAdd", 78, 0x45, 0x6B),
    k("Numpad1", 79, 0x53, 0x61), k("Numpad2", 80, 0x54, 0x62), k("Numpad3", 81, 0x55, 0x63),
    k("Numpad0", 82, 0x52, 0x60), k("NumpadDecimal", 83, 0x41, 0x6E),
    k("IntlBackslash", 86, 0x0A, 0xE2), k("F11", 87, 0x67, 0x7A), k("F12", 88, 0x6F, 0x7B),
    k("NumpadEnter", 96, 0x4C, 0x0D), k("ControlRight", 97, 0x3E, 0xA3), k("NumpadDivide", 98, 0x4B, 0x6F),
    k("PrintScreen", 99, NONE, 0x2C), k("AltRight", 100, 0x3D, 0xA5),
    k("Home", 102, 0x73, 0x24), k("ArrowUp", 103, 0x7E, 0x26), k("PageUp", 104, 0x74, 0x21),
    k("ArrowLeft", 105, 0x7B, 0x25), k("ArrowRight", 106, 0x7C, 0x27), k("End", 107, 0x77, 0x23),
    k("ArrowDown", 108, 0x7D, 0x28), k("PageDown", 109, 0x79, 0x22), k("Insert", 110, 0x72, 0x2D),
    k("Delete", 111, 0x75, 0x2E),
    k("AudioVolumeMute", 113, 0x4A, 0xAD), k("AudioVolumeDown", 114, 0x49, 0xAE), k("AudioVolumeUp", 115, 0x48, 0xAF),
    k("NumpadEqual", 117, 0x51, NONE), k("Pause", 119, NONE, 0x13),
    k("MetaLeft", 125, 0x37, 0x5B), k("MetaRight", 126, 0x36, 0x5C), k("ContextMenu", 127, 0x6E, 0x5D),
    k("MediaTrackNext", 163, NONE, 0xB0), k("MediaPlayPause", 164, NONE, 0xB3),
    k("MediaTrackPrevious", 165, NONE, 0xB1), k("MediaStop", 166, NONE, 0xB2),
    k("F13", 183, 0x69, 0x7C), k("F14", 184, 0x6B, 0x7D), k("F15", 185, 0x71, 0x7E), k("F16", 186, 0x6A, 0x7F),
    k("F17", 187, 0x40, 0x80), k("F18", 188, 0x4F, 0x81), k("F19", 189, 0x50, 0x82), k("F20", 190, 0x5A, 0x83),
    k("F21", 191, NONE, 0x84), k("F22", 192, NONE, 0x85), k("F23", 193, NONE, 0x86), k("F24", 194, NONE, 0x87),
];

fn find(code: &str) -> Option<&'static Key> {
    // winit names the logo keys "Super…"; W3C names them "Meta…".
    let code = match code {
        "SuperLeft" | "OSLeft" => "MetaLeft",
        "SuperRight" | "OSRight" => "MetaRight",
        other => other,
    };
    KEYS.iter().find(|k| k.code == code)
}

/// The Linux evdev code of a key.
pub fn evdev(code: &str) -> Option<u16> {
    find(code).map(|k| k.evdev).filter(|&c| c != NONE)
}

/// The macOS virtual key code of a key.
pub fn mac(code: &str) -> Option<u16> {
    find(code).map(|k| k.mac).filter(|&c| c != NONE)
}

/// The Windows virtual key of a key.
pub fn windows(code: &str) -> Option<u16> {
    find(code).map(|k| k.win).filter(|&c| c != NONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_listed_once() {
        let mut codes: Vec<_> = KEYS.iter().map(|k| k.code).collect();
        codes.sort();
        let n = codes.len();
        codes.dedup();
        assert_eq!(codes.len(), n);
        let mut evdev: Vec<_> = KEYS.iter().map(|k| k.evdev).collect();
        evdev.sort();
        evdev.dedup();
        assert_eq!(evdev.len(), n, "two keys share an evdev code");
    }

    #[test]
    fn common_keys_map() {
        assert_eq!(evdev("KeyA"), Some(30));
        assert_eq!(mac("KeyA"), Some(0));
        assert_eq!(windows("KeyA"), Some(0x41));
        assert_eq!(evdev("SuperLeft"), Some(125));
        assert_eq!(mac("ScrollLock"), None);
        assert_eq!(evdev("NoSuchKey"), None);
    }
}
