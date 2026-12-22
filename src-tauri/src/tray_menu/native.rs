//! Keep Explorer's native menu loop, with compact text-only rows and group spacing.
use crate::commands::AppState;
use tauri::{AppHandle, Manager, Theme, menu::ContextMenu};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::{
        Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
        },
        Gdi::{
            ClientToScreen, CreateFontIndirectW, CreateSolidBrush, DC_BRUSH, DT_LEFT, DT_NOPREFIX,
            DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, ExcludeClipRect, FillRect,
            FrameRect, GetDC, GetStockObject, GetTextExtentPoint32W, GetWindowDC, HBRUSH, HDC,
            HFONT, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
            MonitorFromPoint, MonitorFromWindow, RDW_FRAME, RDW_INVALIDATE, RedrawWindow,
            ReleaseDC, RestoreDC, SaveDC, SelectObject, SetBkMode, SetDCBrushColor, SetTextColor,
            TRANSPARENT,
        },
    },
    System::Threading::GetCurrentThreadId,
    UI::{
        Controls::{
            DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED, ODT_MENU,
        },
        HiDpi::{
            GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI, SystemParametersInfoForDpi,
        },
        Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            FindWindowExW, GetClientRect, GetCursorPos, GetMenuItemCount, GetMenuItemInfoW,
            GetWindowRect, GetWindowThreadProcessId, HMENU, MENUINFO, MENUITEMINFOW, MFT_OWNERDRAW,
            MFT_SEPARATOR, MIIM_DATA, MIIM_FTYPE, MIIM_STRING, MIM_BACKGROUND, NONCLIENTMETRICSW,
            SM_CXMENUCHECK, SPI_GETNONCLIENTMETRICS, SendMessageW, SetMenuInfo, SetMenuItemInfoW,
            WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_NCDESTROY, WM_NCPAINT,
        },
    },
};

const SUBCLASS_ID: usize = 0x42544d4e;
const FRAME_SUBCLASS_ID: usize = 0x42544d46;
const ROW_HEIGHT: i32 = 28;
const SIDE_PADDING: i32 = 20;
const GROUP_PADDING: i32 = 8;

struct Row {
    text: Vec<u16>,
    separator: bool,
}

struct MenuStyle {
    app: AppHandle,
    menu: HMENU,
    rows: Vec<Row>,
    dpi: u32,
    font: HFONT,
    background: HBRUSH,
    width: u32,
    dark: bool,
    theme_color: String,
}

fn resolve_dpi(
    cursor_dpi: impl FnOnce() -> Option<u32>,
    fallback_dpi: impl FnOnce() -> Option<u32>,
) -> u32 {
    cursor_dpi().or_else(fallback_dpi).unwrap_or(96).max(96)
}

unsafe fn monitor_dpi(monitor: HMONITOR) -> Option<u32> {
    if monitor.is_invalid() {
        return None;
    }
    let (mut x, mut y) = (96, 96);
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }
        .ok()
        .map(|()| x)
}

fn effective_dpi(owner: HWND) -> u32 {
    // GetCursorPos returns ERROR_ACCESS_DENIED (0x80070005) while the session
    // is locked or on a secure desktop (for example during autostart before
    // unlock). Fall back to the owner/primary monitor, then 96 DPI; the menu
    // refreshes again on WM_INITMENUPOPUP once the user actually opens it.
    resolve_dpi(
        || {
            let mut cursor = POINT::default();
            unsafe {
                GetCursorPos(&mut cursor)
                    .ok()
                    .and_then(|()| monitor_dpi(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)))
            }
        },
        || unsafe { monitor_dpi(MonitorFromWindow(owner, MONITOR_DEFAULTTOPRIMARY)) },
    )
}

impl MenuStyle {
    fn px(&self, value: i32) -> i32 {
        (value * self.dpi as i32 + 48) / 96
    }

    fn background_color(&self) -> COLORREF {
        match (self.dark, self.theme_color.as_str()) {
            (true, "neutral") => COLORREF(0x202020),
            (true, "emerald") => COLORREF(0x221e16),
            (true, "amber") => COLORREF(0x161a1f),
            (true, _) => COLORREF(0x2b1c15),
            (false, "neutral") => COLORREF(0xfafafa),
            (false, "emerald") => COLORREF(0xf6f7f3),
            (false, "amber") => COLORREF(0xf0f5f8),
            (false, _) => COLORREF(0xfcf7f4),
        }
    }

