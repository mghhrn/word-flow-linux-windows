//! Windows made of the system's own controls, so that the keyboard, screen readers and high contrast work as everywhere.
//! Sizes are for a screen without scaling, and grow with the scaling of the monitor.

use crate::win::{Messages, create_window, has_high_contrast, instance, text, wide};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateFontIndirectW, DeleteObject, FillRect, GetMonitorInfoW,
    GetSysColor, GetSysColorBrush, HDC, HFONT, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    SetBkColor, SetTextColor,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{CAccPropServices, IAccPropServices, PROPID_ACC_NAME};
use windows::Win32::UI::Controls::{
    BST_CHECKED, ICC_LISTVIEW_CLASSES, ICC_TAB_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    LIST_VIEW_ITEM_STATE_FLAGS, LVCF_WIDTH, LVCOLUMNW, LVGF_GROUPID, LVGF_HEADER, LVGROUP, LVIF_GROUPID, LVIF_TEXT,
    LVIS_FOCUSED, LVIS_SELECTED, LVITEMW, LVM_DELETEALLITEMS, LVM_ENABLEGROUPVIEW, LVM_ENSUREVISIBLE, LVM_GETNEXTITEM,
    LVM_GETTOOLTIPS, LVM_INSERTCOLUMNW, LVM_INSERTGROUP, LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE, LVM_SETITEMTEXTW, LVNI_SELECTED, LVS_EX_DOUBLEBUFFER,
    LVS_EX_FULLROWSELECT, LVS_EX_LABELTIP, LVS_NOCOLUMNHEADER, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL, NMHDR,
    TCIF_TEXT, TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW, TCM_SETCURSEL, TTM_POP,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, CB_ADDSTRING, CB_GETCURSEL, CB_GETDROPPEDSTATE, CB_RESETCONTENT,
    CB_SETCURSEL, CBS_DROPDOWNLIST, CHILDID_SELF, CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_READONLY, GA_ROOT, GetAncestor, GetClientRect, GetCursorPos, GetDlgCtrlID, GetNextDlgTabItem,
    GetWindowTextLengthW, GetWindowTextW, HICON, HMENU, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsChild, IsDialogMessageW,
    IsIconic, IsWindowVisible, LR_SHARED, LoadImageW, MB_DEFBUTTON2, MB_ICONQUESTION, MB_OKCANCEL, MSG, MessageBoxW,
    NONCLIENTMETRICSW, OBJID_CLIENT, PostMessageW, SB_TOP, SPI_GETNONCLIENTMETRICS, SW_HIDE, SW_RESTORE, SW_SHOW,
    SW_SHOWNA, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowPos,
    SetWindowTextW, ShowWindow, WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND,
    WM_CTLCOLORBTN, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_NOTIFY, WM_SETFOCUS, WM_SETFONT,
    WM_SETICON, WM_SETREDRAW, WM_SYSCOLORCHANGE, WM_TIMER, WM_VSCROLL, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE,
    WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VSCROLL,
};
use windows::core::{PCWSTR, PWSTR, Result};

/// Left, top, width, height.
pub type Area = [i32; 4];
/// For controls that are on every page of a window with tabs.
pub const EVERY_PAGE: usize = usize::MAX;

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
const IDCANCEL: u16 = 2;
/// EM_SETLIMITTEXT.
const SET_LIMIT: u32 = 0xC5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Label,
    /// Explains, in a quieter colour.
    Note,
    Heading,
    Button,
    Check,
    Choice,
    Field,
    /// A field with several lines.
    Area,
    /// Text to read and copy.
    Reading,
    List,
    Tabs,
}

struct Item {
    id: u16,
    window: HWND,
    area: Area,
    kind: Kind,
    page: usize,
    is_wanted: bool,
    columns: Vec<i32>,
}

/// The controls of one window.
pub struct Form {
    window: Cell<HWND>,
    size: (i32, i32),
    items: RefCell<Vec<Item>>,
    page: Cell<usize>,
    dpi: Cell<u32>,
    fonts: RefCell<[HFONT; 2]>,
    focus: Cell<HWND>,
    /// The lines of every choice, so that only changes are written.
    choices: RefCell<HashMap<u16, Vec<String>>>,
}

