#[cfg(not(target_os = "macos"))]
use crate::models::CommandItem;
use crate::{models::AppEntry, storage::Result};
#[cfg(not(target_os = "macos"))]
use sha2::{Digest, Sha256};
#[cfg(not(target_os = "macos"))]
use std::collections::HashSet;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "macos"))]
use walkdir::WalkDir;

pub(crate) mod cache;
mod icon_cache;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::application_name;
pub(crate) mod monitor;

#[cfg(windows)]
struct ComApartment(bool);

#[cfg(windows)]
impl ComApartment {
    fn new() -> Self {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

#[cfg(windows)]
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn discover() -> Vec<AppEntry> {
    #[cfg(windows)]
    let _com = ComApartment::new();
    let roots = discovery_roots();
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for (root, depth, source) in roots {
        for entry in WalkDir::new(root)
            .max_depth(depth)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.into_path();
            let extension = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if !["lnk", "exe", "url"].contains(&extension.as_str()) {
                continue;
            }
            let file_name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if excluded(&file_name) {
                continue;
            }
            let title = display_name(&path).unwrap_or_else(|| file_name.clone());
            if !seen.insert(title.to_lowercase()) {
                continue;
            }
            seen.insert(file_name.to_lowercase());
            let hash = format!(
                "{:x}",
                Sha256::digest(path.to_string_lossy().to_lowercase().as_bytes())
            );
            let mut keywords = Vec::new();
            if !file_name.eq_ignore_ascii_case(&title) {
                keywords.push(file_name.clone());
            }
            // Windows exposes this conventional command separately from its localized label.
            if file_name == "Command Prompt" {
                keywords.push("cmd".into());
            }
            let command = CommandItem {
                id: format!("app:{}", &hash[..20]),
                title,
                subtitle: source.into(),
                kind: "app".into(),
                icon: None,
                keywords,
            };
            entries.push(AppEntry { command, path });
        }
    }
    match shell_apps(&seen) {
        Ok(apps) => {
            for app in apps {
                if !excluded(&app.command.title) && seen.insert(app.command.title.to_lowercase()) {
                    entries.push(app);
                }
            }
        }
        Err(error) => crate::host_error!("Windows 应用目录读取失败：{error}"),
    }
    entries.sort_by(|a, b| a.command.title.cmp(&b.command.title));
    entries
}

#[cfg(not(target_os = "macos"))]
fn excluded(title: &str) -> bool {
    let name = title.to_lowercase();
    name.contains("uninstall") || title.contains("卸载") || name == "bbar"
}

#[cfg(windows)]
fn take_shell_string(value: windows::core::PWSTR) -> String {
    let text = unsafe { value.to_string() }.unwrap_or_default();
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(value.0.cast())) };
    text
}

#[cfg(windows)]
fn discovery_roots() -> Vec<(PathBuf, usize, &'static str)> {
    use windows::Win32::UI::Shell::*;
    // Keep existing start-menu path spelling so pinned command IDs stay stable.
    let mut roots: Vec<_> = ["APPDATA", "PROGRAMDATA"]
        .into_iter()
        .filter_map(|variable| {
            std::env::var_os(variable).map(|dir| {
                (
                    Path::new(&dir).join("Microsoft/Windows/Start Menu/Programs"),
                    3,
                    "开始菜单应用",
                )
            })
        })
        .collect();
    roots.extend(
        [
            (FOLDERID_Desktop, 1, "桌面应用"),
            (FOLDERID_PublicDesktop, 1, "公共桌面应用"),
        ]
        .into_iter()
        .filter_map(|(id, depth, source)| {
            unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) }
                .ok()
                .map(|path| (PathBuf::from(take_shell_string(path)), depth, source))
        }),
    );
    roots
}

#[cfg(not(any(windows, target_os = "macos")))]
fn discovery_roots() -> Vec<(PathBuf, usize, &'static str)> {
    Vec::new()
}

