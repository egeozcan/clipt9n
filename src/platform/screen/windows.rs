//! Windows: an overlay of our own over a copy of the screen, and the text
//! recogniser of the system.
//!
//! `unsafe` is only in [`copy_screen`] and [`select_area`].

use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::System::UserProfile::GlobalizationPreferences;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows_sys::w;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::apart::run_apart;
use super::dragging::{pixels_from, rgb_from, Drag};
use crate::error::TranslateError;
use crate::platform::Platform as _;
use crate::screen_text::{
    languages, picture, Area, Engine, Grey, OcrLine, OcrWord, Quality, ReadControl, Rect, Rgb,
    ScreenAccess, ScreenTextError, Stage, System,
};

pub const SYSTEM: System = System::Windows;

/// How long the user may take to choose an area.
const CHOOSING: Duration = Duration::from_secs(120);

pub fn access() -> ScreenAccess {
    ScreenAccess::Allowed
}

pub fn request_access() {}

pub fn open_language_settings() -> Result<(), TranslateError> {
    crate::platform::current().open_path(std::path::Path::new("ms-settings:regionlanguage"))
}

/// The user's languages, the most wanted first.
pub fn system_languages() -> Vec<String> {
    codes_of(user_tags().into_iter())
}

fn user_tags() -> Vec<String> {
    let tags = GlobalizationPreferences::Languages();
    tags.map(|tags| tags.into_iter().map(|tag| tag.to_string()).collect())
        .unwrap_or_default()
}

fn codes_of(tags: impl Iterator<Item = String>) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    for code in tags.filter_map(|tag| languages::from_tag(&tag)) {
        if !codes.iter().any(|c| c == code) {
            codes.push(code.to_string());
        }
    }
    codes
}

/// The picture is only ever in memory.
pub fn sweep() {}

// ---------------------------------------------------------------- capture

pub struct Capture;

impl Capture {
    pub fn find() -> Result<Self, ScreenTextError> {
        Ok(Self)
    }

    /// The name of the tool, for the log.
    pub fn name(&self) -> &'static str {
        "overlay"
    }

    /// Let the user drag over an area. Returns its picture and the pixels per
    /// point there. The copy of the whole screen is gone afterwards.
    pub fn select(&self, _: f32, control: &ReadControl) -> Result<(Grey, f32), ScreenTextError> {
        const FAILED: ScreenTextError = ScreenTextError::Failed(Stage::Capture);
        let screen = copy_screen().ok_or(FAILED)?;
        let deadline = Instant::now() + CHOOSING;
        let (area, scale) = select_area(&screen, control.cancel_flag(), deadline)?;
        Ok((picture::crop(&screen, area).ok_or(FAILED)?, scale))
    }
}

/// Calls its function when it goes out of scope.
struct OnExit<F: FnMut()>(F);

impl<F: FnMut()> Drop for OnExit<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// How the pixels of [`copy_screen`] and [`select_area`] lie in memory: 32
/// bits each, the top row first.
fn pixel_layout(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// All monitors in one picture, in physical pixels.
fn copy_screen() -> Option<Rgb> {
    // SAFETY: every handle is checked before it is used, and given back by the
    // `OnExit` that follows it, the last one first. `px` has room for the
    // `w * h` pixels that `layout` announces.
    unsafe {
        let (x, y, w, h) = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        );
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return None;
        }
        let _screen = OnExit(|| {
            ReleaseDC(null_mut(), screen);
        });
        let memory = CreateCompatibleDC(screen);
        if memory.is_null() {
            return None;
        }
        let _memory = OnExit(|| {
            DeleteDC(memory);
        });
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        if bitmap.is_null() {
            return None;
        }
        let _bitmap = OnExit(|| {
            DeleteObject(bitmap);
        });
        let before = SelectObject(memory, bitmap);
        let copied = BitBlt(memory, 0, 0, w, h, screen, x, y, SRCCOPY);
        // `GetDIBits` takes only a bitmap that is not selected.
        SelectObject(memory, before);
        let mut px = vec![0u32; w as usize * h as usize];
        let mut layout = pixel_layout(w, h);
        let rows = GetDIBits(
            memory,
            bitmap,
            0,
            h as u32,
            px.as_mut_ptr().cast(),
            &mut layout,
            DIB_RGB_COLORS,
        );
        if copied == 0 || rows != h {
            return None;
        }
        rgb_from(&px, w as usize, h as usize)
    }
}