    fn separator_color(&self) -> COLORREF {
        match (self.dark, self.theme_color.as_str()) {
            (true, "neutral") => COLORREF(0x505050),
            (true, "emerald") => COLORREF(0x383c2a),
            (true, "amber") => COLORREF(0x2b333d),
            (true, _) => COLORREF(0x4a3426),
            (false, "neutral") => COLORREF(0xdedede),
            (false, "emerald") => COLORREF(0xdee2d3),
            (false, "amber") => COLORREF(0xd4dfe8),
            (false, _) => COLORREF(0xf2e2d7),
        }
    }

    fn selected_color(&self) -> COLORREF {
        match (self.dark, self.theme_color.as_str()) {
            (true, "neutral") => COLORREF(0x353535),
            (true, "emerald") => COLORREF(0x343b1e),
            (true, "amber") => COLORREF(0x213142),
            (true, _) => COLORREF(0x523220),
            (false, "neutral") => COLORREF(0xeaeaea),
            (false, "emerald") => COLORREF(0xebf0dd),
            (false, "amber") => COLORREF(0xdcebf7),
            (false, _) => COLORREF(0xfaeadf),
        }
    }

    fn refresh(&mut self, owner: HWND) -> windows::core::Result<()> {
        self.dpi = effective_dpi(owner);
        let (theme, theme_color) = {
            let state = self.app.state::<AppState>();
            let store = state.store.lock().unwrap();
            (
                store.settings.theme.clone(),
                store.settings.theme_color.clone(),
            )
        };
        self.theme_color = theme_color;
        self.dark = match theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => {
                self.app
                    .get_window("main")
                    .and_then(|window| window.theme().ok())
                    != Some(Theme::Light)
            }
        };
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some(std::ptr::from_mut(&mut metrics).cast()),
                0,
                self.dpi,
            )?;
            metrics.lfMenuFont.lfHeight = -self.px(13);
            let font = CreateFontIndirectW(&metrics.lfMenuFont);
            if font.is_invalid() {
                return Err(windows::core::Error::from_win32());
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
            }
            self.font = font;
            let background = CreateSolidBrush(self.background_color());
            if background.is_invalid() {
                return Err(windows::core::Error::from_win32());
            }
            let info = MENUINFO {
                cbSize: std::mem::size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND,
                hbrBack: background,
                ..Default::default()
            };
            if let Err(error) = SetMenuInfo(self.menu, &info) {
                let _ = DeleteObject(HGDIOBJ(background.0));
                return Err(error);
            }
            if !self.background.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.background.0));
            }
            self.background = background;
            let dc = GetDC(Some(owner));
            if !dc.is_invalid() {
                let previous = SelectObject(dc, HGDIOBJ(self.font.0));
                let mut width = 0;
                for row in &self.rows {
                    let mut size = SIZE::default();
                    if !row.separator && GetTextExtentPoint32W(dc, &row.text, &mut size).as_bool() {
                        width = width.max(size.cx);
                    }
                }
                self.width = (width + self.px(SIDE_PADDING * 2)) as u32;
                SelectObject(dc, previous);
                ReleaseDC(Some(owner), dc);
            }
        }
        Ok(())
    }

    fn measure(&self, item: &mut MEASUREITEMSTRUCT) -> bool {
        let Some(index) = item.itemData.checked_sub(1) else {
            return false;
        };
        let Some(row) = self.rows.get(index) else {
            return false;
        };
        // USER32 adds the checkmark width to owner-drawn rows even with
        // MNS_NOCHECK. Include it in our measured padding instead of twice.
        item.itemWidth = self
            .width
            .saturating_sub(unsafe { GetSystemMetricsForDpi(SM_CXMENUCHECK, self.dpi) as u32 });
        item.itemHeight = if row.separator {
            self.px(GROUP_PADDING * 2) + 1
        } else {
            self.px(ROW_HEIGHT
                + if index == 0 || index + 1 == self.rows.len() {
                    GROUP_PADDING
                } else {
                    0
                })
        } as u32;
        true
    }

    fn draw(&mut self, item: &DRAWITEMSTRUCT) -> bool {
        let Some(index) = item.itemData.checked_sub(1) else {
            return false;
        };
        let Some(row) = self.rows.get(index) else {
            return false;
        };
        unsafe {
            prepare_frame(self.menu, self.dark);
            let saved = SaveDC(item.hDC);
            fill(item.hDC, &item.rcItem, self.background_color());
            if row.separator {
                let mut line = item.rcItem;
                line.top += (line.bottom - line.top) / 2;
                line.bottom = line.top + 1;
                fill(item.hDC, &line, self.separator_color());
            } else {
                let disabled = item.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
                let selected = item.itemState.0 & ODS_SELECTED.0 != 0 && !disabled;
                let mut rect = item.rcItem;
                if index == 0 {
                    rect.top += self.px(GROUP_PADDING);
                }
                if index + 1 == self.rows.len() {
                    rect.bottom -= self.px(GROUP_PADDING);
                }
                if selected {
                    fill(item.hDC, &rect, self.selected_color());
                }
                rect.left += self.px(SIDE_PADDING);
                rect.right -= self.px(SIDE_PADDING);
                SelectObject(item.hDC, HGDIOBJ(self.font.0));
                SetBkMode(item.hDC, TRANSPARENT);
                SetTextColor(
                    item.hDC,
                    if disabled {
                        COLORREF(0xa88b78)
                    } else if self.dark {
                        COLORREF(0xfcf3ed)
                    } else {
                        COLORREF(0x3b2518)
                    },
                );
                DrawTextW(
                    item.hDC,
                    &mut self.rows[index].text,
                    &mut rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
            let _ = RestoreDC(item.hDC, saved);
        }
        true
    }
}

fn border_color(dark: bool) -> COLORREF {
    if dark {
        COLORREF(0x4d3528)
    } else {
        COLORREF(0xf0dccf)
    }
}

unsafe fn prepare_frame(menu: HMENU, dark: bool) {
    unsafe {
        // Owner-draw receives a buffered DC, not the popup HWND. Resolve only
        // this thread's native menu window and verify its menu handle.
        let mut previous = None;
        let hwnd = loop {
            let Ok(hwnd) = FindWindowExW(None, previous, windows::core::w!("#32768"), None) else {
                return;
            };
            if GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId()
                && SendMessageW(hwnd, 0x01e1, None, None).0 == menu.0 as isize
            {
                break hwnd;
            }
            previous = Some(hwnd);
        };
        if GetWindowSubclass(hwnd, Some(frame_proc), FRAME_SUBCLASS_ID, None).as_bool() {
            return;
        }
        if !SetWindowSubclass(hwnd, Some(frame_proc), FRAME_SUBCLASS_ID, usize::from(dark))
            .as_bool()
        {
            return;
        }
        // The popup remains a native menu. DWM clips its corners; our non-client
        // paint replaces USER32's high-contrast rectangular border.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&DWMWCP_ROUND).cast(),
            std::mem::size_of_val(&DWMWCP_ROUND) as u32,
        );
        let border = border_color(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&border).cast(),
            std::mem::size_of_val(&border) as u32,
        );
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_FRAME | RDW_INVALIDATE);
    }
}

