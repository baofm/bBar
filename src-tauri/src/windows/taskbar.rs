use crate::storage::Result;
use sha2::{Digest, Sha256};
use std::sync::mpsc;
use tauri::{AppHandle, Manager, Window};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, PROPERTYKEY, WPARAM},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
                StructuredStorage::{PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType},
            },
            Variant::VT_LPWSTR,
        },
        UI::{
            Shell::{
                DefSubclassProc, GetWindowSubclass,
                PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
                RemoveWindowSubclass, SetWindowSubclass,
            },
            WindowsAndMessaging::WM_DESTROY,
        },
    },
    core::GUID,
};

// PKEY_AppUserModel_ID from propkey.h; no extra Windows feature is required.
const APP_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};
const SUBCLASS_ID: usize = 1;

fn group_id(host_id: &str, plugin_id: &str) -> String {
    let mut hash = Sha256::new();
    for value in [host_id, plugin_id] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    format!("BBar.Plugin.{:x}", hash.finalize())
}

struct Apartment;

impl Apartment {
    fn new() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // S_FALSE also increments the initialization count and needs balancing.
        unsafe { CoUninitialize() };
    }
}

pub(super) fn assign(window: &Window, host_id: &str, plugin_id: &str) -> Result<()> {
    let id = group_id(host_id, plugin_id);
    let target = window.clone();
    let (sender, receiver) = mpsc::channel();
    window
        .run_on_main_thread(move || {
            let result = install(&target, &id);
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver
        .recv()
        .map_err(|_| "任务栏分组初始化未完成".to_string())?
}

fn install(window: &Window, id: &str) -> Result<()> {
    let hwnd = HWND(window.hwnd().map_err(|error| error.to_string())?.0);
    let _apartment = Apartment::new().map_err(|error| error.to_string())?;
    // Install cleanup before storing any window property, including failure paths.
    if !unsafe { SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, 0) }.as_bool() {
        return Err("无法安装任务栏分组清理回调".into());
    }
    unsafe {
        let store: IPropertyStore =
            SHGetPropertyStoreForWindow(hwnd).map_err(|error| error.to_string())?;
        let source = PROPVARIANT::from(id);
        let mut value = PROPVARIANT::default();
        PropVariantChangeType(&mut value, &source, PVCHF_DEFAULT, VT_LPWSTR)
            .map_err(|error| error.to_string())?;
        store
            .SetValue(&APP_ID, &value)
            .map_err(|error| error.to_string())
    }
}

fn clear(hwnd: HWND) -> windows::core::Result<()> {
    let _apartment = Apartment::new()?;
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
        store.SetValue(&APP_ID, &PROPVARIANT::default())
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_DESTROY {
        let _ = clear(hwnd);
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass), id);
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

// Call synchronously from RunEvent::Exit on the main thread; the loop is ending.
pub(crate) fn clear_all(app: &AppHandle) -> Result<()> {
    let mut errors = Vec::new();
    for (label, window) in app.windows() {
        if !label.starts_with("detached-") && !label.starts_with("custom-") {
            continue;
        }
        let result = (|| -> Result<()> {
            let hwnd = HWND(window.hwnd().map_err(|error| error.to_string())?.0);
            if unsafe { GetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, None) }.as_bool() {
                clear(hwnd).map_err(|error| error.to_string())?;
                unsafe {
                    let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID);
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            errors.push(format!("{label}：{error}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::group_id;

    #[test]
    fn groups_are_stable_and_separate_hosts_and_plugins() {
        let id = group_id("dev.bbar.app", "dev.bbar.file-search");
        assert_eq!(id, group_id("dev.bbar.app", "dev.bbar.file-search"));
        assert_ne!(id, group_id("dev.bbar.review", "dev.bbar.file-search"));
        assert_ne!(id, group_id("dev.bbar.app", "test.bbar.ui-probe"));
    }

    #[test]
    fn identifier_boundaries_cannot_alias() {
        assert_ne!(group_id("ab", "c"), group_id("a", "bc"));
        assert_ne!(group_id("a.b", "c"), group_id("a", "b.c"));
        assert_ne!(group_id("a\0b", "c"), group_id("a", "b\0c"));
    }

    #[test]
    fn long_unicode_identifiers_produce_a_bounded_windows_id() {
        let id = group_id(&"宿主 空格".repeat(100), &"插件\n名称".repeat(100));
        assert!(id.len() <= 128);
        assert!(id.starts_with("BBar.Plugin."));
        assert!(
            id.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
        );
    }
}
