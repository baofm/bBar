use crate::sdk::{Error, Result};
use image::RgbaImage;
#[cfg(any(windows, test))]
use image::{DynamicImage, ImageDecoder};
#[cfg(any(windows, test))]
use std::io::Cursor;

pub const MAX_PIXELS: usize = 16 * 1024 * 1024;
#[cfg(windows)]
const MAX_CLIPBOARD_BYTES: usize = MAX_PIXELS * 4 + 1024 * 1024;

#[cfg(any(windows, test))]
fn decode(decoder: impl ImageDecoder) -> Result<RgbaImage> {
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS as u64 {
        return Err(Error::limit("剪贴板图片最多 1600 万像素"));
    }
    DynamicImage::from_decoder(decoder)
        .map(DynamicImage::into_rgba8)
        .map_err(|error| Error::new("IO_ERROR", format!("无法解码剪贴板图片：{error}")))
}

#[cfg(any(windows, test))]
fn decode_dib(mut dib: Vec<u8>) -> Result<RgbaImage> {
    if dib.len() < 40 {
        return Err(Error::invalid("剪贴板位图头不完整"));
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().unwrap()) as usize;
    if ![40, 52, 56, 108, 124].contains(&header_size) || dib.len() < header_size {
        return Err(Error::invalid("剪贴板位图头无效"));
    }
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().unwrap());
    let compression = u32::from_le_bytes(dib[16..20].try_into().unwrap());
    let colors_used = u32::from_le_bytes(dib[32..36].try_into().unwrap()) as usize;
    let palette = if colors_used == 0 && bit_count <= 8 {
        1usize << bit_count
    } else {
        colors_used
    };
    // INFOHEADER stores masks after its header; V2/V3/V4/V5 contain them in the header.
    let masks = if header_size == 40 && compression == 3 {
        12
    } else {
        0
    };
    let offset = header_size
        .checked_add(masks)
        .and_then(|offset| {
            palette
                .checked_mul(4)
                .and_then(|size| offset.checked_add(size))
        })
        .filter(|offset| *offset <= dib.len())
        .ok_or_else(|| Error::invalid("剪贴板位图数据不完整"))?;

    // Chromium and Windows also publish BI_RGB with an explicit alpha mask.
    if header_size >= 56
        && bit_count == 32
        && compression == 0
        && u32::from_le_bytes(dib[52..56].try_into().unwrap()) == 0xff000000
    {
        dib[16..20].copy_from_slice(&3u32.to_le_bytes());
        if dib[40..52].iter().all(|byte| *byte == 0) {
            for (position, mask) in [(40, 0x00ff0000u32), (44, 0x0000ff00), (48, 0x000000ff)] {
                dib[position..position + 4].copy_from_slice(&mask.to_le_bytes());
            }
        }
    }
    // An explicit BMP pixel offset avoids image 0.25.9's extra 12-byte seek for V4/V5 DIBs.
    let mut bmp = Vec::with_capacity(dib.len() + 14);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((dib.len() + 14) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&((offset + 14) as u32).to_le_bytes());
    bmp.extend_from_slice(&dib);
    let decoder = image::codecs::bmp::BmpDecoder::new(Cursor::new(bmp))
        .map_err(|error| Error::new("IO_ERROR", format!("无法解码剪贴板位图：{error}")))?;
    decode(decoder)
}

#[cfg(windows)]
pub fn read() -> Result<Option<RgbaImage>> {
    let _clipboard = clipboard_win::Clipboard::new_attempts(5)
        .map_err(|error| Error::new("IO_ERROR", format!("无法打开剪贴板：{error}")))?;
    let png = clipboard_win::register_format("PNG").map(|id| id.get());
    let mut failure = None;
    for format in png.into_iter().chain([17, 8]) {
        if !clipboard_win::is_format_avail(format) {
            continue;
        }
        let size = clipboard_win::raw::size(format)
            .ok_or_else(|| Error::invalid("剪贴板图片为空"))?
            .get();
        if size > MAX_CLIPBOARD_BYTES {
            return Err(Error::limit("剪贴板图片数据过大"));
        }
        let mut data = Vec::with_capacity(size);
        clipboard_win::raw::get_vec(format, &mut data)
            .map_err(|error| Error::new("IO_ERROR", format!("无法读取剪贴板图片：{error}")))?;
        let image = if Some(format) == png {
            image::codecs::png::PngDecoder::new(Cursor::new(data))
                .map_err(|error| Error::new("IO_ERROR", error.to_string()))
                .and_then(decode)
        } else {
            decode_dib(data)
        };
        match image {
            Ok(image) => return Ok(Some(image)),
            Err(error) => failure = Some(error),
        }
    }
    failure.map_or(Ok(None), Err)
}

#[cfg(not(windows))]
pub fn read() -> Result<Option<RgbaImage>> {
    let image = match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_image()) {
        Ok(image) => image,
        Err(arboard::Error::ContentNotAvailable) => return Ok(None),
        Err(error) => return Err(Error::new("IO_ERROR", error.to_string())),
    };
    if image.width == 0
        || image.height == 0
        || image
            .width
            .checked_mul(image.height)
            .is_none_or(|n| n > MAX_PIXELS)
    {
        return Err(Error::limit("剪贴板图片最多 1600 万像素"));
    }
    RgbaImage::from_raw(
        image.width as u32,
        image.height as u32,
        image.bytes.into_owned(),
    )
    .map(Some)
    .ok_or_else(|| Error::invalid("剪贴板图片数据不完整"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dib(header_size: usize, top_down: bool) -> Vec<u8> {
        let mut data = vec![0; header_size];
        data[0..4].copy_from_slice(&(header_size as u32).to_le_bytes());
        data[4..8].copy_from_slice(&2i32.to_le_bytes());
        data[8..12].copy_from_slice(&(if top_down { -2i32 } else { 2i32 }).to_le_bytes());
        data[12..14].copy_from_slice(&1u16.to_le_bytes());
        data[14..16].copy_from_slice(&32u16.to_le_bytes());
        data[52..56].copy_from_slice(&0xff000000u32.to_le_bytes());
        let top = [0, 0, 255, 255, 0, 255, 0, 128];
        let bottom = [255, 0, 0, 64, 255, 255, 255, 0];
        data.extend_from_slice(if top_down { &top } else { &bottom });
        data.extend_from_slice(if top_down { &bottom } else { &top });
        data
    }

    #[test]
    fn windows_dib_v4_v5_retains_all_pixels_orientation_and_alpha() {
        for size in [108, 124] {
            for top_down in [false, true] {
                let image = decode_dib(dib(size, top_down)).unwrap();
                assert_eq!(image.dimensions(), (2, 2));
                assert_eq!(
                    image.into_raw(),
                    [
                        255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 255, 255, 255, 0
                    ]
                );
            }
        }
    }

    #[test]
    fn truncated_and_oversized_bitmaps_are_rejected() {
        let mut data = dib(124, false);
        data.pop();
        assert!(decode_dib(data).is_err());
        let mut data = dib(124, false);
        data[4..8].copy_from_slice(&10000i32.to_le_bytes());
        data[8..12].copy_from_slice(&10000i32.to_le_bytes());
        assert_eq!(decode_dib(data).unwrap_err().code, "LIMIT_EXCEEDED");
    }
}