/// What is different in each window.
pub trait Contents {
    fn form(&self) -> &Form;
    fn command(&self, id: u16, code: u32);
    fn notified(&self, _id: u16, _code: u32) {}
    /// A key before the control gets it. True keeps it.
    fn key(&self, _message: &MSG) -> bool {
        false
    }
    fn activated(&self) {}
    /// Another window came to the front.
    fn deactivated(&self) {}
    fn time(&self) {}
    fn closed(&self);
}

thread_local! {
    static OPEN: RefCell<Vec<(HWND, Rc<dyn Contents>)>> = const { RefCell::new(Vec::new()) };
}

/// Handles what moves between controls. True if the message needs nothing more.
pub fn translate(message: &MSG) -> bool {
    // SAFETY: only asks which window a message belongs to, and hands it on.
    unsafe {
        let root = GetAncestor(message.hwnd, GA_ROOT);
        let contents =
            OPEN.with_borrow(|open| open.iter().find(|(window, _)| *window == root).map(|(_, it)| it.clone()));
        contents.is_some_and(|contents| contents.key(message) || IsDialogMessageW(root, message).as_bool())
    }
}

/// Creates the window, still without controls and not yet visible.
pub fn open(title: &str, contents: Rc<dyn Contents>) -> Result<HWND> {
    let controls = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_TAB_CLASSES | ICC_LISTVIEW_CLASSES,
    };
    // SAFETY: a complete structure.
    unsafe {
        let _ = InitCommonControlsEx(&controls);
    }
    let window =
        create_window("WordFlowWindow", title, STYLE, WINDOW_EX_STYLE(0), None, Box::new(Frame(contents.clone())))?;
    contents.form().window.set(window);
    for (size, which) in [(16, ICON_SMALL), (32, ICON_BIG)] {
        // A resource without a name has its number in place of the address.
        let number = PCWSTR(std::ptr::without_provenance(1));
        // SAFETY: the icon is number 1 in the program. Without it, the window has none.
        unsafe {
            if let Ok(icon) = LoadImageW(Some(instance()), number, IMAGE_ICON, size, size, LR_SHARED) {
                let icon = HICON(icon.0);
                SendMessageW(window, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
    OPEN.with_borrow_mut(|open| open.push((window, contents)));
    Ok(window)
}

/// The parts of the message handling that every window shares.
struct Frame(Rc<dyn Contents>);

impl Messages for Frame {
    fn message(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let form = self.0.form();
        let (low, high) = (wparam.0 as u16, (wparam.0 >> 16) as u16);
        match message {
            // SAFETY: closes our own window, a little later.
            WM_COMMAND if low == IDCANCEL => unsafe {
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            WM_COMMAND => self.0.command(low, high.into()),
            WM_NOTIFY => {
                // SAFETY: Windows hands over a valid structure with this message.
                let about = unsafe { *(lparam.0 as *const NMHDR) };
                self.0.notified(about.idFrom as u16, about.code);
                return None;
            }
            WM_TIMER => self.0.time(),
            WM_ERASEBKGND => {
                let mut area = RECT::default();
                // SAFETY: the context is handed over for this. The brush belongs to Windows.
                unsafe {
                    let _ = GetClientRect(window, &mut area);
                    FillRect(HDC(wparam.0 as *mut _), &area, GetSysColorBrush(COLOR_WINDOW));
                }
                return Some(LRESULT(1));
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let is_note = form.kind_of(HWND(lparam.0 as *mut _)) == Some(Kind::Note);
                let color = if is_note && !has_high_contrast() { COLOR_GRAYTEXT } else { COLOR_WINDOWTEXT };
                // SAFETY: as above.
                unsafe {
                    let context = HDC(wparam.0 as *mut _);
                    SetTextColor(context, COLORREF(GetSysColor(color)));
                    SetBkColor(context, COLORREF(GetSysColor(COLOR_WINDOW)));
                    return Some(LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize));
                }
            }
            WM_SYSCOLORCHANGE => {
                form.each_window(|control| {
                    // SAFETY: passes on what only the outermost window is told.
                    unsafe { SendMessageW(control, WM_SYSCOLORCHANGE, None, None) };
                });
                return None;
            }
            WM_DPICHANGED => {
                // SAFETY: Windows hands over the new place with this message.
                let area = unsafe { *(lparam.0 as *const RECT) };
                let (width, height) = (area.right - area.left, area.bottom - area.top);
                // SAFETY: moves our own window.
                unsafe {
                    let _ =
                        SetWindowPos(window, None, area.left, area.top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                form.lay_out(u32::from(low));
            }
            WM_ACTIVATE => {
                if u32::from(low) == WA_INACTIVE {
                    form.remember_focus();
                    self.0.deactivated();
                } else {
                    self.0.activated();
                }
                return None;
            }
            WM_SETFOCUS => form.restore_focus(),
            WM_DESTROY => {
                OPEN.with_borrow_mut(|open| open.retain(|(other, _)| *other != window));
                self.0.closed();
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Form {
    pub fn new(width: i32, height: i32) -> Form {
        Form {
            window: Cell::default(),
            size: (width, height),
            items: RefCell::default(),
            page: Cell::new(0),
            dpi: Cell::new(96),
            fonts: RefCell::default(),
            focus: Cell::default(),
            choices: RefCell::default(),
        }
    }

    pub fn window(&self) -> HWND {
        self.window.get()
    }

    /// Controls get the focus in the order in which they are added, and a label names the control after it.
    pub fn add(&self, kind: Kind, id: u16, label: &str, area: Area, page: usize) -> HWND {
        let (class, style) = match kind {
            // 0x80 is SS_NOPREFIX: "&" is a letter like others.
            Kind::Label | Kind::Note | Kind::Heading => ("STATIC", 0x80),
            Kind::Button => ("BUTTON", WS_TABSTOP.0),
            Kind::Check => ("BUTTON", WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32),
            Kind::Choice => ("COMBOBOX", WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32),
            Kind::Field => ("EDIT", WS_TABSTOP.0 | ES_AUTOHSCROLL as u32),
            Kind::Area => ("EDIT", WS_TABSTOP.0 | WS_VSCROLL.0 | (ES_MULTILINE | ES_AUTOVSCROLL) as u32),
            Kind::Reading => {
                ("EDIT", WS_TABSTOP.0 | WS_VSCROLL.0 | (ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32)
            }
            Kind::List => {
                let style = LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_NOCOLUMNHEADER;
                ("SysListView32", WS_TABSTOP.0 | style)
            }
            Kind::Tabs => ("SysTabControl32", WS_TABSTOP.0),
        };
        let edge = matches!(kind, Kind::Field | Kind::Area | Kind::Reading | Kind::List);
        let ex_style = if edge { WS_EX_CLIENTEDGE } else { WINDOW_EX_STYLE(0) };
        let (class, title) = (wide(class), wide(label));
        // SAFETY: the texts outlive the call. The control belongs to the window and goes with it.
        let window = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_CHILD | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(self.window()),
                Some(HMENU(usize::from(id) as *mut _)),
                Some(instance()),
                None,
            )
        }
        .unwrap_or_default();
        if kind == Kind::Reading {
            send(window, SET_LIMIT, 0, 0);
        }
        self.items.borrow_mut().push(Item { id, window, area, kind, page, is_wanted: true, columns: Vec::new() });
        window
    }

    fn get(&self, id: u16) -> HWND {
        self.items.borrow().iter().find(|item| item.id == id).map(|item| item.window).unwrap_or_default()
    }

    fn kind_of(&self, window: HWND) -> Option<Kind> {
        self.items.borrow().iter().find(|item| item.window == window).map(|item| item.kind)
    }

    fn each_window(&self, work: impl Fn(HWND)) {
        let windows: Vec<HWND> = self.items.borrow().iter().map(|item| item.window).collect();
        windows.into_iter().for_each(work);
    }

    /// What screen readers call a control that has no label before it.
    pub fn name(&self, id: u16, name: &str) {
        let name = wide(name);
        // SAFETY: COM is ready on the thread of the windows, and the name outlives the call.
        unsafe {
            let services: Result<IAccPropServices> = CoCreateInstance(&CAccPropServices, None, CLSCTX_INPROC_SERVER);
            if let Ok(services) = services {
                let (object, text) = (OBJID_CLIENT.0 as u32, PCWSTR(name.as_ptr()));
                let _ = services.SetHwndPropStr(self.get(id), object, CHILDID_SELF, PROPID_ACC_NAME, text);
            }
        }
    }

    pub fn text(&self, id: u16) -> String {
        let window = self.get(id);
        // SAFETY: the buffer has room for the text and its zero.
        unsafe {
            let mut units = vec![0u16; GetWindowTextLengthW(window) as usize + 1];
            GetWindowTextW(window, &mut units);
            text(&units)
        }
    }

    /// Changes nothing if it is the same, so that nothing flickers and a screen reader stays quiet.
    pub fn set_text(&self, id: u16, new: &str) {
        if self.text(id) != new {
            let new = wide(new);
            // SAFETY: the text outlives the call.
            let _ = unsafe { SetWindowTextW(self.get(id), PCWSTR(new.as_ptr())) };
        }
    }

    pub fn is_checked(&self, id: u16) -> bool {
        send(self.get(id), BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize
    }

    pub fn check(&self, id: u16, is_checked: bool) {
        send(self.get(id), BM_SETCHECK, is_checked.into(), 0);
    }

    pub fn enable(&self, id: u16, is_enabled: bool) {
        let window = self.get(id);
        // SAFETY: our own control. The focus moves on first, because a disabled control would keep it and lose the keys.
        unsafe {
            if !is_enabled
                && GetFocus() == window
                && let Ok(next) = GetNextDlgTabItem(self.window(), Some(window), false)
            {
                let _ = SetFocus(Some(next));
            }
            if IsWindowEnabled(window).as_bool() != is_enabled {
                let _ = EnableWindow(window, is_enabled);
            }
        }
    }

    /// Shows or hides a control on its page.
    pub fn show(&self, id: u16, is_wanted: bool) {
        let page = self.page.get();
        let mut change = None;
        for item in self.items.borrow_mut().iter_mut().filter(|item| item.id == id && item.is_wanted != is_wanted) {
            item.is_wanted = is_wanted;
            change = Some((item.window, is_wanted && (item.page == page || item.page == EVERY_PAGE)));
        }
        if let Some((window, is_visible)) = change {
            set_visible(window, is_visible);
        }
    }

    pub fn show_page(&self, page: usize) {
        self.page.set(page);
        let windows: Vec<(HWND, bool)> = self
            .items
            .borrow()
            .iter()
            .map(|item| (item.window, item.is_wanted && (item.page == page || item.page == EVERY_PAGE)))
            .collect();
        for (window, is_visible) in windows {
            set_visible(window, is_visible);
        }
        // The hint of a list would stay on the screen until the mouse moves.
        for list in self.items.borrow().iter().filter(|item| item.kind == Kind::List) {
            let hint = send(list.window, LVM_GETTOOLTIPS, 0, 0);
            send(HWND(hint as *mut _), TTM_POP, 0, 0);
        }
    }

    pub fn page(&self) -> usize {
        self.page.get()
    }

    pub fn focus(&self, id: u16) {
        // SAFETY: our own control.
        let _ = unsafe { SetFocus(Some(self.get(id))) };
    }

    /// The number of the control that has the focus.
    pub fn focused(&self) -> u16 {
        // SAFETY: only asks.
        unsafe { GetDlgCtrlID(GetFocus()) as u16 }
    }

    pub fn is_visible(&self) -> bool {
        // SAFETY: only asks.
        unsafe { IsWindowVisible(self.window()).as_bool() && !IsIconic(self.window()).as_bool() }
    }

    fn remember_focus(&self) {
        // SAFETY: only asks.
        unsafe {
            let focus = GetFocus();
            if IsChild(self.window(), focus).as_bool() {
                self.focus.set(focus);
            }
        }
    }

    fn restore_focus(&self) {
        // SAFETY: a control that is gone or hidden is not used.
        unsafe {
            let old = self.focus.get();
            let old = Some(old).filter(|old| IsChild(self.window(), *old).as_bool() && IsWindowVisible(*old).as_bool());
            let next = old.or_else(|| GetNextDlgTabItem(self.window(), None, false).ok());
            let _ = SetFocus(next);
        }
    }

    pub fn close(&self) {
        // SAFETY: our own window.
        let _ = unsafe { DestroyWindow(self.window()) };
    }

    /// Brings the window to the front. The first time, in the middle of the monitor with the mouse pointer.
    pub fn present(&self) {
        let window = self.window();
        // SAFETY: our own window, and questions about monitors.
        unsafe {
            if !IsWindowVisible(window).as_bool() {
                let mut pointer = POINT::default();
                let _ = GetCursorPos(&mut pointer);
                let mut about = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromPoint(pointer, MONITOR_DEFAULTTOPRIMARY), &mut about);
                let area = about.rcWork;
                // Windows tells the scaling once the window is on that monitor.
                let _ =
                    SetWindowPos(window, None, area.left, area.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                let dpi = GetDpiForWindow(window);
                let scaled = |length: i32| length * dpi as i32 / 96;
                let mut outer = RECT { left: 0, top: 0, right: scaled(self.size.0), bottom: scaled(self.size.1) };
                let _ = AdjustWindowRectExForDpi(&mut outer, STYLE, false, WINDOW_EX_STYLE(0), dpi);
                let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
                let left = area.left + (area.right - area.left - width).max(0) / 2;
                let top = area.top + (area.bottom - area.top - height).max(0) / 2;
                let _ = SetWindowPos(window, None, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
                self.lay_out(dpi);
                self.show_page(self.page.get());
                let _ = ShowWindow(window, SW_SHOW);
            } else if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
    }

    /// Puts every control in its place, with letters of the right size.
    fn lay_out(&self, dpi: u32) {
        self.dpi.set(dpi);
        let old = self.fonts.replace(fonts(dpi));
        let scaled = |length: i32| length * dpi as i32 / 96;
        let places: Vec<(HWND, Area, Kind, Vec<i32>)> = self
            .items
            .borrow()
            .iter()
            .map(|item| (item.window, item.area.map(scaled), item.kind, item.columns.clone()))
            .collect();
        let [normal, heading] = *self.fonts.borrow();
        for (window, [left, top, width, height], kind, columns) in places {
            let font = if kind == Kind::Heading { heading } else { normal };
            send(window, WM_SETFONT, font.0 as usize, 0);
            // SAFETY: our own controls. The height of a choice includes its open list.
            unsafe {
                let height = if kind == Kind::Choice { height + scaled(240) } else { height };
                let _ = SetWindowPos(window, None, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            for (index, width) in columns.into_iter().enumerate() {
                send(window, LVM_SETCOLUMNWIDTH, index, scaled(width) as isize);
            }
        }
        // SAFETY: no control uses the old fonts any more.
        unsafe {
            for font in old.into_iter().filter(|font| !font.is_invalid()) {
                let _ = DeleteObject(font.into());
            }
            let _ = InvalidateRect(Some(self.window()), None, true);
        }
    }

    /// Fills a choice and selects one of its lines. Leaves it alone while its list is open.
    pub fn set_choices(&self, id: u16, lines: &[String], selected: Option<usize>) {
        let window = self.get(id);
        if send(window, CB_GETDROPPEDSTATE, 0, 0) != 0 {
            return;
        }
        if self.choices.borrow().get(&id).is_some_and(|old| old == lines) {
            if self.chosen(id) != selected {
                self.choose(id, selected);
            }
            return;
        }
        self.choices.borrow_mut().insert(id, lines.to_vec());
        send(window, CB_RESETCONTENT, 0, 0);
        for line in lines {
            let line = wide(line);
            send(window, CB_ADDSTRING, 0, line.as_ptr() as isize);
        }
        self.choose(id, selected);
    }

    pub fn choose(&self, id: u16, selected: Option<usize>) {
        send(self.get(id), CB_SETCURSEL, selected.unwrap_or(usize::MAX), 0);
    }

    pub fn chosen(&self, id: u16) -> Option<usize> {
        usize::try_from(send(self.get(id), CB_GETCURSEL, 0, 0)).ok()
    }

    pub fn add_tabs(&self, id: u16, area: Area, names: &[&str]) {
        let window = self.add(Kind::Tabs, id, "", area, EVERY_PAGE);
        for (index, name) in names.iter().enumerate() {
            let mut name = wide(name);
            let tab = TCITEMW { mask: TCIF_TEXT, pszText: PWSTR(name.as_mut_ptr()), ..Default::default() };
            send(window, TCM_INSERTITEMW, index, &raw const tab as isize);
        }
    }

    pub fn tab(&self, id: u16) -> usize {
        send(self.get(id), TCM_GETCURSEL, 0, 0).max(0) as usize
    }

    pub fn set_tab(&self, id: u16, index: usize) {
        send(self.get(id), TCM_SETCURSEL, index, 0);
        self.show_page(index);
    }

    /// A list with columns this wide, and headings for groups.
    pub fn add_table(&self, id: u16, area: Area, page: usize, columns: &[i32], groups: &[&str]) -> Table {
        let window = self.add(Kind::List, id, "", area, page);
        if let Some(item) = self.items.borrow_mut().last_mut() {
            item.columns = columns.to_vec();
        }
        let style = LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_LABELTIP;
        send(window, LVM_SETEXTENDEDLISTVIEWSTYLE, style as usize, style as isize);
        for (index, width) in columns.iter().enumerate() {
            let column = LVCOLUMNW { mask: LVCF_WIDTH, cx: *width, ..Default::default() };
            send(window, LVM_INSERTCOLUMNW, index, &raw const column as isize);
        }
        for (index, name) in groups.iter().enumerate() {
            let mut name = wide(name);
            let group = LVGROUP {
                cbSize: size_of::<LVGROUP>() as u32,
                mask: LVGF_HEADER | LVGF_GROUPID,
                pszHeader: PWSTR(name.as_mut_ptr()),
                iGroupId: index as i32,
                ..Default::default()
            };
            send(window, LVM_INSERTGROUP, usize::MAX, &raw const group as isize);
        }
        if !groups.is_empty() {
            send(window, LVM_ENABLEGROUPVIEW, 1, 0);
        }
        Table { window, has_groups: !groups.is_empty(), lines: RefCell::default(), is_filling: Cell::default() }
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        for font in self.fonts.borrow().iter().filter(|font| !font.is_invalid()) {
            // SAFETY: the window is gone, and nobody uses them any more.
            let _ = unsafe { DeleteObject((*font).into()) };
        }
    }
}

fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: messages to our own controls. What they point to lives until the answer.
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

fn set_visible(window: HWND, is_visible: bool) {
    // SAFETY: our own control.
    let _ = unsafe { ShowWindow(window, if is_visible { SW_SHOWNA } else { SW_HIDE }) };
}

/// The font the user chose for messages, and a larger one for headings.
fn fonts(dpi: u32) -> [HFONT; 2] {
    let mut about = NONCLIENTMETRICSW { cbSize: size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
    let (size, target) = (about.cbSize, Some((&raw mut about).cast()));
    // SAFETY: the size is in the structure. The fonts are freed by the form.
    unsafe {
        let _ = SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, size, target, 0, dpi);
        let normal = about.lfMessageFont;
        let mut heading = normal;
        heading.lfHeight = normal.lfHeight * 7 / 4;
        heading.lfWeight = 600;
        [CreateFontIndirectW(&normal), CreateFontIndirectW(&heading)]
    }
}

/// A line of a list. `key` tells lines apart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub key: String,
    pub group: i32,
    pub cells: Vec<String>,
}

pub struct Table {
    window: HWND,
    has_groups: bool,
    lines: RefCell<Vec<Line>>,
    is_filling: Cell<bool>,
}

impl Table {
    /// Updates texts in place where it can, so that the selection and the place in the list stay.
    pub fn set(&self, lines: Vec<Line>) {
        let old = self.lines.borrow().clone();
        if old == lines {
            return;
        }
        self.is_filling.set(true);
        let is_same_list = old.len() == lines.len()
            && old.iter().zip(&lines).all(|(old, new)| (&old.key, old.group) == (&new.key, new.group));
        if is_same_list {
            for (row, (old, new)) in old.iter().zip(&lines).enumerate() {
                for (column, cell) in new.cells.iter().enumerate().filter(|(column, cell)| old.cells[*column] != **cell)
                {
                    self.set_cell(row, column, cell);
                }
            }
            *self.lines.borrow_mut() = lines;
        } else {
            let selected = self.selected_row();
            let wanted = selected.map(|row| {
                let same = lines.iter().position(|line| line.key == old[row].key);
                same.unwrap_or(row.min(lines.len().saturating_sub(1)))
            });
            self.fill(&lines);
            *self.lines.borrow_mut() = lines;
            self.select_row(wanted.unwrap_or(0));
        }
        self.is_filling.set(false);
    }

    fn fill(&self, lines: &[Line]) {
        send(self.window, WM_SETREDRAW, 0, 0);
        send(self.window, LVM_DELETEALLITEMS, 0, 0);
        for (row, line) in lines.iter().enumerate() {
            let mut first = wide(line.cells.first().map_or("", String::as_str));
            let item = LVITEMW {
                // A list without groups does not show an item that says it is in one.
                mask: if self.has_groups { LVIF_TEXT | LVIF_GROUPID } else { LVIF_TEXT },
                iItem: row as i32,
                pszText: PWSTR(first.as_mut_ptr()),
                iGroupId: line.group,
                ..Default::default()
            };
            send(self.window, LVM_INSERTITEMW, 0, &raw const item as isize);
            for (column, cell) in line.cells.iter().enumerate().skip(1) {
                self.set_cell(row, column, cell);
            }
        }
        send(self.window, WM_SETREDRAW, 1, 0);
        // SAFETY: our own control.
        let _ = unsafe { InvalidateRect(Some(self.window), None, true) };
    }

    fn set_cell(&self, row: usize, column: usize, cell: &str) {
        let mut cell = wide(cell);
        let item = LVITEMW { iSubItem: column as i32, pszText: PWSTR(cell.as_mut_ptr()), ..Default::default() };
        send(self.window, LVM_SETITEMTEXTW, row, &raw const item as isize);
    }

    fn selected_row(&self) -> Option<usize> {
        let row = send(self.window, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
        usize::try_from(row).ok().filter(|row| *row < self.lines.borrow().len())
    }

    fn select_row(&self, row: usize) {
        let state = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
        let item = LVITEMW { state, stateMask: state, ..Default::default() };
        send(self.window, LVM_SETITEMSTATE, row, &raw const item as isize);
        send(self.window, LVM_ENSUREVISIBLE, row, 0);
        if row == 0 {
            // Up to the heading of the first group.
            send(self.window, WM_VSCROLL, SB_TOP.0 as usize, 0);
        }
    }

    pub fn select(&self, key: &str) {
        let row = self.lines.borrow().iter().position(|line| line.key == key);
        if let Some(row) = row {
            self.select_row(row);
        }
    }

    pub fn selected(&self) -> Option<String> {
        self.selected_row().map(|row| self.lines.borrow()[row].key.clone())
    }

    /// Changes of the selection that come from `set` mean nothing.
    pub fn is_filling(&self) -> bool {
        self.is_filling.get()
    }
}

/// Asks before something is removed. Cancel is what Enter chooses.
pub fn ask(parent: HWND, question: &str, about: &str) -> bool {
    let (text, title) = (wide(&format!("{question}\n\n{about}")), wide("Word Flow"));
    let style = MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2;
    // SAFETY: the texts outlive the call.
    let answer = unsafe { MessageBoxW(Some(parent), PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), style) };
    answer.0 == 1
}