unsafe extern "system" fn frame_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if message == WM_NCPAINT {
        let mut window = RECT::default();
        let mut client = RECT::default();
        let mut origin = POINT::default();
        unsafe {
            if GetWindowRect(hwnd, &mut window).is_ok()
                && GetClientRect(hwnd, &mut client).is_ok()
                && ClientToScreen(hwnd, &mut origin).as_bool()
            {
                let dc = GetWindowDC(Some(hwnd));
                if !dc.is_invalid() {
                    let saved = SaveDC(dc);
                    let x = origin.x - window.left;
                    let y = origin.y - window.top;
                    ExcludeClipRect(dc, x, y, x + client.right, y + client.bottom);
                    let rect = RECT {
                        left: 0,
                        top: 0,
                        right: window.right - window.left,
                        bottom: window.bottom - window.top,
                    };
                    fill(
                        dc,
                        &rect,
                        if data != 0 {
                            COLORREF(0x202020)
                        } else {
                            COLORREF(0xfafafa)
                        },
                    );
                    SetDCBrushColor(dc, border_color(data != 0));
                    FrameRect(dc, &rect, HBRUSH(GetStockObject(DC_BRUSH).0));
                    let _ = RestoreDC(dc, saved);
                    ReleaseDC(Some(hwnd), dc);
                    return LRESULT(0);
                }
            }
        }
    } else if message == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(frame_proc), id);
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

unsafe fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
    unsafe {
        SetDCBrushColor(dc, color);
        FillRect(dc, rect, HBRUSH(GetStockObject(DC_BRUSH).0));
    }
}

impl Drop for MenuStyle {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
            }
            if !self.background.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.background.0));
            }
        }
    }
}

unsafe extern "system" fn menu_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let style = unsafe { &mut *(data as *mut MenuStyle) };
    match message {
        WM_INITMENUPOPUP if wparam.0 == style.menu.0 as usize => {
            if let Err(error) = style.refresh(hwnd) {
                crate::host_error!("更新托盘菜单外观失败：{error}");
            }
        }
        WM_MEASUREITEM if lparam.0 != 0 => {
            let item = unsafe { &mut *(lparam.0 as *mut MEASUREITEMSTRUCT) };
            if item.CtlType == ODT_MENU && style.measure(item) {
                return LRESULT(1);
            }
        }
        WM_DRAWITEM if lparam.0 != 0 => {
            let item = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            if item.CtlType == ODT_MENU && item.hwndItem.0 == style.menu.0 && style.draw(item) {
                return LRESULT(1);
            }
        }
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(menu_proc), id);
            drop(Box::from_raw(data as *mut MenuStyle));
        },
        _ => (),
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