const CLASS: windows_sys::core::PCWSTR = w!("clipt9n-select-area");
/// Also the title, which a screen reader says.
const HINT: windows_sys::core::PCWSTR = w!("Drag over the text · Esc to cancel");

/// Show the copy of the screen over the screen, dimmed, until the user has
/// dragged over a part of it. Returns the area and the pixels per point of the
/// monitor it is on.
fn select_area(
    screen: &Rgb,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<(Area, f32), ScreenTextError> {
    const FAILED: ScreenTextError = ScreenTextError::Failed(Stage::Capture);
    /// Of 256.
    const DIMMED: u32 = 120;
    const FRAME: i32 = 2;
    const TICK_MS: u32 = 50;
    // 0x00BBGGRR
    const ACCENT: u32 = 0x005E_FFC8;
    const WHITE: u32 = 0x00FF_FFFF;
    const BLACK: u32 = 0;

    struct Overlay<'a> {
        drag: Cell<Drag>,
        /// `Some` once it is over; the area is `None` if nothing was chosen.
        result: Cell<Option<Option<Area>>>,
        is_open: Cell<bool>,
        cancelled: &'a AtomicBool,
        deadline: Instant,
        /// The window that had the focus before, null if it can't be seen.
        user: HWND,
        /// Hold the copy of the screen as it is and dimmed.
        bright: HDC,
        dimmed: HDC,
        frame: HBRUSH,
        box_brush: HBRUSH,
        font: HFONT,
        /// Middle of the hint's first line, and pixels per point there.
        hint_at: (i32, i32),
        scale: f32,
    }

    unsafe extern "system" fn on_message(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: called by the system with a window of ours. The pointer is
        // the `Overlay` that `select_area` hands over when it creates the
        // window and that outlives it; it is only read, and changed through
        // its cells. Nothing in here panics.
        unsafe {
            if message == WM_NCCREATE {
                let created = lparam as *const CREATESTRUCTW;
                SetWindowLongPtrW(window, GWLP_USERDATA, (*created).lpCreateParams as isize);
            }
            let overlay = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Overlay;
            let Some(overlay) = overlay.as_ref() else {
                return DefWindowProcW(window, message, wparam, lparam);
            };
            let end = |area: Option<Area>| {
                if overlay.result.get().is_none() {
                    overlay.result.set(Some(area));
                    // Windows would choose the next window by itself, and
                    // prefers one that is always on top.
                    if GetForegroundWindow() == window && !overlay.user.is_null() {
                        SetForegroundWindow(overlay.user);
                    }
                    DestroyWindow(window);
                }
            };
            // Signed: with the button down the pointer can be outside.
            let at = (
                i32::from((lparam & 0xFFFF) as i16),
                i32::from(((lparam >> 16) & 0xFFFF) as i16),
            );
            let drag = overlay.drag.get();
            match message {
                WM_LBUTTONDOWN => {
                    SetCapture(window);
                    overlay.drag.set(drag.pressed(at));
                    // All of it, because the hint goes.
                    InvalidateRect(window, null(), 0);
                }
                WM_MOUSEMOVE if drag.is_running() => {
                    let now = drag.moved(at);
                    overlay.drag.set(now);
                    if let Some((left, top, right, bottom)) = now.changed(&drag, FRAME) {
                        let changed = RECT {
                            left,
                            top,
                            right,
                            bottom,
                        };
                        InvalidateRect(window, &changed, 0);
                    }
                }
                WM_LBUTTONUP if drag.is_running() => {
                    let now = drag.moved(at);
                    overlay.drag.set(now.ended());
                    ReleaseCapture();
                    match now.area() {
                        Some(area) => end(Some(area)),
                        None => {
                            InvalidateRect(window, null(), 0);
                        }
                    }
                }
                // Something else took the pointer in the middle of a drag.
                WM_CAPTURECHANGED if drag.is_running() => {
                    overlay.drag.set(drag.ended());
                    InvalidateRect(window, null(), 0);
                }
                // When it goes up, or the window below would get that and
                // open its menu.
                WM_RBUTTONUP | WM_CLOSE => end(None),
                WM_KEYDOWN if wparam == usize::from(VK_ESCAPE) => end(None),
                // The copy no longer matches the screen.
                WM_DISPLAYCHANGE => end(None),
                // The size is in physical pixels and stays.
                WM_DPICHANGED => {}
                WM_TIMER => {
                    // The keyboard goes elsewhere if another app didn't give
                    // up the focus.
                    let escape = GetAsyncKeyState(i32::from(VK_ESCAPE)) < 0;
                    let stop = overlay.cancelled.load(Ordering::Acquire);
                    if escape || stop || Instant::now() >= overlay.deadline {
                        end(None);
                    }
                }
                WM_ERASEBKGND => return 1,
                WM_PAINT => {
                    let mut paint = PAINTSTRUCT::default();
                    let target = BeginPaint(window, &mut paint);
                    let _paint = OnExit(|| {
                        EndPaint(window, &paint);
                    });
                    let RECT { left, top, .. } = paint.rcPaint;
                    let (w, h) = (paint.rcPaint.right - left, paint.rcPaint.bottom - top);
                    // Drawn in memory first, or it would flicker.
                    let memory = CreateCompatibleDC(target);
                    let _memory = OnExit(|| {
                        DeleteDC(memory);
                    });
                    let bitmap = CreateCompatibleBitmap(target, w, h);
                    let _bitmap = OnExit(|| {
                        DeleteObject(bitmap);
                    });
                    let before = SelectObject(memory, bitmap);
                    let _selected = OnExit(|| {
                        SelectObject(memory, before);
                    });
                    BitBlt(memory, 0, 0, w, h, overlay.dimmed, left, top, SRCCOPY);
                    if let Some((x0, y0, x1, y1)) = drag.edges() {
                        let outer = RECT {
                            left: x0 - FRAME - left,
                            top: y0 - FRAME - top,
                            right: x1 + FRAME - left,
                            bottom: y1 + FRAME - top,
                        };
                        FillRect(memory, &outer, overlay.frame);
                        BitBlt(
                            memory,
                            x0 - left,
                            y0 - top,
                            x1 - x0,
                            y1 - y0,
                            overlay.bright,
                            x0,
                            y0,
                            SRCCOPY,
                        );
                    } else {
                        let points = |n: f32| (n * overlay.scale) as i32;
                        let font = SelectObject(memory, overlay.font);
                        SetBkMode(memory, TRANSPARENT as i32);
                        SetTextColor(memory, WHITE);
                        let mut text = RECT::default();
                        let style = DT_SINGLELINE | DT_NOPREFIX;
                        DrawTextW(memory, HINT, -1, &mut text, style | DT_CALCRECT);
                        let half = (text.right / 2 + points(16.0), text.bottom / 2 + points(9.0));
                        let (x, y) = (overlay.hint_at.0 - left, overlay.hint_at.1 - top);
                        let mut hint = RECT {
                            left: x - half.0,
                            top: y - half.1,
                            right: x + half.0,
                            bottom: y + half.1,
                        };
                        FillRect(memory, &hint, overlay.box_brush);
                        let style = style | DT_CENTER | DT_VCENTER;
                        DrawTextW(memory, HINT, -1, &mut hint, style);
                        SelectObject(memory, font);
                    }
                    BitBlt(target, left, top, w, h, memory, 0, 0, SRCCOPY);
                }
                WM_DESTROY => PostQuitMessage(0),
                WM_NCDESTROY => {
                    overlay.is_open.set(false);
                    return DefWindowProcW(window, message, wparam, lparam);
                }
                _ => return DefWindowProcW(window, message, wparam, lparam),
            }
            0
        }
    }

    let (Ok(w), Ok(h)) = (i32::try_from(screen.w), i32::try_from(screen.h)) else {
        return Err(FAILED);
    };
    let layout = pixel_layout(w, h);
    // SAFETY: as in `copy_screen` for the handles. The pixels are read while
    // `pixels_from` still holds them, and there are `w * h`. `overlay` is
    // declared before the window, so that the window is gone first; its
    // address stays the same until then.
    unsafe {
        let origin = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        );
        // The monitor at a point of the picture: its area in the picture, and
        // its pixels per point.
        let monitor_at = |x: i32, y: i32| {
            let at = POINT {
                x: x + origin.0,
                y: y + origin.1,
            };
            let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(monitor, &mut info);
            let (mut dpi, mut same) = (96, 96);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
            let RECT {
                left, top, right, ..
            } = info.rcMonitor;
            let top_middle = ((left + right) / 2 - origin.0, top - origin.1);
            (top_middle, dpi.max(96) as f32 / 96.0)
        };

        let desktop = GetDC(null_mut());
        if desktop.is_null() {
            return Err(FAILED);
        }
        let _desktop = OnExit(|| {
            ReleaseDC(null_mut(), desktop);
        });
        let (bright, dimmed) = (CreateCompatibleDC(desktop), CreateCompatibleDC(desktop));
        let _contexts = OnExit(|| {
            DeleteDC(bright);
            DeleteDC(dimmed);
        });
        let bitmap_of = |px: Vec<u32>| {
            CreateDIBitmap(
                desktop,
                &layout.bmiHeader,
                CBM_INIT as u32,
                px.as_ptr().cast(),
                &layout,
                DIB_RGB_COLORS,
            )
        };
        let copies = (
            bitmap_of(pixels_from(screen, 256)),
            bitmap_of(pixels_from(screen, DIMMED)),
        );
        let _copies = OnExit(|| {
            DeleteObject(copies.0);
            DeleteObject(copies.1);
        });
        if bright.is_null() || dimmed.is_null() || copies.0.is_null() || copies.1.is_null() {
            return Err(FAILED);
        }
        let before = (
            SelectObject(bright, copies.0),
            SelectObject(dimmed, copies.1),
        );
        let _selected = OnExit(|| {
            SelectObject(bright, before.0);
            SelectObject(dimmed, before.1);
        });

        let mut pointer = POINT::default();
        GetCursorPos(&mut pointer);
        let (top_middle, scale) = monitor_at(pointer.x - origin.0, pointer.y - origin.1);
        // Without them the area is drawn without a frame, or the hint in the
        // font of the system. That is no reason to stop.
        let (frame, box_brush) = (CreateSolidBrush(ACCENT), CreateSolidBrush(BLACK));
        let font = CreateFontW(
            (-15.0 * scale) as i32,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            w!("Segoe UI"),
        );
        let _drawing = OnExit(|| {
            DeleteObject(frame);
            DeleteObject(box_brush);
            DeleteObject(font);
        });

        let overlay = Overlay {
            drag: Cell::new(Drag::over(w, h)),
            result: Cell::new(None),
            is_open: Cell::new(true),
            cancelled,
            deadline,
            // While the menu of the tray icon is open, an invisible window has
            // the focus. What is typed into that one goes nowhere.
            user: Some(GetForegroundWindow())
                .filter(|&window| IsWindowVisible(window) != 0)
                .unwrap_or(null_mut()),
            bright,
            dimmed,
            frame,
            box_brush,
            font,
            hint_at: (top_middle.0, top_middle.1 + (48.0 * scale) as i32),
            scale,
        };
        let module = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module,
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let _class = OnExit(|| {
            UnregisterClassW(CLASS, module);
        });
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS,
            HINT,
            WS_POPUP,
            origin.0,
            origin.1,
            w,
            h,
            null_mut(),
            null_mut(),
            module,
            (&raw const overlay).cast(),
        );
        if window.is_null() {
            return Err(FAILED);
        }
        let _window = OnExit(|| {
            if overlay.is_open.get() {
                DestroyWindow(window);
            }
        });
        // Without the timer nothing but the window's own messages would end
        // it.
        if SetTimer(window, 1, TICK_MS, None) == 0 {
            return Err(FAILED);
        }
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus(window);

        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        let area = overlay.result.get().flatten();
        let area = area.ok_or(ScreenTextError::Cancelled)?;
        let (x, y) = (area.x + area.w / 2, area.y + area.h / 2);
        Ok((area, monitor_at(x as i32, y as i32).1))
    }
}

