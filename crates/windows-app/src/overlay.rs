//! The capsule at the bottom of the screen. It never takes focus and never receives clicks.

use crate::shape::{Box2, Canvas, Color, WHITE, draw_bars};
use crate::win::{Messages, create_window, has_high_contrast, wide};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CLIP_DEFAULT_PRECIS, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_NOPREFIX, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW,
    FF_DONTCARE, GdiFlush, GetMonitorInfoW, GetSysColor, HBITMAP, HDC, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromWindow, OUT_DEFAULT_PRECIS, SYS_COLOR_INDEX, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CAccPropServices, IAccPropServices, LiveSetting_Property_GUID, NotifyWinEvent,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_LIVEREGIONCHANGED, GetClassNameW, GetForegroundWindow, GetWindowRect, HWND_TOPMOST,
    KillTimer, OBJID_CLIENT, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow,
    SystemParametersInfoW, ULW_ALPHA, UpdateLayeredWindow, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};
use wordflow_core::capsule::{Capsule, Content, FADE, SAMPLE_EVERY, pulse};
use wordflow_core::dictation::Phase;

const HEIGHT: f32 = 34.0;
const LEAST_WIDTH: f32 = 72.0;
const PADDING: f32 = 16.0;
const GAP: f32 = 10.0;
/// From the left of the first bar to the right of the last.
const BARS: f32 = 47.0;
const TIMER: usize = 1;
const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone)]
pub struct Overlay(Rc<Inner>);

struct Inner {
    window: Cell<HWND>,
    state: RefCell<State>,
    level: Box<dyn Fn() -> f32>,
}

struct State {
    capsule: Capsule,
    begin: Instant,
    /// What is drawn, also while it fades out.
    drawn: Content,
    /// 0 is invisible and 1 is solid.
    strength: f32,
    place: Place,
    sampled: Duration,
    processing_since: Duration,
}

/// Where the capsule goes: the middle of its lower edge, and the scaling of that monitor.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Place {
    x: i32,
    bottom: i32,
    scale: f32,
}

impl Overlay {
    /// `level` is the voice level now, from 0 to 1.
    pub fn new(level: impl Fn() -> f32 + 'static) -> Result<Overlay> {
        let inner = Rc::new(Inner {
            window: Cell::default(),
            state: RefCell::new(State {
                capsule: Capsule::default(),
                begin: Instant::now(),
                drawn: Content::Hidden,
                strength: 0.0,
                place: Place::default(),
                sampled: Duration::ZERO,
                processing_since: Duration::ZERO,
            }),
            level: Box::new(level),
        });
        let ex_style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let handler = Box::new(Handler(inner.clone()));
        let window = create_window("WordFlowCapsule", "", WS_POPUP, ex_style, None, handler)?;
        inner.window.set(window);
        announce_changes(window);
        Ok(Overlay(inner))
    }

    pub fn set_phase(&self, phase: Phase, language: &str) {
        let mut state = self.0.state.borrow_mut();
        let now = state.begin.elapsed();
        state.capsule.set_phase(phase, language, now);
        drop(state);
        self.0.update();
    }

    pub fn show_message(&self, text: &str) {
        let mut state = self.0.state.borrow_mut();
        let now = state.begin.elapsed();
        state.capsule.show_message(text, now);
        drop(state);
        self.0.update();
    }
}

struct Handler(Rc<Inner>);

impl Messages for Handler {
    fn message(&self, _: HWND, message: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
        (message == WM_TIMER).then(|| {
            self.0.update();
            LRESULT(0)
        })
    }
}

/// Screen readers read the title of the capsule's window whenever it changes. While there are only bars it has none.
fn announce_changes(window: HWND) {
    const ASSERTIVE: i32 = 2;
    // SAFETY: COM is ready on the thread of the windows. Without this service the capsule is silent, and no more.
    unsafe {
        let services: Result<IAccPropServices> = CoCreateInstance(&CAccPropServices, None, CLSCTX_INPROC_SERVER);
        if let Ok(services) = services {
            let (object, child) = (OBJID_CLIENT.0 as u32, CHILDID_SELF);
            let _ = services.SetHwndProp(window, object, child, LiveSetting_Property_GUID, &VARIANT::from(ASSERTIVE));
        }
    }
}

