//! The viewer's mouse and keyboard, played on the host.
//!
//! - Windows, macOS, X11: enigo (SendInput, CGEvent, XTest).
//! - wlroots compositors: Mothr's own virtual pointer on the streamed output ([`crate::wlr`])
//!   and virtual keyboard ([`crate::wlkeys`]).
//! - GNOME, KDE: the portal session that also gives the picture ([`crate::portal`]).

use crate::capture::Area;
use crate::proto::{Input, MouseButton};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Keyboard as _, Mouse as _, Settings};

/// Plays input; releases whatever it holds down when dropped.
pub struct Injector {
    way: Way,
    area: Area,
    keys: Vec<String>,
    buttons: Vec<MouseButton>,
}

enum Way {
    Enigo(Box<Enigo>),
    #[cfg(target_os = "linux")]
    Wlr { pointer: Box<crate::wlr::Pointer>, keyboard: Option<Box<crate::wlkeys::Keyboard>> },
    #[cfg(target_os = "linux")]
    Portal(std::sync::Arc<crate::portal::Session>),
}

fn enigo() -> anyhow::Result<Box<Enigo>> {
    Enigo::new(&Settings { release_keys_when_dropped: true, ..Default::default() }).map(Box::new).map_err(|e| anyhow::anyhow!("can't send mouse and keyboard input here: {e}"))
}

impl Injector {
    /// For the system's own input (enigo).
    pub fn system(area: Area) -> anyhow::Result<Self> {
        Ok(Self { way: Way::Enigo(enigo()?), area, keys: vec![], buttons: vec![] })
    }

    /// On a wlroots compositor, on the output named `display`.
    #[cfg(target_os = "linux")]
    pub fn wlroots(display: Option<&str>, area: Area) -> anyhow::Result<Self> {
        let pointer = Box::new(crate::wlr::Pointer::open(display)?);
        let keyboard = crate::wlkeys::Keyboard::open().map_err(|e| tracing::warn!("screen: no keyboard: {e:#}")).ok().map(Box::new);
        Ok(Self { way: Way::Wlr { pointer, keyboard }, area, keys: vec![], buttons: vec![] })
    }

    #[cfg(target_os = "linux")]
    pub fn portal(session: std::sync::Arc<crate::portal::Session>, area: Area) -> Self {
        Self { way: Way::Portal(session), area, keys: vec![], buttons: vec![] }
    }

    /// What it can't play, in words for the viewer.
    pub fn problem(&self) -> Option<String> {
        match &self.way {
            #[cfg(target_os = "linux")]
            Way::Wlr { keyboard: None, .. } => Some("Its desktop takes the mouse but no keyboard from other programs.".into()),
            _ => None,
        }
    }

    pub fn play(&mut self, input: &Input) -> anyhow::Result<()> {
        match input {
            Input::Key { code, down } => {
                if *down {
                    if self.keys.contains(code) {
                        // A held key repeating. Linux desktops repeat held keys themselves.
                        if cfg!(target_os = "linux") {
                            return Ok(());
                        }
                    } else {
                        self.keys.push(code.clone());
                    }
                } else {
                    self.keys.retain(|k| k != code);
                }
            }
            Input::Button { button, down } => {
                if *down {
                    if !self.buttons.contains(button) {
                        self.buttons.push(*button);
                    }
                } else {
                    self.buttons.retain(|b| b != button);
                }
            }
            _ => {}
        }
        self.send(input)
    }

    fn send(&mut self, input: &Input) -> anyhow::Result<()> {
        let area = self.area;
        match &mut self.way {
            Way::Enigo(e) => enigo_play(e, area, input),
            #[cfg(target_os = "linux")]
            Way::Wlr { pointer, keyboard } => match input {
                Input::Move { x, y } => pointer.move_to(*x, *y),
                Input::Button { button, down } => pointer.button(linux_button(*button), *down),
                Input::Scroll { dx, dy } => pointer.scroll(*dx, *dy),
                Input::Key { code, down } => match (keyboard, crate::keys::evdev(code)) {
                    (Some(k), Some(key)) => k.key(key, *down),
                    _ => Ok(()),
                },
            },
            #[cfg(target_os = "linux")]
            Way::Portal(s) => match input {
                Input::Move { x, y } => s.move_to(*x, *y),
                Input::Button { button, down } => s.button(linux_button(*button), *down),
                Input::Scroll { dx, dy } => s.scroll(*dx, *dy),
                Input::Key { code, down } => match crate::keys::evdev(code) {
                    Some(k) => s.key(k, *down),
                    None => Ok(()),
                },
            },
        }
    }

    /// Let go of every key and button held down (the viewer lost focus or left).
    pub fn release_all(&mut self) {
        for code in std::mem::take(&mut self.keys) {
            let _ = self.send(&Input::Key { code, down: false });
        }
        for button in std::mem::take(&mut self.buttons) {
            let _ = self.send(&Input::Button { button, down: false });
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        self.release_all();
    }
}

#[cfg(target_os = "linux")]
fn linux_button(b: MouseButton) -> u32 {
    match b {
        MouseButton::Left => 0x110,
        MouseButton::Right => 0x111,
        MouseButton::Middle => 0x112,
        MouseButton::Back => 0x113,
        MouseButton::Forward => 0x114,
    }
}

fn enigo_play(e: &mut Enigo, area: Area, input: &Input) -> anyhow::Result<()> {
    let err = |e: enigo::InputError| anyhow::anyhow!("input: {e}");
    match input {
        Input::Move { x, y } => {
            let px = area.x + (x.clamp(0.0, 1.0) * (area.width.saturating_sub(1)) as f32).round() as i32;
            let py = area.y + (y.clamp(0.0, 1.0) * (area.height.saturating_sub(1)) as f32).round() as i32;
            e.move_mouse(px, py, Coordinate::Abs).map_err(err)
        }
        Input::Button { button, down } => {
            let b = match button {
                MouseButton::Left => Button::Left,
                MouseButton::Right => Button::Right,
                MouseButton::Middle => Button::Middle,
                MouseButton::Back => Button::Back,
                MouseButton::Forward => Button::Forward,
            };
            e.button(b, if *down { Direction::Press } else { Direction::Release }).map_err(err)
        }
        Input::Scroll { dx, dy } => {
            let (dx, dy) = (dx.round() as i32, dy.round() as i32);
            if dy != 0 {
                e.scroll(dy, Axis::Vertical).map_err(err)?;
            }
            if dx != 0 {
                e.scroll(dx, Axis::Horizontal).map_err(err)?;
            }
            Ok(())
        }
        Input::Key { code, down } => {
            let dir = if *down { Direction::Press } else { Direction::Release };
            #[cfg(windows)]
            let sent = crate::keys::windows(code).map(|vk| e.key(enigo::Key::Other(vk as u32), dir));
            #[cfg(target_os = "macos")]
            let sent = crate::keys::mac(code).map(|k| e.raw(k, dir));
            // X11 and xkb keycodes are evdev's plus 8.
            #[cfg(not(any(windows, target_os = "macos")))]
            let sent = crate::keys::evdev(code).map(|k| e.raw(k + 8, dir));
            match sent {
                Some(r) => r.map_err(err),
                None => Ok(()),
            }
        }
    }
}
