//! Which window the user is in, and opening ours without taking its place.

/// The window in front, on macOS the app. Only good for comparing. `None` if
/// nobody tells: under Wayland, apps don't learn about each other.
#[cfg(target_os = "macos")]
pub fn in_front() -> Option<u64> {
    use super::Platform as _;
    let pid = super::current().frontmost_app_pid()?;
    u64::try_from(pid).ok()
}

#[cfg(windows)]
pub fn in_front() -> Option<u64> {
    // SAFETY: takes nothing and returns a number that is only compared.
    let window = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    (!window.is_null()).then_some(window as u64)
}

/// Whether every key is up, as far as the system tells.
#[cfg(target_os = "linux")]
pub fn all_keys_are_up() -> bool {
    use super::Platform as _;
    super::current().keys_released()
}

/// macOS only tells an app that may read the keyboard which keys are down, but
/// any app when the last one went down. This is false for a moment after that,
/// about as long as a quick press lasts.
#[cfg(target_os = "macos")]
pub fn all_keys_are_up() -> bool {
    seconds_since_a_key() > 0.05
}

#[cfg(target_os = "macos")]
fn seconds_since_a_key() -> f64 {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        safe fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    /// `kCGEventSourceStateCombinedSessionState`, the whole session.
    const SESSION: i32 = 0;
    /// `kCGEventKeyDown`.
    const KEY_DOWN: u32 = 10;
    CGEventSourceSecondsSinceLastEventType(SESSION, KEY_DOWN)
}

/// [`super::Platform::keys_released`] only asks for the modifiers here, the
/// ones that change a keystroke.
#[cfg(windows)]
pub fn all_keys_are_up() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_BACK};
    // The codes before that are the buttons of the mouse.
    (i32::from(VK_BACK)..0xFF).all(|key| {
        // SAFETY: takes any key code. Negative while the key is down.
        unsafe { GetAsyncKeyState(key) >= 0 }
    })
}

/// Our own window.
#[cfg(target_os = "macos")]
pub struct OurWindow;

#[cfg(target_os = "macos")]
impl OurWindow {
    pub fn of(_: &eframe::CreationContext<'_>) -> Self {
        Self
    }

    /// Whether it gets the focus when it is shown next. macOS doesn't move the
    /// focus from an app that is in use just because another one shows a
    /// window.
    pub fn wants_focus(&self, _wants: bool) {}

    /// winit does it.
    pub fn take_focus(&self) {}

    /// winit knows.
    pub fn is_in_front(&self) -> Option<bool> {
        None
    }
}

/// Our own window.
#[cfg(windows)]
pub struct OurWindow(pub(super) Option<std::num::NonZeroIsize>);

#[cfg(windows)]
impl OurWindow {
    pub fn of(app: &eframe::CreationContext<'_>) -> Self {
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
        Self(match app.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Some(handle.hwnd),
            _ => None,
        })
    }

    /// Whether it gets the focus when it is shown next. The window library
    /// shows it with `SW_SHOW`, which asks for the focus, but not if the
    /// window can already be seen. So without the focus it is shown here.
    pub fn wants_focus(&self, wants: bool) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNA};
        if let (Some(window), false) = (self.0, wants) {
            // SAFETY: our window lives as long as the app, and its thread is
            // the one that calls this.
            unsafe { ShowWindow(window.get() as _, SW_SHOWNA) };
        }
    }

    /// winit does it.
    pub fn take_focus(&self) {}

    /// winit knows.
    pub fn is_in_front(&self) -> Option<bool> {
        None
    }
}

#[cfg(target_os = "linux")]
pub use x11::{in_front, OurWindow};

#[cfg(target_os = "linux")]
mod x11 {
    use anyhow::Context as _;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection;
    use x11rb::errors::ReplyError;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, PropMode, Window,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::CURRENT_TIME;

    pub fn in_front() -> Option<u64> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return None;
        }
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        active(&conn, root).ok().flatten().map(u64::from)
    }

    fn active(conn: &RustConnection, root: Window) -> Result<Option<Window>, ReplyError> {
        let name = atom(conn, b"_NET_ACTIVE_WINDOW")?;
        let reply = conn
            .get_property(false, root, name, AtomEnum::WINDOW, 0, 1)?
            .reply()?;
        let told = reply.value32().and_then(|mut windows| windows.next());
        Ok(told.filter(|window| *window != x11rb::NONE))
    }

    fn atom(conn: &RustConnection, name: &[u8]) -> Result<u32, ReplyError> {
        Ok(conn.intern_atom(false, name)?.reply()?.atom)
    }

    /// Our own window. `None` under Wayland, where the desktop alone decides
    /// who gets the focus.
    pub struct OurWindow(Option<Window>);

    impl OurWindow {
        pub fn of(window: &impl HasWindowHandle) -> Self {
            Self(match window.window_handle().map(|handle| handle.as_raw()) {
                Ok(RawWindowHandle::Xlib(handle)) => Window::try_from(handle.window).ok(),
                Ok(RawWindowHandle::Xcb(handle)) => Some(handle.window.get()),
                _ => None,
            })
        }

        /// Whether it gets the focus when it is shown next.
        pub fn wants_focus(&self, wants: bool) {
            let Some(window) = self.0 else {
                return;
            };
            if let Err(error) = tell_window_manager(window, wants) {
                tracing::warn!(%error, "the window manager wasn't told about the focus");
            }
        }

        /// Give it the focus, if it is shown already.
        pub fn take_focus(&self) {
            let Some(window) = self.0 else {
                return;
            };
            if let Err(error) = activate(window) {
                tracing::warn!(%error, "the window manager wasn't asked for the focus");
            }
        }

        pub fn is_in_front(&self) -> Option<bool> {
            let window = u64::from(self.0?);
            in_front().map(|front| front == window)
        }
    }

    /// Only the window manager can do this. Some of them doubt that an app
    /// may, so the message says that the user wants it (2).
    fn activate(window: Window) -> anyhow::Result<()> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots.get(screen).context("no screen")?.root;
        let name = atom(&conn, b"_NET_ACTIVE_WINDOW")?;
        let message = ClientMessageEvent::new(32, window, name, [2, CURRENT_TIME, 0, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        conn.send_event(false, root, mask, message)?.check()?;
        Ok(())
    }

    /// A window that the user has done nothing for has the time 0, and window
    /// managers show it without giving it the focus.
    fn tell_window_manager(window: Window, wants: bool) -> anyhow::Result<()> {
        let (conn, _) = x11rb::connect(None)?;
        let name = atom(&conn, b"_NET_WM_USER_TIME")?;
        let change = if wants {
            conn.delete_property(window, name)?
        } else {
            conn.change_property32(PropMode::REPLACE, window, name, AtomEnum::CARDINAL, &[0])?
        };
        // Our window is shown over another connection, which must come second.
        change.check()?;
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn macos_says_when_a_key_was_pressed() {
        let seconds = super::seconds_since_a_key();
        assert!(seconds.is_finite() && seconds >= 0.0, "{seconds}");
        println!("MACOS: the last key {seconds:.0} s ago");
    }
}