#[cfg(windows)]
fn display_name(path: &Path) -> Option<String> {
    use windows::{Win32::UI::Shell::*, core::PCWSTR};
    let wide = shell_path(path);
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    let name = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?;
    Some(take_shell_string(name))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn display_name(_path: &Path) -> Option<String> {
    None
}

#[cfg(windows)]
fn shell_apps(known_names: &HashSet<String>) -> Result<Vec<AppEntry>> {
    use windows::{
        Win32::{
            Foundation::PROPERTYKEY,
            UI::Shell::{PropertiesSystem::PSGetPropertyKeyFromName, *},
        },
        core::{Interface, w},
    };
    unsafe {
        let mut package_key = PROPERTYKEY::default();
        PSGetPropertyKeyFromName(
            w!("System.AppUserModel.PackageFamilyName"),
            &mut package_key,
        )
        .map_err(|e| e.to_string())?;
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
            .map_err(|e| e.to_string())?;
        let enumerator: IEnumShellItems = folder
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| e.to_string())?;
        let mut apps = Vec::new();
        loop {
            let mut items = [None];
            let mut count = 0;
            enumerator
                .Next(&mut items, Some(&mut count))
                .map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            let item = items[0].take().expect("enumerated shell item");
            let title = take_shell_string(
                item.GetDisplayName(SIGDN_NORMALDISPLAY)
                    .map_err(|e| e.to_string())?,
            );
            if excluded(&title) || known_names.contains(&title.to_lowercase()) {
                continue;
            }
            // Win32 shortcuts follow the start-menu depth policy; AppsFolder supplements packages.
            let properties: IShellItem2 = item.cast().map_err(|e| e.to_string())?;
            let Ok(package) = properties.GetString(&package_key) else {
                continue;
            };
            if take_shell_string(package).is_empty() {
                continue;
            }
            let parsing_name = take_shell_string(
                item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)
                    .map_err(|e| e.to_string())?,
            );
            let hash = format!(
                "{:x}",
                Sha256::digest(parsing_name.to_lowercase().as_bytes())
            );
            apps.push(AppEntry {
                command: CommandItem {
                    id: format!("app:{}", &hash[..20]),
                    title,
                    subtitle: "Windows 应用".into(),
                    kind: "app".into(),
                    icon: None,
                    keywords: Vec::new(),
                },
                path: PathBuf::from(format!("shell:AppsFolder\\{parsing_name}")),
            });
        }
        Ok(apps)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn shell_apps(_known_names: &HashSet<String>) -> Result<Vec<AppEntry>> {
    Ok(Vec::new())
}

#[cfg(windows)]
fn normalize_shell_path(path: &Path) -> String {
    // Shell APIs do not accept the mixed separators accepted by std::fs.
    path.to_string_lossy().replace('/', "\\")
}

#[cfg(windows)]
fn shell_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    // Shell APIs do not accept the mixed separators accepted by std::fs.
    path.as_os_str()
        .encode_wide()
        .map(|c| {
            if c == u16::from(b'/') {
                u16::from(b'\\')
            } else {
                c
            }
        })
        .chain(Some(0))
        .collect()
}

/// Delegate launching a file, shortcut, executable, or URL to `explorer.exe`
/// via `IShellDispatch2::ShellExecute` so the launched process is parented by
/// Explorer and does not inherit bBar's process tree or Job Object.
#[cfg(windows)]
pub(crate) fn shell_execute_via_explorer(
    file: &str,
    arguments: Option<&str>,
    directory: Option<&str>,
    verb: Option<&str>,
    show: i32,
) -> std::result::Result<(), windows::core::Error> {
    use windows::{
        Win32::{
            System::{
                Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, IDispatch, IServiceProvider},
                Variant::VARIANT,
            },
            UI::Shell::{
                CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
                SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
                ShellWindows,
            },
        },
        core::{BSTR, Interface},
    };
    let _com = ComApartment::new();
    unsafe {
        let shell_windows: IShellWindows =
            CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let mut hwnd = 0i32;
        let desktop = shell_windows.FindWindowSW(
            &VARIANT::from(CSIDL_DESKTOP as i32),
            &VARIANT::default(),
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )?;
        let service_provider: IServiceProvider = desktop.cast()?;
        let browser: IShellBrowser = service_provider.QueryService(&SID_STopLevelBrowser)?;
        let view = browser.QueryActiveShellView()?;
        let background: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
        let folder_view: IShellFolderViewDual = background.cast()?;
        let dispatch: IShellDispatch2 = folder_view.Application()?.cast()?;
        let args_variant = arguments.map(VARIANT::from).unwrap_or_default();
        let dir_variant = directory.map(VARIANT::from).unwrap_or_default();
        let verb_variant = verb.map(VARIANT::from).unwrap_or_default();
        dispatch.ShellExecute(
            &BSTR::from(file),
            &args_variant,
            &dir_variant,
            &verb_variant,
            &VARIANT::from(show),
        )
    }
}

