use crate::plugins;
use image::ImageReader;
use resvg::{tiny_skia, usvg};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};
use tauri::image::Image;

const SIZE: u32 = 256;
const PLUGIN_SIZE: u32 = 224;
const BADGE_SIZE: u32 = 104;
const MAX_BYTES: u64 = 1024 * 1024;
const HOST_ICON: &[u8] = include_bytes!("../../icons/128x128.png");

pub(super) fn icon(root: &Path, name: Option<&str>) -> Image<'static> {
    let host = raster(HOST_ICON).expect("embedded bBar icon is a valid PNG");
    let plugin = name.and_then(|name| load(root, name));
    let mut canvas = tiny_skia::Pixmap::new(SIZE, SIZE).unwrap();
    if let Some(plugin) = plugin {
        fit(&mut canvas, &plugin, SIZE - PLUGIN_SIZE, 0, PLUGIN_SIZE);
        fit(&mut canvas, &host, 0, SIZE - BADGE_SIZE, BADGE_SIZE);
    } else {
        fit(&mut canvas, &host, 0, 0, SIZE);
    }
    // Tauri expects straight RGBA; tiny-skia renders and scales premultiplied RGBA.
    let rgba = canvas
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    Image::new_owned(rgba, SIZE, SIZE)
}

fn load(root: &Path, name: &str) -> Option<tiny_skia::Pixmap> {
    let path = plugins::resource_path(root, name).ok()?;
    let mime = mime_guess::from_path(&path).first_raw()?;
    if !["image/png", "image/jpeg", "image/webp", "image/svg+xml"].contains(&mime) {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let pixmap = if mime == "image/svg+xml" {
        svg(&bytes)?
    } else {
        raster(&bytes)?
    };
    pixmap
        .pixels()
        .iter()
        .any(|pixel| pixel.alpha() != 0)
        .then_some(pixmap)
}

fn raster(bytes: &[u8]) -> Option<tiny_skia::Pixmap> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.into_rgba8();
    let mut pixmap = tiny_skia::Pixmap::new(image.width(), image.height())?;
    for (pixel, source) in pixmap.pixels_mut().iter_mut().zip(image.pixels()) {
        let [r, g, b, a] = source.0;
        *pixel = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    Some(pixmap)
}

fn svg(bytes: &[u8]) -> Option<tiny_skia::Pixmap> {
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            // Embedded bitmaps use the same decode limits as standalone icons.
            resolve_data: Box::new(|mime, bytes, options| {
                raster(&bytes)?;
                usvg::ImageHrefResolver::default_data_resolver()(mime, bytes, options)
            }),
            // A plugin icon cannot load files outside its package or remote resources.
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(std::str::from_utf8(bytes).ok()?, &options).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(PLUGIN_SIZE, PLUGIN_SIZE)?;
    let scale = PLUGIN_SIZE as f32 / tree.size().width().max(tree.size().height());
    let x = (PLUGIN_SIZE as f32 - tree.size().width() * scale) / 2.0;
    let y = (PLUGIN_SIZE as f32 - tree.size().height() * scale) / 2.0;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, x, y),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

fn fit(canvas: &mut tiny_skia::Pixmap, source: &tiny_skia::Pixmap, x: u32, y: u32, size: u32) {
    let scale = size as f32 / source.width().max(source.height()) as f32;
    let x = x as f32 + (size as f32 - source.width() as f32 * scale) / 2.0;
    let y = y as f32 + (size as f32 - source.height() as f32 * scale) / 2.0;
    canvas.draw_pixmap(
        0,
        0,
        source.as_ref(),
        &tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bicubic,
            ..Default::default()
        },
        tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, x, y),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(image: &Image<'_>, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * image.width() as usize + x) * 4;
        image.rgba()[offset..offset + 4].try_into().unwrap()
    }

    #[test]
    fn plugin_icons_have_distinct_artwork_and_the_same_lower_left_badge() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let fixture = icon(&root.join("tests/fixtures/ui-probe"), Some("icon.svg"));
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("icon.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><circle cx="64" cy="64" r="56" fill="#2378bc"/></svg>"##,
        )
        .unwrap();
        let other = icon(directory.path(), Some("icon.svg"));
        assert_ne!(fixture.rgba(), other.rgba());
        assert_eq!(pixel(&fixture, 52, 220), pixel(&other, 52, 220));
        assert!(pixel(&fixture, 52, 220)[3] > 0);
        assert_eq!(pixel(&fixture, 0, 0)[3], 0);
    }

    #[test]
    fn raster_preserves_aspect_ratio_and_straight_alpha() {
        let directory = tempfile::tempdir().unwrap();
        image::RgbaImage::from_pixel(80, 40, image::Rgba([240, 60, 30, 128]))
            .save(directory.path().join("icon.png"))
            .unwrap();
        let result = icon(directory.path(), Some("icon.png"));
        let center = pixel(&result, 180, 110);
        assert!(center[0].abs_diff(240) <= 1);
        assert_eq!(center[3], 128);
        assert_eq!(pixel(&result, 180, 20)[3], 0);
        assert_eq!(pixel(&result, 180, 210)[3], 0);
    }

    #[test]
    fn missing_invalid_oversized_or_external_icons_use_the_host_fallback() {
        let directory = tempfile::tempdir().unwrap();
        let fallback = icon(directory.path(), None);
        std::fs::write(directory.path().join("bad.svg"), "invalid").unwrap();
        std::fs::write(
            directory.path().join("huge.png"),
            vec![0; MAX_BYTES as usize + 1],
        )
        .unwrap();
        for name in ["missing.png", "bad.svg", "huge.png", "../icon.png"] {
            assert_eq!(icon(directory.path(), Some(name)).rgba(), fallback.rgba());
        }
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("external.png");
        std::fs::write(&path, HOST_ICON).unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><image href="{}" width="64" height="64"/></svg>"#,
            path.to_string_lossy().replace('\\', "/")
        );
        std::fs::write(directory.path().join("external.svg"), svg).unwrap();
        assert_eq!(
            icon(directory.path(), Some("external.svg")).rgba(),
            fallback.rgba()
        );
    }

    #[test]
    fn svg_opacity_is_unpremultiplied_for_tauri() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("alpha.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="red" opacity="0.5"/></svg>"#).unwrap();
        assert_eq!(
            pixel(&icon(directory.path(), Some("alpha.svg")), 180, 110),
            [255, 0, 0, 128]
        );
    }
}
