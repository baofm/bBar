use crate::instructions::TriggerMatching;
use crate::{
    models::Feature,
    sdk::{Error, Result},
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub const MAX_FILES: usize = 64;
pub const CHUNK_BYTES: usize = 256 * 1024;
pub const SAVE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Serialize)]
pub struct PluginFile {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub size: u64,
    pub mime: String,
}
#[derive(Clone)]
enum Source {
    File(Arc<Mutex<File>>),
    Image(Arc<Vec<u8>>),
    Directory(PathBuf),
}
#[derive(Clone)]
pub struct GrantedFile {
    pub info: PluginFile,
    source: Source,
    pub(crate) path: Option<PathBuf>,
}

impl GrantedFile {
    fn open(path: PathBuf) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::invalid("请选择绝对路径文件"));
        }
        if path.is_dir() {
            return Ok(Self {
                info: PluginFile {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: path.file_name().map_or_else(
                        || path.to_string_lossy().into_owned(),
                        |name| name.to_string_lossy().into_owned(),
                    ),
                    size: 0,
                    mime: "inode/directory".into(),
                    kind: "directory".into(),
                },
                path: Some(path.canonicalize()?),
                source: Source::Directory(path.canonicalize()?),
            });
        }
        let file = File::open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(Error::invalid("仅支持普通文件，目录请另行选择"));
        }
        Ok(Self {
            info: PluginFile {
                kind: "file".into(),
                id: uuid::Uuid::new_v4().to_string(),
                name: path
                    .file_name()
                    .ok_or_else(|| Error::invalid("文件名无效"))?
                    .to_string_lossy()
                    .into_owned(),
                size: metadata.len(),
                mime: mime_guess::from_path(&path)
                    .first_or_octet_stream()
                    .to_string(),
            },
            source: Source::File(Arc::new(Mutex::new(file))),
            path: Some(path.canonicalize()?),
        })
    }
    fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>> {
        if length == 0 || length > CHUNK_BYTES {
            return Err(Error::limit("每次读取应为 1～262144 字节"));
        }
        if offset > self.info.size {
            return Err(Error::invalid("offset 超过文件长度"));
        }
        let length = length.min((self.info.size - offset).min(CHUNK_BYTES as u64) as usize);
        let mut bytes = vec![0; length];
        match &self.source {
            Source::Directory(_) => return Err(Error::invalid("目录不能作为文件读取")),
            Source::Image(image) => {
                bytes.copy_from_slice(&image[offset as usize..offset as usize + length])
            }
            Source::File(file) => {
                let mut file = file.lock().unwrap();
                file.seek(SeekFrom::Start(offset))?;
                let mut read = 0;
                while read < length {
                    let n = file.read(&mut bytes[read..])?;
                    if n == 0 {
                        break;
                    }
                    read += n;
                }
                bytes.truncate(read);
            }
        }
        Ok(bytes)
    }
}

#[derive(Clone)]
pub struct Selection {
    pub id: String,
    pub kind: String,
    pub files: Vec<GrantedFile>,
    pub image: Option<Arc<CapturedImage>>,
}
#[derive(Clone, Serialize)]
pub struct ImageSummary {
    pub width: u32,
    pub height: u32,
    pub thumbnail: String,
}
pub struct CapturedImage {
    pub png: Arc<Vec<u8>>,
    pub summary: ImageSummary,
}

impl CapturedImage {
    pub fn from_rgba(image: image::RgbaImage) -> Result<Self> {
        let width = image.width();
        let height = image.height();
        if width == 0
            || height == 0
            || u64::from(width) * u64::from(height) > crate::clipboard_image::MAX_PIXELS as u64
        {
            return Err(Error::limit("剪贴板图片最多 1600 万像素"));
        }
        let png = encode_png(&image)?;
        if png.len() > 32 * 1024 * 1024 {
            return Err(Error::limit("剪贴板 PNG 图片超过 32 MiB"));
        }
        let thumbnail = image::DynamicImage::ImageRgba8(image)
            .thumbnail(128, 128)
            .into_rgba8();
        let thumbnail = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(encode_png(&thumbnail)?)
        );
        Ok(Self {
            png: Arc::new(png),
            summary: ImageSummary {
                width,
                height,
                thumbnail,
            },
        })
    }

    pub fn rgba(&self) -> Result<image::RgbaImage> {
        image::load_from_memory_with_format(&self.png, image::ImageFormat::Png)
            .map(image::DynamicImage::into_rgba8)
            .map_err(|error| Error::new("IO_ERROR", error.to_string()))
    }
}

