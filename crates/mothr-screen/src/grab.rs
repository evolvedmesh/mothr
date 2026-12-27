//! The keys the system keeps for itself (Super, Alt+Tab, a tiling desktop's shortcuts), for the
//! viewer while it controls another computer.
//!
//! | | how |
//! | --- | --- |
//! | Wayland | the compositor stops its shortcuts for the window (`keyboard-shortcuts-inhibit`) |
//! | X11 | a keyboard grab, while the pointer is in the window |
//! | Windows | a low-level keyboard hook that hands every key to the viewer |
//! | macOS | nothing: macOS keeps Cmd+Tab and its other system shortcuts |

use winit::window::Window;

/// Takes the system's shortcuts and gives them back; [`Grab::none`] where that isn't possible.
pub struct Grab {
    way: Way,
    on: bool,
}

enum Way {
    None,
    #[cfg(target_os = "linux")]
    Wayland(Box<wayland::Inhibit>),
    #[cfg(target_os = "linux")]
    X11(Box<x11::Keyboard>),
    #[cfg(windows)]
    Windows(windows::Hook),
}

impl Grab {
    pub fn none() -> Self {
        Self { way: Way::None, on: false }
    }

    /// For `window`. On Windows, `keys` hears every key (its scan code, and whether it went
    /// down) while the grab is on; elsewhere keys keep coming as window events.
    pub fn new(window: &Window, keys: impl Fn(u32, bool) + Send + 'static) -> Self {
        #[cfg(target_os = "linux")]
        let way = {
            let _ = keys;
            use winit::raw_window_handle::{HasDisplayHandle as _, HasWindowHandle as _, RawDisplayHandle, RawWindowHandle};
            match (window.display_handle().map(|h| h.as_raw()), window.window_handle().map(|h| h.as_raw())) {
                (Ok(RawDisplayHandle::Wayland(d)), Ok(RawWindowHandle::Wayland(w))) => wayland::Inhibit::new(d.display.as_ptr(), w.surface.as_ptr()).map(|i| Way::Wayland(Box::new(i))),
                (Ok(RawDisplayHandle::Xlib(d)), Ok(RawWindowHandle::Xlib(w))) => match d.display {
                    Some(display) => x11::Keyboard::new(display.as_ptr(), w.window).map(|k| Way::X11(Box::new(k))),
                    None => Err(anyhow::anyhow!("no X display")),
                },
                _ => Err(anyhow::anyhow!("a window of another kind")),
            }
        };
        #[cfg(windows)]
        let way = {
            let _ = window;
            windows::Hook::new(keys).map(Way::Windows)
        };
        #[cfg(not(any(windows, target_os = "linux")))]
        let way = {
            let _ = (window, keys);
            Ok::<_, anyhow::Error>(Way::None)
        };
        let way = way.unwrap_or_else(|e| {
            tracing::warn!("view: this computer keeps its own shortcuts: {e:#}");
            Way::None
        });
        Self { way, on: false }
    }

