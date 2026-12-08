use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
    storage,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager, State, Webview};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub plugin_id: String,
    pub token: String,
    pub state: String,
    pub progress: f64,
    pub message: String,
    pub output: String,
}
#[derive(Default)]
pub struct Media {
    jobs: Mutex<HashMap<String, (Job, CancellationToken)>>,
}
impl Media {
    fn insert(&self, job: Job, cancel: CancellationToken) -> Result<()> {
        let mut jobs = self.jobs.lock().unwrap();
        if jobs
            .values()
            .filter(|(running, _)| running.state == "running" && running.plugin_id == job.plugin_id)
            .count()
            >= 2
        {
            return Err(Error::limit("每插件最多2个媒体/录制任务"));
        }
        if jobs.len() >= 100 {
            jobs.retain(|_, (job, _)| job.state == "running");
        }
        jobs.insert(job.id.clone(), (job, cancel));
        Ok(())
    }
    pub fn close_session(&self, token: &str) {
        for (job, cancel) in self
            .jobs
            .lock()
            .unwrap()
            .values()
            .filter(|(job, _)| job.token == token)
        {
            let _ = job;
            cancel.cancel();
        }
    }
}
fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("缺少 {name}")))
}
fn permit(active: &ActivePlugin, p: &str) -> Result<()> {
    if active.permissions.iter().any(|v| v == p) {
        Ok(())
    } else {
        Err(Error::denied())
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum ImageOp {
    Resize {
        width: u32,
        height: u32,
    },
    Crop {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    Rotate {
        degrees: u16,
    },
    Flip {
        horizontal: bool,
    },
    Grayscale,
    Overlay {
        id: String,
        x: i64,
        y: i64,
    },
}
fn decode(path: &std::path::Path) -> Result<image::DynamicImage> {
    let reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| Error::invalid(e.to_string()))?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 16 * 1024 * 1024 {
        return Err(Error::limit("图像最多1600万像素"));
    }
    image::open(path).map_err(|e| Error::invalid(e.to_string()))
}
pub async fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if method == "media.image" || method == "media.metadata" {
        permit(active, "media:image")?;
        let path = active.files.path(field(&payload, "id")?)?;
        let active = active.clone();
        let metadata = method == "media.metadata";
        return tauri::async_runtime::spawn_blocking(move||{
            let mut image=decode(&path)?;
            if metadata{return Ok(json!({"width":image.width(),"height":image.height(),"color":format!("{:?}",image.color())}));}
            let operations:Vec<ImageOp>=serde_json::from_value(payload.get("operations").cloned().unwrap_or(json!([]))).map_err(|e|Error::invalid(e.to_string()))?;
            if operations.len()>50{return Err(Error::limit("最多50个图像步骤"));}
            for operation in operations{
                if active.cancellation.is_cancelled(){return Err(Error::closed());}
                image=match operation{
                    ImageOp::Resize{width,height}=>{if width==0||height==0||u64::from(width)*u64::from(height)>16*1024*1024{return Err(Error::invalid("尺寸无效"));}image.resize_exact(width,height,image::imageops::FilterType::Lanczos3)},
                    ImageOp::Crop{x,y,width,height}=>{if width==0||height==0||x.checked_add(width).is_none_or(|v|v>image.width())||y.checked_add(height).is_none_or(|v|v>image.height()){return Err(Error::invalid("裁剪区域超出图像"));}image.crop_imm(x,y,width,height)},
                    ImageOp::Rotate{degrees}=>match degrees{90=>image.rotate90(),180=>image.rotate180(),270=>image.rotate270(),_=>return Err(Error::invalid("旋转角度应为90/180/270"))},
                    ImageOp::Flip{horizontal}=>if horizontal{image.fliph()}else{image.flipv()},
                    ImageOp::Grayscale=>image.grayscale(),
                    ImageOp::Overlay{id,x,y}=>{let overlay=decode(&active.files.path(&id)?)?;image::imageops::overlay(&mut image,&overlay,x,y);image},
                };
            }
            let format=payload.get("format").and_then(Value::as_str).unwrap_or("png");
            let format=match format{"png"=>image::ImageFormat::Png,"jpeg"=>{image=image::DynamicImage::ImageRgb8(image.into_rgb8());image::ImageFormat::Jpeg},"webp"=>image::ImageFormat::WebP,"bmp"=>image::ImageFormat::Bmp,_=>return Err(Error::invalid("支持 png/jpeg/webp/bmp"))};
            let mut data=std::io::Cursor::new(Vec::new());image.write_to(&mut data,format).map_err(|e|Error::new("IO_ERROR",e.to_string()))?;
            let data=data.into_inner();if data.len()>32*1024*1024{return Err(Error::limit("图像输出超过32MiB"));}
            Ok(json!({"data":STANDARD.encode(data),"width":image.width(),"height":image.height()}))
        }).await.map_err(|e|Error::new("INTERNAL_ERROR",e.to_string()))?;
    }
    permit(active, "media:process")?;
    let state = app.state::<AppState>();
    match method {
        "media.jobs" => Ok(json!(
            state
                .media
                .jobs
                .lock()
                .unwrap()
                .values()
                .filter(|(job, _)| job.plugin_id == active.plugin_id)
                .map(|(job, _)| job.clone())
                .collect::<Vec<_>>()
        )),
        "media.cancel" => {
            let id = field(&payload, "id")?;
            let jobs = state.media.jobs.lock().unwrap();
            let (_, cancel) = jobs
                .get(id)
                .filter(|(job, _)| job.plugin_id == active.plugin_id)
                .ok_or_else(|| Error::new("NOT_FOUND", "任务不存在"))?;
            cancel.cancel();
            Ok(Value::Null)
        }
        "media.start" => {
            permit(active, "files:write")?;
            permit(active, "files:directory")?;
            let source = active.files.path(field(&payload, "id")?)?;
            let directory = field(&payload, "directory")?.to_string();
            let path = field(&payload, "path")?.to_string();
            let target = active.files.directory(&directory, &path, false)?;
            if target.exists() {
                return Err(Error::new("STATE_CONFLICT", "输出已存在"));
            }
            let preset = field(&payload, "preset")?;
            let args = match preset {
                "mp4" => vec!["-c:v", "libx264", "-preset", "fast", "-c:a", "aac"],
                "mp3" => vec!["-vn", "-c:a", "libmp3lame"],
                "wav" => vec!["-vn", "-c:a", "pcm_s16le"],
                "gif" => vec!["-vf", "fps=10,scale=480:-1"],
                _ => return Err(Error::invalid("预设支持mp4/mp3/wav/gif")),
            };
            if target.extension().and_then(|ext| ext.to_str()) != Some(preset) {
                return Err(Error::invalid("输出扩展名必须与转换预设一致"));
            }
            let executable = dependency(&state)?;
            let id = uuid::Uuid::new_v4().to_string();
            let cancel = active.cancellation.child_token();
            let job = Job {
                id: id.clone(),
                plugin_id: active.plugin_id.clone(),
                token: token.into(),
                state: "running".into(),
                progress: 0.0,
                message: String::new(),
                output: target.to_string_lossy().into_owned(),
            };
            state.media.insert(job.clone(), cancel.clone())?;
            let app = app.clone();
            let active = active.clone();
            tauri::async_runtime::spawn(async move {
                let _work = crate::runtime::WorkGuard::new(&active);
                let temporary = target.with_file_name(format!(
                    ".bbar-{}.{}",
                    id,
                    target
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or("tmp")
                ));
                let result =
                    convert(&app, &id, executable, source, &temporary, args, &cancel).await;
                let result = result.and_then(|()| {
                    if cancel.is_cancelled() {
                        return Err(Error::cancelled());
                    }
                    if active.files.directory(&directory, &path, false)? != target {
                        return Err(Error::new("STATE_CONFLICT", "输出目录已变化"));
                    }
                    std::fs::rename(&temporary, &target).map_err(Error::from)
                });
                if result.is_err() {
                    let _ = std::fs::remove_file(&temporary);
                }
                let state = app.state::<AppState>();
                let mut jobs = state.media.jobs.lock().unwrap();
                if let Some((job, _)) = jobs.get_mut(&id) {
                    match result {
                        Ok(()) => {
                            job.state = "completed".into();
                            job.progress = 1.0;
                        }
                        Err(error) => {
                            job.state = if error.code == "CANCELLED" {
                                "cancelled"
                            } else {
                                "failed"
                            }
                            .into();
                            job.message = error.to_string();
                        }
                    }
                }
            });
            Ok(json!(job))
        }
        _ => Err(Error::new("UNSUPPORTED", "未知媒体操作")),
    }
}
fn dependency(state: &AppState) -> Result<PathBuf> {
    use rusqlite::OptionalExtension;
    let path: Option<String> = state
        .store
        .lock()
        .unwrap()
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key='dependency.ffmpeg'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    let path = PathBuf::from(
        path.ok_or_else(|| Error::new("NOT_FOUND", "请在扩展服务中配置 FFmpeg 程序"))?,
    );
    if !path.is_file() {
        return Err(Error::new("NOT_FOUND", "FFmpeg程序不存在"));
    }
    Ok(path)
}
fn seconds(time: &str) -> Option<f64> {
    let mut parts = time.split(':');
    let hours = parts.next()?.parse::<f64>().ok()?;
    let minutes = parts.next()?.parse::<f64>().ok()?;
    let seconds = parts.next()?.parse::<f64>().ok()?;
    let result = hours * 3600.0 + minutes * 60.0 + seconds;
    (parts.next().is_none() && result.is_finite() && result >= 0.0).then_some(result)
}
async fn convert(
    app: &AppHandle,
    id: &str,
    exe: PathBuf,
    source: PathBuf,
    target: &std::path::Path,
    args: Vec<&str>,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut command = tokio::process::Command::new(exe);
    command
        .arg("-nostdin")
        .arg("-n")
        .arg("-i")
        .arg(source)
        .args(args)
        .args(["-progress", "pipe:1", "-nostats"])
        .arg(target)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::new("IO_ERROR", "无法读取转换进度"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| Error::new("IO_ERROR", "无法读取转换日志"))?;
    let duration = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let duration_log = duration.clone();
    let diagnostics = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut tail = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(time) = line
                .trim()
                .strip_prefix("Duration: ")
                .and_then(|value| value.split(',').next())
                .and_then(seconds)
            {
                duration_log.store(
                    (time * 1_000_000.0) as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            tail.push_str(&line);
            tail.push('\n');
            if tail.len() > 16000 {
                tail = tail
                    .chars()
                    .rev()
                    .take(8000)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
            }
        }
        tail
    });
    let mut lines = BufReader::new(stdout).lines();
    let result = loop {
        tokio::select! {
            _=cancel.cancelled()=>{let _=child.kill().await;break Err(Error::cancelled());},
            line=lines.next_line()=>match line?{Some(line)=>{if let Some(time)=line.strip_prefix("out_time=").and_then(seconds)&& let Some((job,_))=app.state::<AppState>().media.jobs.lock().unwrap().get_mut(id){job.message=format!("已处理 {time:.1} 秒");let total=duration.load(std::sync::atomic::Ordering::Relaxed);if total>0{job.progress=(time*1_000_000.0/total as f64).clamp(0.0,0.99);}}},None=>{let status=child.wait().await?;break if status.success(){Ok(())}else{Err(Error::new("IO_ERROR",format!("FFmpeg退出 {status}")))};}},
        }
    };
    let tail = tokio::time::timeout(Duration::from_secs(2), diagnostics)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or_default();
    result.map_err(|error| Error::new(error.code, format!("{}\n{tail}", error.message)))
}