fn encode_png(image: &image::RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, image.width(), image.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| Error::new("IO_ERROR", error.to_string()))?;
        writer
            .write_image_data(image.as_raw())
            .map_err(|error| Error::new("IO_ERROR", error.to_string()))?;
    }
    Ok(bytes)
}

#[derive(Clone, Serialize)]
pub struct InputSelection {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub files: Vec<PluginFile>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageSummary>,
}
impl Selection {
    pub fn from_paths(paths: Vec<PathBuf>) -> Result<Self> {
        if paths.is_empty() || paths.len() > MAX_FILES {
            return Err(Error::limit("请选择 1～64 个文件"));
        }
        let files = paths
            .into_iter()
            .map(GrantedFile::open)
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "files".into(),
            files,
            image: None,
        })
    }
    pub fn clipboard() -> Result<Option<Self>> {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        if let Ok(paths) = clipboard.get().file_list()
            && !paths.is_empty()
        {
            return Self::from_paths(paths).map(Some);
        }
        crate::clipboard_image::read()?
            .map(Self::from_image)
            .transpose()
    }

    pub fn from_image(image: image::RgbaImage) -> Result<Self> {
        let image = Arc::new(CapturedImage::from_rgba(image)?);
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "image".into(),
            files: vec![GrantedFile {
                info: PluginFile {
                    kind: "file".into(),
                    id: uuid::Uuid::new_v4().to_string(),
                    name: "clipboard.png".into(),
                    size: image.png.len() as u64,
                    mime: "image/png".into(),
                },
                source: Source::Image(image.png.clone()),
                path: None,
            }],
            image: Some(image),
        })
    }
    pub fn can_preview_image(&self) -> bool {
        self.image.is_some()
            || matches!(self.files.as_slice(), [file] if file.info.kind == "file" && crate::image_file::supported(&file.info.mime))
    }
    pub fn preview_image(&self) -> Result<Arc<CapturedImage>> {
        if let Some(image) = &self.image {
            return Ok(image.clone());
        }
        let [file] = self.files.as_slice() else {
            return Err(Error::invalid("请选择一个图片文件进行预览"));
        };
        if !crate::image_file::supported(&file.info.mime) {
            return Err(Error::invalid("此文件格式不支持图片预览"));
        }
        let Source::File(source) = &file.source else {
            return Err(Error::invalid("此输入不是图片文件"));
        };
        let mut bytes = Vec::new();
        {
            let mut source = source.lock().unwrap();
            source.seek(SeekFrom::Start(0))?;
            source
                .by_ref()
                .take(crate::image_file::MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
        }
        CapturedImage::from_rgba(crate::image_file::decode(&bytes, &file.info.mime)?).map(Arc::new)
    }
    pub fn summary(&self) -> InputSelection {
        InputSelection {
            id: self.id.clone(),
            kind: self.kind.clone(),
            files: self.files.iter().map(|f| f.info.clone()).collect(),
            label: if self.kind == "image" {
                "剪贴板图片".into()
            } else if self.files.len() == 1 {
                self.files[0].info.name.clone()
            } else {
                format!("{} 个文件", self.files.len())
            },
            image: self.image.as_ref().map(|image| image.summary.clone()),
        }
    }
    pub fn matches(&self, feature: &Feature) -> bool {
        let files = self
            .files
            .iter()
            .map(|file| file.info.clone())
            .collect::<Vec<_>>();
        crate::instructions::declarations(feature)
            .iter()
            .any(|item| item.trigger.matches_files(&files, self.image.is_some()))
    }
}