    /// Whether the grab holds the keyboard even when another window is used, so it must end
    /// when the pointer leaves.
    pub fn follows_pointer(&self) -> bool {
        #[cfg(target_os = "linux")]
        return matches!(self.way, Way::X11(_));
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Whether it can take the system's shortcuts at all.
    pub fn works(&self) -> bool {
        !matches!(self.way, Way::None)
    }

    pub fn set(&mut self, on: bool) {
        if self.on == on {
            return;
        }
        let done = match &mut self.way {
            Way::None => return,
            #[cfg(target_os = "linux")]
            Way::Wayland(w) => w.set(on),
            #[cfg(target_os = "linux")]
            Way::X11(k) => k.set(on),
            #[cfg(windows)]
            Way::Windows(h) => {
                h.set(on);
                true
            }
        };
        self.on = on && done;
    }
}

#[cfg(target_os = "linux")]
mod wayland {
    use anyhow::Context as _;
    use std::ffi::c_void;
    use wayland_client::backend::{Backend, ObjectId};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_registry, wl_seat, wl_surface};
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, delegate_noop};
    use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Manager, zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1 as Inhibitor};

    struct State;

    /// On the window's own connection, with a queue of its own.
    pub struct Inhibit {
        conn: Connection,
        queue: EventQueue<State>,
        manager: Manager,
        seat: wl_seat::WlSeat,
        surface: wl_surface::WlSurface,
        inhibitor: Option<Inhibitor>,
    }

    impl Inhibit {
        /// `display` and `surface` are winit's, which outlive this.
        pub fn new(display: *mut c_void, surface: *mut c_void) -> anyhow::Result<Self> {
            // SAFETY: the window's own live wl_display.
            let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
            let (globals, queue) = registry_queue_init::<State>(&conn)?;
            let qh = queue.handle();
            let manager = globals.bind(&qh, 1..=1, ()).context("the compositor doesn't let a window take its shortcuts")?;
            let seat = globals.bind(&qh, 1..=1, ())?;
            // SAFETY: the window's own live wl_surface.
            let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface.cast()) }?;
            let surface = wl_surface::WlSurface::from_id(&conn, id)?;
            Ok(Self { conn, queue, manager, seat, surface, inhibitor: None })
        }

        pub fn set(&mut self, on: bool) -> bool {
            if let Some(i) = self.inhibitor.take() {
                i.destroy();
            }
            if on {
                self.inhibitor = Some(self.manager.inhibit_shortcuts(&self.surface, &self.seat, &self.queue.handle(), ()));
            }
            let _ = self.queue.dispatch_pending(&mut State);
            self.conn.flush().is_ok()
        }
    }

    impl Drop for Inhibit {
        fn drop(&mut self) {
            self.set(false);
            self.manager.destroy();
            let _ = self.conn.flush();
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
    }
    delegate_noop!(State: Manager);
    delegate_noop!(State: ignore Inhibitor);
    delegate_noop!(State: ignore wl_seat::WlSeat);
}

#[cfg(target_os = "linux")]
mod x11 {
    use std::ffi::c_void;
    use x11_dl::xlib;

    /// On the window's own connection: a grab's keys go to the program that made it.
    pub struct Keyboard {
        lib: xlib::Xlib,
        display: *mut xlib::Display,
        window: xlib::Window,
    }

    impl Keyboard {
        /// `display` is winit's, which outlives this.
        pub fn new(display: *mut c_void, window: xlib::Window) -> anyhow::Result<Self> {
            Ok(Self { lib: xlib::Xlib::open()?, display: display.cast(), window })
        }

        pub fn set(&mut self, on: bool) -> bool {
            // SAFETY: the window's own live connection, used from its thread.
            unsafe {
                let ok = if on {
                    (self.lib.XGrabKeyboard)(self.display, self.window, xlib::True, xlib::GrabModeAsync, xlib::GrabModeAsync, xlib::CurrentTime) == xlib::GrabSuccess
                } else {
                    (self.lib.XUngrabKeyboard)(self.display, xlib::CurrentTime);
                    true
                };
                (self.lib.XFlush)(self.display);
                ok
            }
        }
    }

    impl Drop for Keyboard {
        fn drop(&mut self) {
            self.set(false);
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN};

    type Keys = Box<dyn Fn(u32, bool) + Send>;
    /// A hook is a plain function: what it needs is here. One viewer a process.
    static KEYS: Mutex<Option<Keys>> = Mutex::new(None);
    static ON: AtomicBool = AtomicBool::new(false);

    /// Installed for as long as the window is open, taking keys only while it is on. Windows
    /// calls it on the thread that installed it, the window's, as it waits for messages.
    pub struct Hook(HHOOK);

    impl Hook {
        pub fn new(keys: impl Fn(u32, bool) + Send + 'static) -> anyhow::Result<Self> {
            *KEYS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(keys));
            // SAFETY: `hook` has the signature Windows calls, in this program's own module.
            let h = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0) };
            anyhow::ensure!(!h.is_null(), "{}", std::io::Error::last_os_error());
            Ok(Self(h))
        }

        pub fn set(&self, on: bool) {
            ON.store(on, Ordering::Relaxed);
        }
    }

    impl Drop for Hook {
        fn drop(&mut self) {
            ON.store(false, Ordering::Relaxed);
            // SAFETY: installed in `new`, removed once.
            unsafe { UnhookWindowsHookEx(self.0) };
        }
    }

    unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && ON.load(Ordering::Relaxed) {
            // SAFETY: for HC_ACTION, lparam points at the key's record for this call.
            let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            let scan = key.scanCode | if key.flags & LLKHF_EXTENDED != 0 { 0xE000 } else { 0 };
            if let Ok(keys) = KEYS.lock()
                && let Some(keys) = keys.as_ref()
            {
                keys(scan, matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN));
                return 1;
            }
        }
        // SAFETY: passing the call on, as every hook must.
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }
}