#[tauri::command]
pub async fn configure_media(
    app: AppHandle,
    webview: Webview,
    path: String,
) -> storage::Result<Value> {
    crate::commands::host(&webview)?;
    let path = PathBuf::from(path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !path.is_file()
        || (cfg!(windows) && path.extension().and_then(|s| s.to_str()) != Some("exe"))
    {
        return Err("请选择 FFmpeg 可执行程序".into());
    }
    let mut command = tokio::process::Command::new(&path);
    command.arg("-version").kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output())
        .await
        .map_err(|_| "FFmpeg版本查询超时")?
        .map_err(|e| e.to_string())?;
    let version = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    if !output.status.success() || !version.starts_with("ffmpeg version ") {
        return Err("此程序不是可用的 FFmpeg".into());
    }
    app.state::<AppState>().store.lock().unwrap().db.execute("INSERT INTO metadata(key,value) VALUES('dependency.ffmpeg',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[path.to_string_lossy().as_ref()]).map_err(|e|e.to_string())?;
    app.state::<AppState>().store.lock().unwrap().db.execute("INSERT INTO metadata(key,value) VALUES('dependency.ffmpeg.version',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[&version]).map_err(|e|e.to_string())?;
    Ok(json!({"path":path.to_string_lossy(),"version":version}))
}

#[tauri::command]
pub fn get_media_jobs(webview: Webview, state: State<'_, AppState>) -> storage::Result<Vec<Job>> {
    crate::commands::host(&webview)?;
    Ok(state
        .media
        .jobs
        .lock()
        .unwrap()
        .values()
        .map(|(job, _)| job.clone())
        .collect())
}
#[tauri::command]
pub fn stop_media_job(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let jobs = state.media.jobs.lock().unwrap();
    let (_, cancel) = jobs.get(&id).ok_or("媒体任务不存在")?;
    cancel.cancel();
    Ok(())
}

pub async fn record(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    permit(active, "screen:capture")?;
    let state = app.state::<AppState>();
    if method == "desktop.recordStop" {
        let id = field(&payload, "id")?;
        let jobs = state.media.jobs.lock().unwrap();
        let (_, cancel) = jobs
            .get(id)
            .filter(|(job, _)| job.token == token)
            .ok_or_else(|| Error::new("NOT_FOUND", "此实例的录制任务不存在"))?;
        cancel.cancel();
        return Ok(Value::Null);
    }
    permit(active, "files:write")?;
    permit(active, "files:directory")?;
    if !cfg!(windows) {
        return Err(Error::new("UNSUPPORTED", "当前平台尚未提供屏幕录制后端"));
    }
    let rectangle = payload
        .get("rectangle")
        .ok_or_else(|| Error::invalid("缺少录制区域"))?;
    let integer = |key| {
        rectangle
            .get(key)
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| Error::invalid(format!("缺少整数 {key}")))
    };
    let x = integer("x")?;
    let y = integer("y")?;
    let width = integer("width")?;
    let height = integer("height")?;
    if width < 2
        || height < 2
        || width % 2 != 0
        || height % 2 != 0
        || i64::from(width) * i64::from(height) > 16 * 1024 * 1024
    {
        return Err(Error::invalid("录制区域宽高需为偶数，最多1600万像素"));
    }
    let monitors = crate::windows::sessions::window_for(app, token)?
        .available_monitors()
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    if !monitors.iter().any(|m| {
        let p = m.position();
        let s = m.size();
        x >= p.x
            && y >= p.y
            && i64::from(x) + i64::from(width) <= i64::from(p.x) + i64::from(s.width)
            && i64::from(y) + i64::from(height) <= i64::from(p.y) + i64::from(s.height)
    }) {
        return Err(Error::invalid("录制区域必须在一个显示器内"));
    }
    let fps = payload.get("fps").and_then(Value::as_u64).unwrap_or(15);
    let seconds = payload.get("seconds").and_then(Value::as_u64).unwrap_or(60);
    if !(1..=30).contains(&fps) || !(1..=600).contains(&seconds) {
        return Err(Error::invalid("fps 应为1～30，seconds 应为1～600"));
    }
    let directory = field(&payload, "directory")?.to_string();
    let path = field(&payload, "path")?.to_string();
    let target = active.files.directory(&directory, &path, false)?;
    if target.exists() || target.extension().and_then(|s| s.to_str()) != Some("mp4") {
        return Err(Error::invalid("请使用不存在的 .mp4 输出路径"));
    }
    let executable = dependency(&state)?;
    let id = uuid::Uuid::new_v4().to_string();
    let cancel = CancellationToken::new();
    let job = Job {
        id: id.clone(),
        plugin_id: active.plugin_id.clone(),
        token: token.into(),
        state: "running".into(),
        progress: 0.0,
        message: "屏幕录制中".into(),
        output: target.to_string_lossy().into_owned(),
    };
    state.media.insert(job.clone(), cancel.clone())?;
    let app = app.clone();
    let active = active.clone();
    tauri::async_runtime::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let _work = crate::runtime::WorkGuard::new(&active);
        let temporary = target.with_file_name(format!(".bbar-record-{id}.mp4"));
        let result=async {
            let mut command=tokio::process::Command::new(executable);
            command.args(["-n","-f","gdigrab","-framerate",&fps.to_string(),"-offset_x",&x.to_string(),"-offset_y",&y.to_string(),"-video_size",&format!("{width}x{height}"),"-i","desktop","-t",&seconds.to_string(),"-c:v","libx264","-preset","ultrafast","-pix_fmt","yuv420p","-movflags","+faststart"]).arg(&temporary).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
            #[cfg(windows)]command.creation_flags(0x08000000);
            let mut child=command.spawn()?;
            let stderr=child.stderr.take().ok_or_else(||Error::new("IO_ERROR","无法读取录制日志"))?;
            let diagnostics=tokio::spawn(async move{let mut lines=BufReader::new(stderr).lines();let mut tail=String::new();while let Ok(Some(line))=lines.next_line().await{tail.push_str(&line);tail.push('\n');if tail.len()>16000{tail=tail.chars().rev().take(8000).collect::<String>().chars().rev().collect();}}tail});
            let began=std::time::Instant::now();let mut interval=tokio::time::interval(Duration::from_millis(500));
            let status=loop{tokio::select!{
                _=active.cancellation.cancelled()=>{let _=child.kill().await;return Err(Error::closed());},
                _=cancel.cancelled()=>{
                    if let Some(stdin)=child.stdin.as_mut(){let _=stdin.write_all(b"q\n").await;}
                    break match tokio::time::timeout(Duration::from_secs(5),child.wait()).await{Ok(status)=>status?,Err(_)=>{let _=child.kill().await;return Err(Error::new("TIMEOUT","录制无法正常停止，临时文件已删除"));}};
                },
                status=child.wait()=>break status?,
                _=interval.tick()=>{if let Some((job,_))=app.state::<AppState>().media.jobs.lock().unwrap().get_mut(&id){job.progress=(began.elapsed().as_secs_f64()/seconds as f64).min(0.99);job.message=format!("已录制 {:.1} 秒",began.elapsed().as_secs_f64());}}
            }};
            let tail=diagnostics.await.unwrap_or_default();
            if !status.success(){return Err(Error::new("IO_ERROR",format!("录屏失败 {status}\n{tail}")));}
            if active.files.directory(&directory,&path,false)?!=target{return Err(Error::new("STATE_CONFLICT","输出目录已变化"));}
            std::fs::rename(&temporary,&target)?;Ok::<_,Error>(())
        }.await;
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        let state = app.state::<AppState>();
        if let Some((job, _)) = state.media.jobs.lock().unwrap().get_mut(&id) {
            match result {
                Ok(()) => {
                    job.state = "completed".into();
                    job.progress = 1.0;
                    job.message = "录制已保存".into();
                }
                Err(error) => {
                    job.state = if error.code == "CANCELLED" || error.code == "SESSION_CLOSED" {
                        "cancelled"
                    } else {
                        "failed"
                    }
                    .into();
                    job.message = error.to_string();
                }
            }
        }
    });
    Ok(json!(job))
}

#[tauri::command]
pub fn get_media_configuration(
    webview: Webview,
    state: State<'_, AppState>,
) -> storage::Result<Value> {
    use rusqlite::OptionalExtension;
    crate::commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    let path: Option<String> = store
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key='dependency.ffmpeg'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let version: Option<String> = store
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key='dependency.ffmpeg.version'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(
        json!({"available":path.as_ref().is_some_and(|path|std::path::Path::new(path).is_file()),"path":path,"version":version}),
    )
}