#[cfg(windows)]
fn is_shell_or_uri_target(target: &str) -> bool {
    let Some((scheme, _)) = target.split_once(':') else {
        return false;
    };
    // Exclude drive letters such as `C:\...` (length 1).
    scheme.len() > 1
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

#[cfg(windows)]
pub fn open(path: &Path) -> Result<()> {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{PCWSTR, w},
    };
    let target = normalize_shell_path(path);
    if (is_shell_or_uri_target(&target) || path.exists())
        && shell_execute_via_explorer(&target, None, None, Some("open"), SW_SHOWNORMAL.0).is_ok()
    {
        return Ok(());
    }
    let _com = ComApartment::new();
    let wide = shell_path(path);
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err(format!(
            "无法打开目标（Windows 错误 {}）",
            result.0 as isize
        ));
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn open(_path: &Path) -> Result<()> {
    Err("当前版本仅支持 Windows 应用启动".into())
}

#[cfg(windows)]
pub fn run_as_admin(path: &Path) -> Result<bool> {
    use windows::{
        Win32::{
            Foundation::ERROR_CANCELLED,
            UI::{
                Shell::{
                    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
                },
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{PCWSTR, w},
    };
    let _com = ComApartment::new();
    let wide = shell_path(path);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(wide.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
        Err(error) => Err(format!("无法以管理员身份打开：{error}")),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn run_as_admin(_path: &Path) -> Result<bool> {
    Err("当前版本仅支持 Windows 管理员启动".into())
}

#[cfg(windows)]
pub fn reveal_file(path: &Path) -> Result<()> {
    use windows::{
        Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName},
        },
        core::PCWSTR,
    };
    let _com = ComApartment::new();
    let wide = shell_path(path);
    let mut item = std::ptr::null_mut();
    unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut item, 0, None) }
        .map_err(|error| format!("无法定位文件：{error}"))?;
    let result = unsafe { SHOpenFolderAndSelectItems(item, None, 0) };
    unsafe { CoTaskMemFree(Some(item.cast())) };
    result.map_err(|error| format!("无法打开所在文件夹：{error}"))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn reveal_file(_path: &Path) -> Result<()> {
    Err("当前版本仅支持 Windows 文件定位".into())
}

#[cfg(windows)]
pub(crate) fn icon(path: &Path) -> Option<String> {
    use crate::isolated_worker::{Request, TIMEOUT, Worker};
    Worker::start()
        .ok()?
        .call(&Request::Icon { path: path.into() }, TIMEOUT, || false)
        .ok()?
        .as_str()
        .map(str::to_owned)
}

#[cfg(windows)]
pub(crate) fn extract_icon(path: &Path) -> Option<String> {
    use windows::{Win32::UI::Shell::*, core::PCWSTR};
    let _com = ComApartment::new();

    // Explorer resolves the IconFile value of an Internet Shortcut before
    // painting its desktop icon. IShellItemImageFactory does not consistently
    // do that for .url files and may return the generic blank-document icon.
    // Resolve a declared .ico file first; resource icons in EXE/DLL files still
    // use the shortcut's shell handler so their IconIndex is preserved.
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("url"))
        && let Some(icon_path) = internet_shortcut_icon(path)
    {
        let wide = shell_path(&icon_path);
        if let Ok(item) = unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
            && let Some(icon) = shell_item_icon(&item)
        {
            return Some(icon);
        }
    }

    let wide = shell_path(path);
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    shell_item_icon(&item)
}

#[cfg(windows)]
fn internet_shortcut_icon(path: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(path).ok()?;
    let text = if bytes.starts_with(&[0xff, 0xfe]) {
        String::from_utf16(
            &bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                .collect::<Vec<_>>(),
        )
        .ok()?
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        String::from_utf16(
            &bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|chunk| u16::from_be_bytes([chunk[0], chunk[1]]))
                .collect::<Vec<_>>(),
        )
        .ok()?
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let mut in_shortcut = false;
    let value = text.lines().find_map(|line| {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.starts_with('[') {
            in_shortcut = line.eq_ignore_ascii_case("[InternetShortcut]");
        }
        if !in_shortcut {
            return None;
        }
        let (key, value) = line.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("IconFile")
            .then(|| value.trim())
    })?;
    let value = value.trim_matches(['"', '\'']);
    if value.is_empty() {
        return None;
    }
    let icon = PathBuf::from(value);
    if !icon
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ico"))
    {
        return None;
    }
    let icon = if icon.is_absolute() {
        icon
    } else {
        path.parent()?.join(icon)
    };
    icon.is_file().then_some(icon)
}

#[cfg(windows)]
fn png_data(mut rgba: Vec<u8>, width: u32, height: u32) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if pixel[3] > 0 && pixel[3] < 255 {
            let alpha = u32::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().ok()?.write_image_data(&rgba).ok()?;
    }
    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(windows)]
