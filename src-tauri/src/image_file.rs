use crate::sdk::{Error, Result};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use resvg::{tiny_skia, usvg};
use std::{
    io::Cursor,
    sync::{Arc, OnceLock},
};

pub const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_SVG_BYTES: usize = 8 * 1024 * 1024;
static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();

pub fn supported(mime: &str) -> bool {
    matches!(
        mime,
        "image/svg+xml" | "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/bmp"
    )
}

pub fn decode(bytes: &[u8], mime: &str) -> Result<RgbaImage> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::limit("预览图片文件不能超过 32 MiB"));
    }
    if mime == "image/svg+xml" {
        svg(bytes)
    } else {
        raster(bytes)
    }
}

fn check_size(width: u32, height: u32) -> Result<()> {
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > crate::clipboard_image::MAX_PIXELS as u64
    {
        return Err(Error::limit("预览图片最多 1600 万像素"));
    }
    Ok(())
}

fn raster(bytes: &[u8]) -> Result<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| Error::invalid(format!("无法识别图片格式：{error}")))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some((crate::clipboard_image::MAX_PIXELS * 4) as u64);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|error| Error::invalid(format!("无法解码图片：{error}")))?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    DynamicImage::from_decoder(decoder)
        .map(DynamicImage::into_rgba8)
        .map_err(|error| Error::invalid(format!("无法解码图片：{error}")))
}

fn svg(bytes: &[u8]) -> Result<RgbaImage> {
    if bytes.len() > MAX_SVG_BYTES {
        return Err(Error::limit("SVG 图片文件不能超过 8 MiB"));
    }
    let source = std::str::from_utf8(bytes)
        .map_err(|error| Error::invalid(format!("SVG 编码无效：{error}")))?;
    let options = usvg::Options {
        fontdb: FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                fonts.load_system_fonts();
                Arc::new(fonts)
            })
            .clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, bytes, options| {
                raster(&bytes).ok()?;
                usvg::ImageHrefResolver::default_data_resolver()(mime, bytes, options)
            }),
            // Preview only the supplied document; never load unrelated files or URLs.
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(source, &options)
        .map_err(|error| Error::invalid(format!("无法解析 SVG 图片：{error}")))?;
    let size = tree.size().to_int_size();
    check_size(size.width(), size.height())?;
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or_else(|| Error::limit("无法分配图片预览内存"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    // PNG and image::RgbaImage store straight alpha, while tiny-skia renders premultiplied alpha.
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    Ok(RgbaImage::from_raw(size.width(), size.height(), rgba).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn svg_preserves_viewbox_dimensions_and_transparency() {
        let image = svg(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16"><rect width="16" height="16" fill="red" opacity="0.5"/></svg>"#).unwrap();
        assert_eq!(image.dimensions(), (32, 16));
        assert_eq!(image.get_pixel(4, 4).0, [255, 0, 0, 128]);
        assert_eq!(image.get_pixel(24, 4).0, [0, 0, 0, 0]);
    }

    #[test]
    fn svg_rejects_invalid_and_excessive_documents_before_rendering() {
        assert!(svg(b"not svg").is_err());
        assert!(
            svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="16"/>"#).is_err()
        );
        assert_eq!(
            svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="10000"/>"#)
                .unwrap_err()
                .code,
            "LIMIT_EXCEEDED"
        );
        assert_eq!(
            svg(&vec![b' '; MAX_SVG_BYTES + 1]).unwrap_err().code,
            "LIMIT_EXCEEDED"
        );
    }

    #[test]
    fn svg_cannot_load_external_images() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private.png");
        RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255]))
            .save(&path)
            .unwrap();
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="{}" width="16" height="16"/></svg>"#,
            path.to_string_lossy().replace('\\', "/")
        );
        let image = svg(source.as_bytes()).unwrap();
        assert!(image.pixels().all(|pixel| pixel.0[3] == 0));
    }

    #[test]
    fn svg_renders_embedded_bitmaps_and_ignores_invalid_data() {
        let original = RgbaImage::from_pixel(4, 4, image::Rgba([240, 60, 30, 128]));
        let mut bytes = Cursor::new(Vec::new());
        original
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(bytes.into_inner());
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/png;base64,{data}" width="4" height="4"/></svg>"#
        );
        let image = svg(source.as_bytes()).unwrap();
        for (actual, expected) in image.get_pixel(1, 1).0.iter().zip([240, 60, 30, 128]) {
            assert!(actual.abs_diff(expected) <= 1);
        }
        let invalid = source.replace(&data, "aW52YWxpZA==");
        assert!(
            svg(invalid.as_bytes())
                .unwrap()
                .pixels()
                .all(|pixel| pixel.0[3] == 0)
        );
    }

    #[cfg(windows)]
    #[test]
    fn svg_renders_chinese_text_with_system_fonts() {
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="80"><text x="4" y="64" font-family="Microsoft YaHei" font-size="60">中文</text></svg>"#;
        let image = svg(source.as_bytes()).unwrap();
        assert!(image.pixels().filter(|pixel| pixel.0[3] != 0).count() > 200);
    }

    #[test]
    fn raster_and_svg_decode_shared_png_gif_jpeg_and_webp_formats() {
        let original = image::RgbImage::from_pixel(8, 8, image::Rgb([240, 60, 30]));
        for (format, mime) in [
            (image::ImageFormat::Png, "image/png"),
            (image::ImageFormat::Gif, "image/gif"),
            (image::ImageFormat::Jpeg, "image/jpeg"),
            (image::ImageFormat::WebP, "image/webp"),
        ] {
            let mut bytes = Cursor::new(Vec::new());
            original.write_to(&mut bytes, format).unwrap();
            let standalone = decode(bytes.get_ref(), mime).unwrap();
            let data = base64::engine::general_purpose::STANDARD.encode(bytes.get_ref());
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="data:{mime};base64,{data}" width="8" height="8"/></svg>"#
            );
            let embedded = svg(source.as_bytes()).unwrap();
            for decoded in [standalone, embedded] {
                assert_eq!(decoded.dimensions(), (8, 8), "{mime}");
                for (actual, expected) in decoded.get_pixel(4, 4).0.iter().zip([240, 60, 30, 255]) {
                    assert!(
                        actual.abs_diff(expected) <= 3,
                        "{mime}: {:?}",
                        decoded.get_pixel(4, 4)
                    );
                }
            }
        }
    }
}