// ------------------------------------------------------- Windows.Media.Ocr

pub struct TextEngine<'a> {
    /// The tags of the languages it can read.
    supported: Vec<String>,
    max_side: usize,
    control: &'a ReadControl,
    deadline: Instant,
}

/// Only the code: a description could name what is in the picture.
fn log_failure(error: &windows::core::Error) {
    tracing::warn!(code = error.code().0, "the text recogniser failed");
}

impl<'a> TextEngine<'a> {
    pub fn find(control: &'a ReadControl) -> Result<Self, ScreenTextError> {
        let deadline = Instant::now() + Duration::from_secs(10);
        keep_com();
        let (supported, max_side) = run_apart(control.cancel_flag(), deadline, || {
            abilities().inspect_err(log_failure).ok()
        })?;
        Ok(Self {
            supported,
            max_side,
            control,
            deadline,
        })
    }

    /// All calls together must end by then.
    pub fn end_by(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }
}

/// The recogniser needs COM's shared apartment. If one of the app's short-lived
/// threads is the only one that holds it, it closes when that thread ends.
fn keep_com() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: no preconditions. Nobody takes it back: it is to last as
        // long as the app.
        if let Err(error) = unsafe { CoIncrementMTAUsage() } {
            log_failure(&error);
        }
    });
}