impl Inner {
    /// Brings the window in line with the state, and decides when to look again.
    fn update(&self) {
        let window = self.window.get();
        let mut state = self.state.borrow_mut();
        let now = state.begin.elapsed();
        let content = state.capsule.content(now);
        let animates = animates();
        let is_new = content != Content::Hidden && content != state.drawn;
        if is_new {
            let was_recording = matches!(state.drawn, Content::Recording { .. });
            if state.strength == 0.0 || (matches!(content, Content::Recording { .. }) && !was_recording) {
                state.place = place();
            }
            if matches!(content, Content::Processing { .. }) {
                state.processing_since = now;
            }
            state.drawn = content.clone();
        }

        let is_recording = matches!(content, Content::Recording { .. });
        if is_recording && (is_new || now - state.sampled >= SAMPLE_EVERY - Duration::from_millis(4)) {
            state.sampled = now;
            state.capsule.push_level((self.level)());
        }

        let target = if content == Content::Hidden { 0.0 } else { 1.0 };
        let step = FRAME.as_secs_f32() / FADE.as_secs_f32();
        let old = state.strength;
        state.strength = match animates {
            false => target,
            true if target > old => (old + step).min(target),
            true => (old - step).max(target),
        };
        let is_fading = state.strength != target;

        let next = if is_fading || (animates && matches!(content, Content::Processing { .. })) {
            Some(FRAME)
        } else if is_recording {
            Some(SAMPLE_EVERY)
        } else {
            state.capsule.changes_in(now).map(|time| time + Duration::from_millis(1))
        };
        // SAFETY: a timer of this window. Nothing runs while the capsule is hidden.
        unsafe {
            match next {
                Some(time) => drop(SetTimer(Some(window), TIMER, time.as_millis() as u32, None)),
                None => drop(KillTimer(Some(window), TIMER)),
            }
        }
        if state.strength == 0.0 {
            state.drawn = Content::Hidden;
            drop(state);
            // SAFETY: hides our own window.
            unsafe {
                let _ = ShowWindow(window, SW_HIDE);
                let _ = SetWindowTextW(window, PCWSTR::null());
            }
            return;
        }
        let faint = match (&state.drawn, animates) {
            (Content::Processing { .. }, true) => pulse(now - state.processing_since),
            _ => 1.0,
        };
        show(window, &state, faint);
        let message = match &state.drawn {
            Content::Message(text) if is_new => Some(text.clone()),
            _ => None,
        };
        drop(state);
        if is_new {
            tell_screen_readers(window, message.as_deref());
        }
    }
}

fn tell_screen_readers(window: HWND, message: Option<&str>) {
    let title = wide(message.unwrap_or_default());
    // SAFETY: the title outlives the call.
    unsafe {
        let _ = SetWindowTextW(window, PCWSTR(title.as_ptr()));
        if message.is_some() {
            NotifyWinEvent(EVENT_OBJECT_LIVEREGIONCHANGED, window, OBJID_CLIENT.0, CHILDID_SELF as i32);
        }
    }
}

fn animates() -> bool {
    let mut is_on = windows::core::BOOL(1);
    // SAFETY: asks for one yes or no.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut is_on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    is_on.as_bool()
}

/// Background, edge, text.
fn colors() -> [Color; 3] {
    if has_high_contrast() {
        // The colours the user chose.
        let system = |index: SYS_COLOR_INDEX| {
            // SAFETY: only reads a colour.
            let color = unsafe { GetSysColor(index) };
            let part = |shift: u32| (color >> shift & 0xFF) as f32 / 255.0;
            [part(0), part(8), part(16), 1.0]
        };
        return [system(COLOR_WINDOW), system(COLOR_WINDOWTEXT), system(COLOR_WINDOWTEXT)];
    }
    // Dark with a light edge, which shows on light and on dark backgrounds.
    [[0.114, 0.114, 0.125, 1.0], [1.0, 1.0, 1.0, 0.25], WHITE]
}

/// The bottom centre of the monitor with the window in front, above the taskbar.
fn place() -> Place {
    // SAFETY: only asks about windows and monitors.
    unsafe {
        let front = GetForegroundWindow();
        let monitor = MonitorFromWindow(front, MONITOR_DEFAULTTOPRIMARY);
        let mut about = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut about);
        let (mut dpi, mut same) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        let scale = dpi as f32 / 96.0;
        // A full-screen app covers the taskbar.
        let area = if covers(front, about.rcMonitor) { about.rcMonitor } else { about.rcWork };
        Place {
            x: about.rcMonitor.left.midpoint(about.rcMonitor.right),
            bottom: area.bottom - (8.0 * scale).round() as i32,
            scale,
        }
    }
}

fn covers(window: HWND, monitor: RECT) -> bool {
    let (mut area, mut class) = (RECT::default(), [0u16; 32]);
    // SAFETY: only asks about a window that may be gone.
    unsafe {
        if window.is_invalid() || GetWindowRect(window, &mut area).is_err() {
            return false;
        }
        GetClassNameW(window, &mut class);
    }
    // The desktop itself lies below the taskbar.
    let class = crate::win::text(&class);
    let is_desktop = class == "Progman" || class == "WorkerW";
    let covers = area.left <= monitor.left
        && area.top <= monitor.top
        && area.right >= monitor.right
        && area.bottom >= monitor.bottom;
    covers && !is_desktop
}

