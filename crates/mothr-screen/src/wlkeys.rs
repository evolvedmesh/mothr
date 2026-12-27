//! A keyboard of Mothr's own on a wlroots compositor (`zwp_virtual_keyboard_v1`), for the
//! viewer's keys.
//!
//! It types physical keys the way a real keyboard does: every key is sent, modifiers included
//! (a program that watches for Shift, or a compositor that acts on a tap of Super, needs the key
//! itself), followed by the modifiers they add up to. The keymap is the seat's, so the host's
//! layout applies; a seat without a keyboard (a computer with none plugged in) gets the system's
//! default one.

use anyhow::Context as _;
use std::os::fd::{AsFd as _, OwnedFd};
use std::time::Instant;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_keyboard, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, WEnum, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Manager, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as VirtualKeyboard};
use xkbcommon::xkb;

/// xkb's keycodes are evdev's plus this.
const XKB_OFFSET: u32 = 8;
const NUM_LOCK: u32 = 69;

#[derive(Default)]
struct State {
    keyboard: Option<wl_keyboard::WlKeyboard>,
    keymap: Option<(OwnedFd, u32)>,
}

pub struct Keyboard {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    keyboard: VirtualKeyboard,
    keys: xkb::State,
    /// The modifiers and layout last sent.
    sent: Option<[u32; 4]>,
    started: Instant,
}

// SAFETY: the Wayland and xkb objects are used only from the input thread that owns this.
unsafe impl Send for Keyboard {}

impl Keyboard {
    pub fn open() -> anyhow::Result<Self> {
        let conn = Connection::connect_to_env().context("couldn't reach the Wayland compositor")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let mut state = State::default();
        let manager: Manager = globals.bind(&qh, 1..=1, ()).context("the compositor doesn't offer a virtual keyboard")?;
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=5, ()).context("the compositor has no seat")?;
        // What the seat can do, then its keyboard's keymap.
        queue.roundtrip(&mut state)?;
        queue.roundtrip(&mut state)?;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = state.keymap.take().and_then(|(fd, size)| read(&context, fd, size)).filter(usable);
        if keymap.is_none() {
            tracing::info!("screen: the seat has no keymap to follow, typing with the system's default layout");
        }
        let keymap = keymap.or_else(|| xkb::Keymap::new_from_names(&context, "", "", "", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)).context("no keyboard layout to type with")?;
        if let Some(k) = state.keyboard.take()
            && k.version() >= 3
        {
            k.release();
        }
        let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());
        let (file, size) = share(&keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1))?;
        keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1.into(), file.as_fd(), size);
        let mut keys = xkb::State::new(&keymap);
        // Number keys on the pad type numbers, as on nearly every desktop.
        keys.update_key((NUM_LOCK + XKB_OFFSET).into(), xkb::KeyDirection::Down);
        keys.update_key((NUM_LOCK + XKB_OFFSET).into(), xkb::KeyDirection::Up);
        let mut me = Self { conn, queue, state, keyboard, keys, sent: None, started: Instant::now() };
        me.send_modifiers();
        // The compositor refuses the keyboard here, if it does.
        me.queue.roundtrip(&mut me.state).context("the compositor refused a virtual keyboard")?;
        Ok(me)
    }

    /// Press or release a key by its evdev code.
    pub fn key(&mut self, evdev: u16, down: bool) -> anyhow::Result<()> {
        self.keyboard.key(self.started.elapsed().as_millis() as u32, evdev as u32, down as u32);
        self.keys.update_key((evdev as u32 + XKB_OFFSET).into(), if down { xkb::KeyDirection::Down } else { xkb::KeyDirection::Up });
        self.send_modifiers();
        // Read what the compositor says (nothing Mothr needs) so its side never fills up.
        self.queue.dispatch_pending(&mut self.state)?;
        if let Some(guard) = self.queue.prepare_read() {
            let _ = guard.read();
        }
        Ok(self.conn.flush()?)
    }

    fn send_modifiers(&mut self) {
        let now = [
            self.keys.serialize_mods(xkb::STATE_MODS_DEPRESSED),
            self.keys.serialize_mods(xkb::STATE_MODS_LATCHED),
            self.keys.serialize_mods(xkb::STATE_MODS_LOCKED),
            self.keys.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE),
        ];
        if self.sent != Some(now) {
            self.keyboard.modifiers(now[0], now[1], now[2], now[3]);
            self.sent = Some(now);
        }
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.keyboard.destroy();
        let _ = self.conn.flush();
    }
}

fn read(context: &xkb::Context, fd: OwnedFd, size: u32) -> Option<xkb::Keymap> {
    // SAFETY: the compositor hands over a keymap of `size` bytes, mapped privately.
    unsafe { xkb::Keymap::new_from_fd(context, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) }.ok().flatten()
}

/// Whether a keymap has the keys of a real keyboard where they belong. The seat's is the one of
/// whatever typed last, and tools that type text (wtype, an on-screen keyboard) bring keymaps
/// with keys only for what they type.
fn usable(keymap: &xkb::Keymap) -> bool {
    let sym = |evdev: u32| keymap.key_get_syms_by_level((evdev + XKB_OFFSET).into(), 0, 0).first().map_or(0, |s| s.raw());
    sym(28) == xkb::keysyms::KEY_Return && sym(103) == xkb::keysyms::KEY_Up && [30, 57].into_iter().all(|k| sym(k) != 0)
}

/// `text` in memory the compositor can read, NUL-terminated as the protocol wants.
fn share(text: &str) -> anyhow::Result<(OwnedFd, u32)> {
    use std::io::Write as _;
    use std::os::fd::FromRawFd as _;
    // SAFETY: a plain libc call, checked before the descriptor is used.
    let mut file = unsafe {
        let raw = libc::memfd_create(c"mothr-keymap".as_ptr(), libc::MFD_CLOEXEC);
        if raw < 0 {
            anyhow::bail!("memfd_create: {}", std::io::Error::last_os_error());
        }
        std::fs::File::from_raw_fd(raw)
    };
    file.write_all(text.as_bytes())?;
    file.write_all(&[0])?;
    Ok((file.into(), text.len() as u32 + 1))
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = event
            && c.contains(wl_seat::Capability::Keyboard)
            && state.keyboard.is_none()
        {
            state.keyboard = Some(seat.get_keyboard(qh, ()));
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } = event {
            state.keymap = Some((fd, size));
        }
    }
}

delegate_noop!(State: Manager);
delegate_noop!(State: VirtualKeyboard);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typing_tools_keymap_is_not_followed() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let layout = |l: &str| xkb::Keymap::new_from_names(&context, "evdev", "pc105", l, "", None, xkb::KEYMAP_COMPILE_NO_FLAGS);
        // No layouts installed (a bare build machine): nothing to check.
        let Some(us) = layout("us") else { return };
        assert!(usable(&us));
        assert!(layout("de").is_none_or(|k| usable(&k)));
        let odd = r#"xkb_keymap { xkb_keycodes "x" { minimum = 8; maximum = 10; <K1> = 9; <K2> = 10; }; xkb_types "x" { include "complete" }; xkb_compatibility "x" { include "complete" }; xkb_symbols "x" { key <K1> {[h]}; key <K2> {[i]}; }; };"#;
        let odd = xkb::Keymap::new_from_string(&context, odd.to_string(), xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("a keymap");
        assert!(!usable(&odd));
    }
}