fn abilities() -> windows::core::Result<(Vec<String>, usize)> {
    let mut tags = Vec::new();
    for language in OcrEngine::AvailableRecognizerLanguages()? {
        tags.push(language.LanguageTag()?.to_string());
    }
    languages::put_users_chinese_first(&mut tags, &user_tags());
    Ok((tags, OcrEngine::MaxImageDimension()? as usize))
}

impl Engine for TextEngine<'_> {
    fn installed(&self) -> Result<Vec<String>, ScreenTextError> {
        Ok(codes_of(self.supported.iter().cloned()))
    }

    fn at_once(&self) -> usize {
        1
    }

    fn max_side(&self) -> usize {
        self.max_side
    }

    fn tells_quality(&self) -> bool {
        false
    }

    fn recognise(
        &mut self,
        picture: &Grey,
        languages: &[String],
    ) -> Result<Vec<OcrLine>, ScreenTextError> {
        const FAILED: ScreenTextError = ScreenTextError::Failed(Stage::Recognise);
        let wanted = |tag: &&String| {
            let code = languages::from_tag(tag);
            code.is_some_and(|code| languages.iter().any(|wanted| wanted == code))
        };
        let tag = self.supported.iter().find(wanted).ok_or(FAILED)?.clone();
        let (Ok(w), Ok(h)) = (i32::try_from(picture.w), i32::try_from(picture.h)) else {
            return Err(FAILED);
        };
        let pixels: Vec<u8> = picture.px.iter().flat_map(|&g| [g, g, g, 255]).collect();
        run_apart(self.control.cancel_flag(), self.deadline, move || {
            find_text(&pixels, w, h, &tag).inspect_err(log_failure).ok()
        })
    }
}

/// `pixels`: blue, green, red and an unused byte for each.
fn find_text(pixels: &[u8], w: i32, h: i32, tag: &str) -> windows::core::Result<Vec<OcrLine>> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(pixels)?;
    let buffer = writer.DetachBuffer()?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w, h)?;
    let language = Language::CreateLanguage(&HSTRING::from(tag))?;
    let engine = OcrEngine::TryCreateFromLanguage(&language)?;
    let read = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    for line in read.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let area = word.BoundingRect()?;
            words.push(OcrWord {
                text: word.Text()?.to_string(),
                rect: Rect {
                    l: area.X,
                    t: area.Y,
                    r: area.X + area.Width,
                    b: area.Y + area.Height,
                },
                quality: Quality::Unknown,
            });
        }
        lines.push(OcrLine {
            words,
            whole: false,
        });
    }
    Ok(lines)
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