fn show(window: HWND, state: &State, faint: f32) {
    let scale = state.place.scale;
    let [background, edge, text_color] = colors();
    let (bars, text, size) = match &state.drawn {
        Content::Recording { language } => (Some(Some(state.capsule.bars())), language.as_str(), 11.5),
        Content::Processing { language } => (Some(None), language.as_str(), 11.5),
        Content::Message(text) => (None, text.as_str(), 14.0),
        Content::Hidden => return,
    };
    let (covers, text_width, text_height) = draw_text(text, size * scale);
    let bars_width = if bars.is_some() { BARS * scale } else { 0.0 };
    let gap = if bars.is_some() && text_width > 0 { GAP * scale } else { 0.0 };
    let inner = bars_width + gap + text_width as f32;
    let width = (inner + 2.0 * PADDING * scale).max(LEAST_WIDTH * scale).ceil();
    let height = (HEIGHT * scale).ceil();

    let mut canvas = Canvas::new(width as usize, height as usize);
    let whole = Box2 { x: 0.0, y: 0.0, width, height };
    canvas.rounded(whole, height / 2.0, background);
    canvas.outline(whole, height / 2.0, scale, edge);
    let left = (width - inner) / 2.0;
    if let Some(bars) = bars {
        let area = Box2 { x: left, y: 0.0, width: bars_width, height };
        let color = [text_color[0], text_color[1], text_color[2], faint];
        draw_bars(&mut canvas, area, scale, bars, color);
    }
    let text_top = ((height - text_height as f32) / 2.0).round().max(0.0) as usize;
    canvas.stamp(&covers, text_width, (left + bars_width + gap).round() as usize, text_top, text_color);

    let eased = 1.0 - (1.0 - state.strength).powi(2);
    let corner = POINT { x: state.place.x - width as i32 / 2, y: state.place.bottom - height as i32 };
    put_on_screen(window, &canvas, eased, corner);
}

/// A picture in memory that Windows can draw into.
struct Picture {
    context: HDC,
    bitmap: HBITMAP,
    old: windows::Win32::Graphics::Gdi::HGDIOBJ,
    bytes: *mut u8,
    size: usize,
}

impl Picture {
    fn new(width: usize, height: usize) -> Option<Picture> {
        let about = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // from top to bottom
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bytes = std::ptr::null_mut();
        // SAFETY: everything made here is freed in `drop`.
        unsafe {
            let context = CreateCompatibleDC(None);
            let Ok(bitmap) = CreateDIBSection(Some(context), &about, DIB_RGB_COLORS, &mut bytes, None, 0) else {
                let _ = DeleteDC(context);
                return None;
            };
            let old = SelectObject(context, bitmap.into());
            Some(Picture { context, bitmap, old, bytes: bytes.cast(), size: width * height * 4 })
        }
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the picture has this size and lives as long as this value. Windows has finished drawing.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bytes, self.size)
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: made in `new` and not used after this.
        unsafe {
            SelectObject(self.context, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.context);
        }
    }
}

fn put_on_screen(window: HWND, canvas: &Canvas, strength: f32, corner: POINT) {
    let Some(mut picture) = Picture::new(canvas.width, canvas.height) else { return };
    picture.bytes().copy_from_slice(&canvas.bgra(strength));
    let size = SIZE { cx: canvas.width as i32, cy: canvas.height as i32 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
        ..Default::default()
    };
    // SAFETY: everything handed over outlives the calls. The window is shown without becoming active.
    unsafe {
        let from = POINT::default();
        let context = Some(picture.context);
        let _ = UpdateLayeredWindow(
            window,
            None,
            Some(&corner),
            Some(&size),
            context,
            Some(&from),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
    }
}

/// How much each pixel is covered by the text, with the width and height of that area.
fn draw_text(text: &str, size: f32) -> (Vec<u8>, usize, usize) {
    if text.is_empty() {
        return (Vec::new(), 0, 0);
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: everything made here is freed before it returns. The font is in no context when it is deleted.
    unsafe {
        let font = CreateFontW(
            -(size.round() as i32),
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            FF_DONTCARE.0.into(),
            w!("Segoe UI"),
        );
        let mut area = RECT::default();
        let format = DT_SINGLELINE | DT_NOPREFIX;
        let measured = Picture::new(1, 1).map(|picture| {
            let old = SelectObject(picture.context, font.into());
            DrawTextW(picture.context, &mut units, &mut area, format | DT_CALCRECT);
            SelectObject(picture.context, old);
        });
        let (width, height) = (area.right.max(0) as usize, area.bottom.max(0) as usize);
        let drawn = measured.and_then(|()| Picture::new(width.max(1), height.max(1))).map(|mut picture| {
            let old = SelectObject(picture.context, font.into());
            SetBkMode(picture.context, TRANSPARENT);
            // White on black, so that the brightness is how much is covered.
            SetTextColor(picture.context, COLORREF(0x00FF_FFFF));
            DrawTextW(picture.context, &mut units, &mut area, format);
            SelectObject(picture.context, old);
            picture.bytes().as_chunks::<4>().0.iter().map(|pixel| pixel[1]).collect()
        });
        let _ = DeleteObject(font.into());
        drawn.map_or((Vec::new(), 0, 0), |covers| (covers, width, height))
    }
}