#[derive(Default)]
pub struct Grants {
    files: Mutex<HashMap<String, GrantedFile>>,
}
impl Grants {
    pub fn path(&self, id: &str) -> Result<PathBuf> {
        self.files
            .lock()
            .unwrap()
            .get(id)
            .and_then(|file| file.path.clone())
            .ok_or_else(|| Error::new("PERMISSION_DENIED", "文件句柄不存在或不指向磁盘文件"))
    }
    pub fn select(&self, id: &str) -> Result<GrantedFile> {
        self.files
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| Error::new("PERMISSION_DENIED", "文件句柄未授权或已失效"))
    }
    pub fn directory(&self, id: &str, relative: &str, existing: bool) -> Result<PathBuf> {
        let file = self.select(id)?;
        let Source::Directory(root) = file.source else {
            return Err(Error::invalid("需要目录句柄"));
        };
        let path = if relative.is_empty() {
            root.clone()
        } else {
            root.join(crate::plugins::relative_path(relative).map_err(Error::invalid)?)
        };
        let resolved = if existing {
            path.canonicalize()?
        } else {
            let parent = path
                .parent()
                .ok_or_else(|| Error::invalid("目标缺少父目录"))?
                .canonicalize()?;
            let target = parent.join(
                path.file_name()
                    .ok_or_else(|| Error::invalid("目标文件名无效"))?,
            );
            if target.exists() {
                target.canonicalize()?
            } else {
                target
            }
        };
        if !resolved.starts_with(root) {
            return Err(Error::denied());
        }
        Ok(resolved)
    }
    pub fn open_path(&self, path: PathBuf) -> Result<PluginFile> {
        Ok(self.grant(&[GrantedFile::open(path)?])?.remove(0))
    }
    pub fn count(&self) -> usize {
        self.files.lock().unwrap().len()
    }
    pub fn grant(&self, files: &[GrantedFile]) -> Result<Vec<PluginFile>> {
        let mut granted = self.files.lock().unwrap();
        if granted.len() + files.len() > MAX_FILES {
            return Err(Error::limit("当前会话最多授权 64 个文件，请释放后再选择"));
        }
        Ok(files
            .iter()
            .map(|file| {
                let mut copy = file.clone();
                copy.info.id = uuid::Uuid::new_v4().to_string();
                let info = copy.info.clone();
                granted.insert(info.id.clone(), copy);
                info
            })
            .collect())
    }
    pub fn read(&self, id: &str, offset: u64, length: usize) -> Result<Vec<u8>> {
        let file = self
            .files
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| Error::new("PERMISSION_DENIED", "文件句柄未授权或已失效"))?;
        file.read(offset, length)
    }
    pub fn release(&self, id: &str) {
        self.files.lock().unwrap().remove(id);
    }
    pub fn clear(&self) {
        self.files.lock().unwrap().clear();
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickOptions {
    #[serde(default)]
    pub filters: Vec<crate::plugin_io::FileFilter>,
    #[serde(default)]
    pub multiple: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadOptions {
    #[serde(default)]
    pub offset: u64,
    #[serde(default = "default_length")]
    pub length: usize,
}
fn default_length() -> usize {
    CHUNK_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MatchRule;
    #[test]
    fn image_thumbnail_keeps_aspect_ratio_and_full_resolution_pixels() {
        let pixels =
            image::RgbaImage::from_fn(598, 107, |x, y| image::Rgba([x as u8, y as u8, 42, 128]));
        let captured = CapturedImage::from_rgba(pixels.clone()).unwrap();
        let data = captured
            .summary
            .thumbnail
            .strip_prefix("data:image/png;base64,")
            .unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        let thumbnail = image::load_from_memory(&bytes).unwrap();
        assert_eq!((thumbnail.width(), thumbnail.height()), (128, 23));
        assert_eq!(captured.rgba().unwrap(), pixels);
    }

    #[test]
    fn svg_file_preview_keeps_original_file_input_and_grants() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sample.SVG");
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><rect width="32" height="16" fill="red" opacity="0.5"/></svg>"#;
        std::fs::write(&path, bytes).unwrap();
        let input = Selection::from_paths(vec![path.clone()]).unwrap();
        assert!(input.can_preview_image());
        assert_eq!(input.kind, "files");
        assert!(input.image.is_none());
        assert_eq!(input.files[0].info.mime, "image/svg+xml");
        assert_eq!(input.files[0].path, Some(path.canonicalize().unwrap()));
        let preview = input.preview_image().unwrap();
        assert_eq!(preview.rgba().unwrap().get_pixel(4, 4).0, [255, 0, 0, 128]);
        assert_eq!((preview.summary.width, preview.summary.height), (32, 16));
        let grants = Grants::default();
        let file = grants.grant(&input.files).unwrap().remove(0);
        assert_eq!(grants.read(&file.id, 0, bytes.len()).unwrap(), bytes);
    }

    #[test]
    fn file_preview_requires_one_supported_image_and_does_not_decode_on_capture() {
        let directory = tempfile::tempdir().unwrap();
        let svg = directory.path().join("invalid.svg");
        let text = directory.path().join("notes.txt");
        std::fs::write(&svg, b"invalid svg").unwrap();
        std::fs::write(&text, b"text").unwrap();
        let invalid = Selection::from_paths(vec![svg.clone()]).unwrap();
        assert!(invalid.can_preview_image());
        assert!(invalid.preview_image().is_err());
        for paths in [
            vec![svg.clone(), svg],
            vec![text],
            vec![directory.path().to_path_buf()],
        ] {
            let input = Selection::from_paths(paths).unwrap();
            assert!(!input.can_preview_image());
            assert!(input.preview_image().is_err());
        }
        let png = directory.path().join("sample.png");
        let pixels = image::RgbaImage::from_pixel(2, 3, image::Rgba([255, 20, 10, 128]));
        pixels.save(&png).unwrap();
        let input = Selection::from_paths(vec![png]).unwrap();
        assert!(input.can_preview_image());
        assert_eq!(input.preview_image().unwrap().rgba().unwrap(), pixels);
    }

    #[test]
    fn grants_are_session_scoped_chunked_and_revocable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        std::fs::write(&path, [0, 255, 1, 2]).unwrap();
        let selection = Selection::from_paths(vec![path]).unwrap();
        let a = Grants::default();
        let b = Grants::default();
        let file = a.grant(&selection.files).unwrap().remove(0);
        assert_eq!(a.read(&file.id, 1, 2).unwrap(), [255, 1]);
        assert_eq!(
            b.read(&file.id, 0, 4).unwrap_err().code,
            "PERMISSION_DENIED"
        );
        assert!(a.read(&file.id, 5, 1).is_err());
        assert!(a.read(&file.id, 0, CHUNK_BYTES + 1).is_err());
        a.release(&file.id);
        assert!(a.read(&file.id, 0, 1).is_err());
    }
    #[test]
    fn input_rules_require_all_files_to_match_and_reject_directories() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.PNG");
        let b = dir.path().join("b.txt");
        std::fs::write(&a, [1]).unwrap();
        std::fs::write(&b, [2]).unwrap();
        let feature = Feature {
            instructions: vec![],
            search: false,
            background: false,
            code: "files".into(),
            title: "files".into(),
            commands: vec!["files".into()],
            matches: vec![MatchRule::Files {
                extensions: vec!["png".into()],
            }],
        };
        assert!(
            Selection::from_paths(vec![a.clone()])
                .unwrap()
                .matches(&feature)
        );
        assert!(!Selection::from_paths(vec![a, b]).unwrap().matches(&feature));
        let directory = Selection::from_paths(vec![dir.path().to_path_buf()]).unwrap();
        assert_eq!(directory.files[0].info.kind, "directory");
        assert!(!directory.matches(&feature));
    }
}
