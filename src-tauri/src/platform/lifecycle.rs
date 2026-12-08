use tauri::{
    App,
    menu::{Menu, PredefinedMenuItem, Submenu},
};

pub fn setup(app: &App) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &Submenu::with_items(
                app,
                "bBar",
                true,
                &[
                    &PredefinedMenuItem::about(app, None, None)?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::hide(app, None)?,
                    &PredefinedMenuItem::hide_others(app, None)?,
                    &PredefinedMenuItem::show_all(app, None)?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::quit(app, Some("退出 bBar"))?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "编辑",
                true,
                &[
                    &PredefinedMenuItem::undo(app, None)?,
                    &PredefinedMenuItem::redo(app, None)?,
                    &PredefinedMenuItem::separator(app)?,
                    &PredefinedMenuItem::cut(app, None)?,
                    &PredefinedMenuItem::copy(app, None)?,
                    &PredefinedMenuItem::paste(app, None)?,
                    &PredefinedMenuItem::select_all(app, None)?,
                ],
            )?,
        ],
    )?;
    app.set_menu(menu)?;
    Ok(())
}

pub fn tray_icon() -> tauri::image::Image<'static> {
    // Use the application's existing silhouette as a monochrome template;
    // macOS supplies the appropriate light/dark menu-bar tint.
    let mut icon = image::load_from_memory(include_bytes!("../../icons/32x32.png"))
        .expect("bundled icon")
        .into_rgba8();
    for pixel in icon.pixels_mut() {
        let luminance =
            (u32::from(pixel[0]) * 54 + u32::from(pixel[1]) * 183 + u32::from(pixel[2]) * 19) / 256;
        pixel[3] = (u32::from(pixel[3]) * luminance / 255) as u8;
        pixel[0] = 0;
        pixel[1] = 0;
        pixel[2] = 0;
    }
    tauri::image::Image::new_owned(icon.into_raw(), 32, 32)
}