pub fn prepare(
    tray: &tauri::tray::TrayIcon,
    menu: &tauri::menu::Menu<tauri::Wry>,
) -> tauri::Result<()> {
    let handle = menu.hpopupmenu()?;
    let app = tray.app_handle().clone();
    tray.with_inner_tray_icon(move |tray| -> std::io::Result<()> {
        let hwnd = HWND(tray.window_handle());
        let menu = HMENU(handle as *mut _);
        let mut style = Box::new(MenuStyle {
            app,
            menu,
            rows: vec![],
            dpi: 96,
            font: HFONT::default(),
            background: HBRUSH::default(),
            width: 112,
            dark: true,
            theme_color: "ocean".into(),
        });
        let mut item_types = Vec::new();
        unsafe {
            for index in 0..GetMenuItemCount(Some(menu)) {
                let mut text = vec![0u16; 512];
                let mut info = MENUITEMINFOW {
                    cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_STRING | MIIM_FTYPE,
                    dwTypeData: windows::core::PWSTR(text.as_mut_ptr()),
                    cch: text.len() as u32,
                    ..Default::default()
                };
                GetMenuItemInfoW(menu, index as u32, true, &mut info)
                    .map_err(std::io::Error::other)?;
                text.truncate(info.cch as usize);
                let separator = info.fType.contains(MFT_SEPARATOR);
                style.rows.push(Row { text, separator });
                item_types.push(info.fType);
            }
        }
        // Prepare GDI resources and install the subclass before switching menu
        // items to MFT_OWNERDRAW so any failure leaves the default menu usable.
        style.refresh(hwnd).map_err(std::io::Error::other)?;
        let data = Box::into_raw(style);
        if !unsafe { SetWindowSubclass(hwnd, Some(menu_proc), SUBCLASS_ID, data as usize) }
            .as_bool()
        {
            return Err(preserve_error_across_cleanup(
                std::io::Error::last_os_error(),
                || {
                    let clear = MENUINFO {
                        cbSize: std::mem::size_of::<MENUINFO>() as u32,
                        fMask: MIM_BACKGROUND,
                        hbrBack: HBRUSH::default(),
                        ..Default::default()
                    };
                    unsafe {
                        let _ = SetMenuInfo(menu, &clear);
                        drop(Box::from_raw(data));
                    }
                },
            ));
        }
        unsafe {
            for (index, item_type) in item_types.into_iter().enumerate() {
                let info = MENUITEMINFOW {
                    cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE | MIIM_DATA,
                    fType: item_type | MFT_OWNERDRAW,
                    dwItemData: index + 1,
                    ..Default::default()
                };
                SetMenuItemInfoW(menu, index as u32, true, &info).map_err(std::io::Error::other)?;
            }
        }
        Ok(())
    })??;
    Ok(())
}

fn preserve_error_across_cleanup(error: std::io::Error, cleanup: impl FnOnce()) -> std::io::Error {
    cleanup();
    error
}

#[cfg(test)]
mod tests {
    use super::{preserve_error_across_cleanup, resolve_dpi};
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, SetLastError, WIN32_ERROR};

    #[test]
    fn resolve_dpi_prefers_cursor_monitor_when_available() {
        assert_eq!(resolve_dpi(|| Some(144), || unreachable!()), 144);
    }

    #[test]
    fn resolve_dpi_falls_back_when_cursor_is_inaccessible() {
        assert_eq!(resolve_dpi(|| None, || Some(120)), 120);
        assert_eq!(resolve_dpi(|| None, || None), 96);
    }

    #[test]
    fn resolve_dpi_clamps_below_96() {
        assert_eq!(resolve_dpi(|| Some(72), || Some(144)), 96);
        assert_eq!(resolve_dpi(|| None, || Some(0)), 96);
    }

    #[test]
    fn subclass_cleanup_does_not_clobber_captured_os_error() {
        unsafe { SetLastError(ERROR_ACCESS_DENIED) };
        let error = preserve_error_across_cleanup(std::io::Error::last_os_error(), || unsafe {
            SetLastError(WIN32_ERROR(0));
        });
        assert_eq!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED.0 as i32));
    }
}
