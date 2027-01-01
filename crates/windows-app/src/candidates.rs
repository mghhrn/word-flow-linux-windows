//! The apps that Settings offers for a method of their own: the ones with a window, then everything in the Start menu.

use crate::apps;
use crate::focus;
use crate::win::text;
use std::collections::BTreeSet;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, GetWindowTextLengthW, IsWindowVisible,
};
use windows::core::{BOOL, GUID, Interface, PWSTR, w};

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub identity: String,
    pub name: String,
    pub is_running: bool,
}

/// PKEY_AppUserModel_ID and PKEY_Link_TargetParsingPath.
const APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };
const TARGET: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };

/// Can take a second, so not for the thread of the windows.
pub fn find() -> Vec<Candidate> {
    let installed = installed();
    let mut seen = BTreeSet::new();
    let mut all: Vec<Candidate> = running()
        .into_iter()
        .map(|identity| {
            let known = installed.iter().find(|other| other.identity == identity).map(|other| other.name.clone());
            Candidate { name: known.unwrap_or_else(|| apps::title(&identity)), identity, is_running: true }
        })
        .chain(installed.iter().cloned())
        .filter(|app| seen.insert(app.identity.clone()))
        .collect();
    all.sort_by_key(|app| (!app.is_running, app.name.to_lowercase()));
    all
}

fn running() -> Vec<String> {
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: `found` outlives the call.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut found as isize)) };
    let ours = std::env::current_exe().map(|path| apps::identity(&path.to_string_lossy())).unwrap_or_default();
    let apps = found.into_iter().filter_map(focus::about).map(|front| front.app);
    apps.filter(|app| !app.is_empty() && *app != ours && !app.ends_with(r"\explorer.exe")).collect()
}

/// Ordinary windows: visible, with a title, and not part of another one. The title itself is not read.
unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` points to the list of `running`, which waits for this function.
    unsafe {
        let owner = GetWindow(window, GW_OWNER).unwrap_or_default();
        if IsWindowVisible(window).as_bool() && owner.is_invalid() && GetWindowTextLengthW(window) > 0 {
            (*(found.0 as *mut Vec<HWND>)).push(window);
        }
    }
    true.into()
}

fn installed() -> Vec<Candidate> {
    // SAFETY: COM stays ready for the life of this thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None) else {
            return Vec::new();
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return Vec::new() };
        let mut apps = Vec::new();
        loop {
            let mut next = [None];
            if items.Next(&mut next, None).is_err() {
                return apps;
            }
            let Some(item) = next[0].take() else { return apps };
            apps.extend(describe(&item));
        }
    }
}

/// # Safety
/// COM must be ready on this thread.
unsafe fn describe(item: &IShellItem) -> Option<Candidate> {
    // SAFETY: as above.
    unsafe {
        let name = take(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?);
        let item: IShellItem2 = item.cast().ok()?;
        let property = |key| item.GetString(key).ok().map(|text| take(text)).filter(|text| !text.is_empty());
        let store = property(&APP_ID).filter(|id| id.contains('!'));
        let program = || property(&TARGET).filter(|path| path.to_lowercase().ends_with(".exe"));
        let identity = store.or_else(|| program().map(|path| apps::identity(&path)))?;
        Some(Candidate { identity, name, is_running: false })
    }
}

/// # Safety
/// The text must come from the shell, which leaves freeing it to us.
unsafe fn take(allocated: PWSTR) -> String {
    // SAFETY: as above.
    unsafe {
        let copy = text(allocated.as_wide());
        CoTaskMemFree(Some(allocated.0.cast()));
        copy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_installed_apps_once_each() {
        let apps = find();
        let different: BTreeSet<&String> = apps.iter().map(|app| &app.identity).collect();
        assert_eq!(different.len(), apps.len());
        assert!(apps.iter().all(|app| !app.identity.is_empty() && !app.name.is_empty()));
    }
}