fn shell_item_icon(item: &windows::Win32::UI::Shell::IShellItem) -> Option<String> {
    use std::mem::size_of;
    use windows::{
        Win32::{Foundation::SIZE, Graphics::Gdi::*, UI::Shell::*},
        core::Interface,
    };
    let factory: IShellItemImageFactory = item.cast().ok()?;
    unsafe {
        // Request enough detail for high-DPI launcher tiles, retaining larger source images.
        let bitmap = factory
            .GetImage(
                SIZE { cx: 128, cy: 128 },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        let mut details = BITMAP::default();
        if GetObjectW(
            HGDIOBJ(bitmap.0),
            size_of::<BITMAP>() as i32,
            Some((&mut details as *mut BITMAP).cast()),
        ) == 0
        {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: details.bmWidth,
                biHeight: -details.bmHeight.abs(),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let height = details.bmHeight.unsigned_abs();
        let mut pixels = vec![0; details.bmWidth as usize * height as usize * 4];
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        if lines == 0 {
            return None;
        }
        png_data(pixels, details.bmWidth as u32, height)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn icon(_path: &Path) -> Option<String> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[test]
    fn windows_shell_icon_accepts_mixed_separators() {
        let executable = std::path::PathBuf::from(format!(
            "{}/explorer.exe",
            std::env::var("SystemRoot").unwrap()
        ));
        let data_url = extract_icon(&executable).expect("Windows Explorer has a shell icon");
        let bytes = STANDARD
            .decode(data_url.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut image = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut image).unwrap();
        assert!(frame.width >= 128 && frame.height >= 128);
    }

    #[test]
    fn windows_shell_icon_selects_high_resolution_frame_and_shortcut_icon() {
        use windows::{
            Win32::{
                System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile},
                UI::Shell::{IShellLinkW, ShellLink},
            },
            core::{Interface, PCWSTR},
        };
        let directory = tempfile::tempdir().unwrap();
        let icon_path = directory.path().join("resolution.ico");
        let mut frames = Vec::new();
        for (size, color) in [(48_u32, [255, 0, 0, 255]), (256, [0, 255, 0, 255])] {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, size, size);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&color.repeat((size * size) as usize))
                .unwrap();
            frames.push((size, bytes));
        }
        let mut ico = vec![0, 0, 1, 0, 2, 0];
        let mut offset = 6 + 16 * frames.len() as u32;
        for (size, bytes) in &frames {
            ico.extend_from_slice(&[*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
            ico.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            ico.extend_from_slice(&offset.to_le_bytes());
            offset += bytes.len() as u32;
        }
        for (_, bytes) in frames {
            ico.extend_from_slice(&bytes);
        }
        std::fs::write(&icon_path, ico).unwrap();

        let _com = ComApartment::new();
        let shortcut_path = directory.path().join("custom-icon.lnk");
        unsafe {
            let shortcut: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let target = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("explorer.exe");
            shortcut
                .SetPath(PCWSTR(shell_path(&target).as_ptr()))
                .unwrap();
            shortcut
                .SetIconLocation(PCWSTR(shell_path(&icon_path).as_ptr()), 0)
                .unwrap();
            let file: IPersistFile = shortcut.cast().unwrap();
            file.Save(PCWSTR(shell_path(&shortcut_path).as_ptr()), true)
                .unwrap();
        }

        let url_path = directory.path().join("custom-icon.url");
        std::fs::write(
            &url_path,
            format!(
                "[InternetShortcut]\r\nURL=steam://rungameid/322330\r\nIconFile={}\r\nIconIndex=0\r\n",
                icon_path.display()
            ),
        )
        .unwrap();

        for path in [&icon_path, &shortcut_path, &url_path] {
            let data_url = extract_icon(path).unwrap();
            let bytes = STANDARD
                .decode(data_url.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap();
            let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            let mut image = vec![0; reader.output_buffer_size().unwrap()];
            let frame = reader.next_frame(&mut image).unwrap();
            assert!(frame.width >= 128 && frame.height >= 128);
            let center = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
            assert_eq!(
                &image[center..center + 4],
                &[0, 255, 0, 255],
                "{} must use the large frame",
                path.display()
            );
        }
    }

    #[test]
    #[ignore = "reads this computer's installed applications; run explicitly for comparison"]
    fn inspect_installed_application_search() {
        let mut apps = discover();
        for entry in &mut apps {
            entry.command.icon = icon(&entry.path).map(Into::into);
        }
        let commands: Vec<_> = apps.iter().map(|entry| entry.command.clone()).collect();
        let queries = [
            "vs",
            "visual",
            "native",
            "x64",
            "wx",
            "weixin",
            "vsc",
            "vscode",
            "code",
            "chrome",
            "记事本",
            "jsb",
            "计算器",
            "画图",
            "终端",
            "控制面板",
            "文件资源管理器",
            "explorer",
            "cmd",
            "powershell",
            "qq",
            "edge",
            "notepad",
            "calc",
        ];
        let results: Vec<_> = queries.into_iter().map(|query| {
            let matches = crate::search::search(query, &commands, &[], &[], &[]);
            serde_json::json!({"query":query,"results":matches.iter().map(|entry| &entry.command.title).collect::<Vec<_>>()})
        }).collect();
        let report = serde_json::json!({"applications":apps.iter().map(|entry| serde_json::json!({"id":entry.command.id,"title":entry.command.title,"keywords":entry.command.keywords,"icon":entry.command.icon.is_some(),"launch":entry.path})).collect::<Vec<_>>(),"queries":results});
        let output = std::env::var_os("BBAR_SEARCH_REPORT")
            .expect("set BBAR_SEARCH_REPORT to an output file");
        std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        assert!(
            apps.iter()
                .any(|entry| entry.command.title == "Windows PowerShell")
        );
    }

    #[test]
    fn detects_shell_and_uri_targets_without_confusing_drive_paths() {
        assert!(!is_shell_or_uri_target(r"C:\Program Files\App\app.exe"));
        assert!(!is_shell_or_uri_target(r"\\server\share\app.exe"));
        assert!(is_shell_or_uri_target(
            r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ));
        assert!(is_shell_or_uri_target("ms-settings:display"));
        assert!(is_shell_or_uri_target("https://example.com"));
    }

    #[test]
    fn explorer_delegated_launch_detaches_from_current_process() {
        use std::time::{Duration, Instant};
        use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

        let dir = tempfile::tempdir().unwrap();
        let output_file = dir.path().join("parent.txt");
        let output_literal = output_file.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$p = Get-CimInstance Win32_Process -Filter ('ProcessId=' + $PID); \
             $pp = Get-Process -Id $p.ParentProcessId -ErrorAction SilentlyContinue; \
             Set-Content -LiteralPath '{output_literal}' -Value ($p.ParentProcessId.ToString() + ',' + $pp.ProcessName)"
        );
        let args = format!(
            "-NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -Command \"{}\"",
            script.replace('"', "\\\"")
        );
        let powershell = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");

        shell_execute_via_explorer(
            &powershell.to_string_lossy(),
            Some(&args),
            Some(&dir.path().to_string_lossy()),
            Some("open"),
            SW_HIDE.0,
        )
        .expect("explorer ShellExecute should succeed in an interactive desktop session");

        let deadline = Instant::now() + Duration::from_secs(10);
        let content = loop {
            if let Ok(text) = std::fs::read_to_string(&output_file)
                && !text.trim().is_empty()
            {
                break text;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for explorer-launched process"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut parts = content.trim().splitn(2, ',');
        let parent_pid: u32 = parts.next().unwrap().parse().unwrap();
        let parent_name = parts.next().unwrap_or("");
        assert_ne!(parent_pid, std::process::id());
        assert!(
            parent_name.eq_ignore_ascii_case("explorer"),
            "expected parent process to be explorer, got {parent_name} (pid={parent_pid})"
        );
    }
}

#[cfg(target_os = "macos")]
pub fn discover() -> Vec<AppEntry> {
    macos::discover()
}
#[cfg(target_os = "macos")]
fn discovery_roots() -> Vec<(PathBuf, usize, &'static str)> {
    macos::roots()
}
#[cfg(target_os = "macos")]
pub fn open(path: &Path) -> Result<()> {
    macos::open(path)
}
#[cfg(target_os = "macos")]
pub fn reveal_file(path: &Path) -> Result<()> {
    macos::reveal(path)
}
#[cfg(target_os = "macos")]
pub fn run_as_admin(_path: &Path) -> Result<bool> {
    Err("macOS 不提供此管理员启动入口".into())
}
#[cfg(target_os = "macos")]
pub(crate) fn icon(path: &Path) -> Option<String> {
    macos::icon(path)
}
