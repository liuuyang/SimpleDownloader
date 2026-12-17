#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]


use std::path::PathBuf;
use std::sync::Arc;

use btcore::{Engine, EngineConfig};
use serde::{Deserialize, Serialize};
use tauri::State;

/// 用户可配置项，落在 exe 同目录的 settings.json
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Settings {
    /// 是否用 UPnP 让路由器开端口（改了需要重启程序生效）
    upnp: bool,
    /// 监听端口，0 = 随机
    listen_port: u16,
    /// 是否启用 DHT（磁力链接没它基本没戏）
    dht: bool,
    /// 下载目录
    out_dir: String,
    /// 全局下载限速，单位 KiB/s，0 = 不限
    limit_kib: u32,
    /// ffmpeg 路径，留空就自动找（D:\dev\ffmpeg → PATH）
    #[serde(default)]
    ffmpeg_path: String,
    /// B 站 SESSDATA，1080P 及以上需要登录态；留空只下 720P
    #[serde(default)]
    sessdata: String,
    /// 网页视频清晰度：64 = 720P（默认，不需要 ffmpeg），80 = 1080P
    #[serde(default = "default_video_qn")]
    video_qn: u32,
}

fn default_video_qn() -> u32 {
    64
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            upnp: true,
            listen_port: 0,
            dht: true,
            out_dir: String::new(),
            limit_kib: 0,
            ffmpeg_path: String::new(),
            sessdata: String::new(),
            video_qn: default_video_qn(),
        }
    }
}

fn settings_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("settings.json")))
        .unwrap_or_else(|| PathBuf::from("settings.json"))
}

fn load_settings() -> Settings {
    let mut s: Settings = std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();

    if s.out_dir.is_empty() {
        s.out_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("downloads").display().to_string()))
            .unwrap_or_else(|| "downloads".to_string());
    }
    s
}

fn save_settings(s: &Settings) {
    if let Ok(text) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(settings_path(), text);
    }
}

struct AppState {
    engine: Arc<Engine>,
    settings: std::sync::Mutex<Settings>,
    /// 网页视频（B 站）任务，和 BT 任务分开放，互不干扰
    dl: Arc<bilicore::DlStore>,
}

#[derive(Serialize)]
struct InfoDto {
    out_dir: String,
    listen: Option<String>,
    dht: bool,
    upnp: bool,
    port: u16,
    limit_kib: u32,
    /// 实际找到的 ffmpeg 路径，None = 没找到
    ffmpeg: Option<String>,
    has_sessdata: bool,
    ffmpeg_path: String,
    video_qn: u32,
}

#[derive(Serialize)]
struct TaskDto {
    id: usize,
    name: String,
    info_hash: String,
    source: String,
    total: u64,
    progress: u64,
    percent: f64,
    finished: bool,
    paused: bool,
    error: Option<String>,
    awaiting_metadata: bool,
}

#[tauri::command]
fn info(state: State<AppState>) -> InfoDto {
    let s = state.settings.lock().unwrap();
    let ffmpeg = bilicore::find_ffmpeg(&s.ffmpeg_path);
    InfoDto {
        out_dir: s.out_dir.clone(),
        listen: state.engine.listen_addr().map(|a| a.to_string()),
        dht: state.engine.dht_enabled(),
        upnp: s.upnp,
        port: s.listen_port,
        limit_kib: state.engine.download_limit().map(|b| b / 1024).unwrap_or(0),
        ffmpeg: ffmpeg.map(|p| p.display().to_string()),
        has_sessdata: !s.sessdata.trim().is_empty(),
        ffmpeg_path: s.ffmpeg_path.clone(),
        video_qn: s.video_qn,
    }
}

/* ---------------- 网页视频（B 站） ---------------- */

/// 只解析信息，给界面做预览，不算任务
#[tauri::command]
async fn bili_resolve(state: State<'_, AppState>, input: String) -> Result<serde_json::Value, String> {
    let cookie = state.settings.lock().unwrap().sessdata.clone();
    tauri::async_runtime::spawn_blocking(move || bilicore::resolve(&input, &cookie))
        .await
        .map_err(|e| e.to_string())?
}

/// 起一个下载任务。input 可以是 URL、BV 号或 b23.tv 短链；清晰度读设置里的
#[tauri::command]
fn bili_start(state: State<AppState>, input: String) -> Result<(), String> {
    let (out_dir, ffmpeg, cookie, qn) = {
        let s = state.settings.lock().unwrap();
        (
            PathBuf::from(&s.out_dir),
            bilicore::find_ffmpeg(&s.ffmpeg_path),
            s.sessdata.clone(),
            s.video_qn,
        )
    };
    bilicore::start(
        state.dl.clone(),
        bilicore::BiliCtx {
            out_dir,
            ffmpeg,
            cookie,
        },
        input,
        qn,
    );
    Ok(())
}

#[tauri::command]
fn dl_list(state: State<AppState>) -> Vec<bilicore::DlTaskDto> {
    state.dl.snapshot()
}

#[tauri::command]
fn dl_remove(state: State<AppState>, id: usize) {
    state.dl.remove(id);
}

/// 手动检测 ffmpeg，返回找到的路径
#[tauri::command]
fn ffmpeg_probe(preferred: Option<String>) -> Option<String> {
    let path = preferred.unwrap_or_default();
    bilicore::find_ffmpeg(&path).map(|p| p.display().to_string())
}

/// 自动查找 ffmpeg：先按已知位置找（设置里的路径 → D:\dev\ffmpeg → PATH），
/// 找不到就弹系统文件选择框让用户自己指，选中后记进配置。
#[tauri::command]
fn find_ffmpeg_auto(state: State<AppState>) -> Option<String> {
    let preferred = state.settings.lock().unwrap().ffmpeg_path.clone();
    if let Some(p) = bilicore::find_ffmpeg(&preferred) {
        return Some(p.display().to_string());
    }

    let picked = rfd::FileDialog::new()
        .set_title("找不到 ffmpeg，请手动选择 ffmpeg.exe")
        .add_filter("ffmpeg", &["exe"])
        .add_filter("所有文件", &["*"])
        .pick_file()?;

    let path = picked.display().to_string();
    {
        let mut s = state.settings.lock().unwrap();
        s.ffmpeg_path = path.clone();
        save_settings(&s);
    }
    Some(path)
}

#[tauri::command]
fn list_tasks(state: State<AppState>) -> Vec<TaskDto> {
    state
        .engine
        .snapshot()
        .into_iter()
        .map(|t| TaskDto {
            id: t.id,
            name: t.name.unwrap_or_else(|| "（等待元数据）".to_string()),
            info_hash: t.info_hash,
            source: t.source,
            total: t.total_bytes,
            progress: t.progress_bytes,
            percent: t.percent,
            finished: t.finished,
            paused: t.paused,
            error: t.error,
            awaiting_metadata: t.awaiting_metadata,
        })
        .collect()
}

#[tauri::command]
async fn add_task(state: State<'_, AppState>, source: String) -> Result<usize, String> {
    let source = source.trim().to_string();
    if source.is_empty() {
        return Err("请输入磁力链接或种子文件路径".into());
    }
    // 用设置里当前的目录，允许每个任务落在不同位置而不必重建会话
    let out_dir = {
        let s = state.settings.lock().unwrap();
        PathBuf::from(&s.out_dir)
    };
    state
        .engine
        .add_to(&source, Some(out_dir))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pause_task(state: State<'_, AppState>, id: usize) -> Result<(), String> {
    state.engine.pause(id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn resume_task(state: State<'_, AppState>, id: usize) -> Result<(), String> {
    state.engine.resume(id).await.map_err(|e| e.to_string())
}

/// 移除任务。`delete_files` 为真时连带删除已下载的文件。
#[tauri::command]
async fn remove_task(
    state: State<'_, AppState>,
    id: usize,
    delete_files: Option<bool>,
) -> Result<(), String> {
    state
        .engine
        .remove(id, delete_files.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_dir(state: State<AppState>, path: Option<String>) -> Result<(), String> {
    let target = path.unwrap_or_else(|| {
        let s = state.settings.lock().unwrap();
        s.out_dir.clone()
    });
    std::fs::create_dir_all(&target).ok();
    std::process::Command::new("explorer")
        .arg(&target)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 写配置。
/// - `limit_kib` 立即生效（session 级 limiter，可热改）
/// - `out_dir` 对之后新加的任务生效（per-task output_folder）
/// - `upnp` / `port` / `dht` 重启后生效（会话创建时就定型）
#[tauri::command]
fn set_settings(
    state: State<AppState>,
    upnp: bool,
    port: u16,
    dht: bool,
    out_dir: String,
    limit_kib: u32,
    ffmpeg_path: Option<String>,
    sessdata: Option<String>,
    video_qn: Option<u32>,
) -> Result<Settings, String> {
    let out_dir = out_dir.trim().to_string();
    if out_dir.is_empty() {
        return Err("下载目录不能为空".into());
    }
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        return Err(format!("无法创建目录 {out_dir}：{e}"));
    }

    state
        .engine
        .set_download_limit(if limit_kib == 0 {
            None
        } else {
            Some(limit_kib.saturating_mul(1024))
        });

    let mut s = state.settings.lock().unwrap();
    s.upnp = upnp;
    s.listen_port = port;
    s.dht = dht;
    s.out_dir = out_dir;
    s.limit_kib = limit_kib;
    if let Some(p) = ffmpeg_path {
        s.ffmpeg_path = p.trim().to_string();
    }
    if let Some(c) = sessdata {
        s.sessdata = c.trim().to_string();
    }
    if let Some(q) = video_qn {
        // 只接受两档，别让脏数据进来
        s.video_qn = if q > 64 { 80 } else { 64 };
    }
    save_settings(&s);
    Ok(s.clone())
}

/* ---------------- 系统对话框 ---------------- */

/// 选一个 .torrent 文件，取消返回 None
#[tauri::command]
async fn pick_torrent() -> Option<String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("选择 .torrent 种子文件")
            .add_filter("BitTorrent 种子", &["torrent"])
            .add_filter("所有文件", &["*"])
            .pick_file()
            .map(|p| p.display().to_string())
    })
    .await
    .ok()
    .flatten()
}

/// 选下载目录，取消返回 None
#[tauri::command]
async fn pick_folder(current: Option<String>) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = rfd::FileDialog::new().set_title("选择下载目录");
        if let Some(dir) = current.filter(|d| !d.trim().is_empty()) {
            if std::path::Path::new(&dir).is_dir() {
                dialog = dialog.set_directory(&dir);
            }
        }
        dialog.pick_folder().map(|p| p.display().to_string())
    })
    .await
    .ok()
    .flatten()
}

/// 读剪贴板文本（前端用来一键填入磁力链接）
#[tauri::command]
fn read_clipboard() -> Option<String> {
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut c| c.get_text().ok())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/* ---------------- 无边框窗口控制 ---------------- */

#[tauri::command]
fn win_min(window: tauri::Window) {
    let _ = window.minimize();
}

#[tauri::command]
fn win_toggle_max(window: tauri::Window) -> bool {
    let maximized = window.is_maximized().unwrap_or(false);
    if maximized {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
    !maximized
}

#[tauri::command]
fn win_close(window: tauri::Window) {
    let _ = window.close();
}

#[tauri::command]
fn win_drag(window: tauri::Window) {
    let _ = window.start_dragging();
}

/* ---------------- 窗口硬化：别让它像浏览器 ---------------- */

/// WebView2 默认带着浏览器的壳：右键有「刷新/另存为/打印/检查」，F5 和 Ctrl+R 能重载页面。
/// 这在一个应用里全是负担——右键被我们的自绘菜单接管，重载会把界面状态整套丢掉。
/// 所以直接改 WebView2 的 Settings：默认右键菜单关掉、浏览器加速键关掉、开发者工具关掉。
#[cfg(windows)]
fn harden_webview(window: &tauri::WebviewWindow) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
    use windows_core::Interface;

    let _ = window.with_webview(|webview| unsafe {
        let core = match webview.controller().CoreWebView2() {
            Ok(c) => c,
            Err(_) => return,
        };
        let settings = match core.Settings() {
            Ok(s) => s,
            Err(_) => return,
        };
        let _ = settings.SetAreDefaultContextMenusEnabled(false);
        let _ = settings.SetAreDevToolsEnabled(false);
        if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
            let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
        }
    });
}

#[cfg(not(windows))]
fn harden_webview(_window: &tauri::WebviewWindow) {}

fn main() {
    let settings = load_settings();
    let cfg = EngineConfig {
        out_dir: PathBuf::from(&settings.out_dir),
        upnp: settings.upnp,
        listen_port: settings.listen_port,
        dht: settings.dht,
    };

    let engine = tauri::async_runtime::block_on(Engine::new(cfg)).expect("初始化下载引擎失败");

    if settings.limit_kib > 0 {
        engine.set_download_limit(Some(settings.limit_kib.saturating_mul(1024)));
    }

    tauri::Builder::default()
        .manage(AppState {
            engine,
            settings: std::sync::Mutex::new(settings),
            dl: bilicore::DlStore::new(),
        })
        .invoke_handler(tauri::generate_handler![
            info,
            list_tasks,
            add_task,
            pause_task,
            resume_task,
            remove_task,
            open_dir,
            set_settings,
            pick_torrent,
            pick_folder,
            read_clipboard,
            bili_resolve,
            bili_start,
            dl_list,
            dl_remove,
            ffmpeg_probe,
            find_ffmpeg_auto,
            win_min,
            win_toggle_max,
            win_close,
            win_drag
        ])
        .setup(|app| {
            if let Some(win) = tauri::Manager::get_webview_window(app, "main") {
                harden_webview(&win);
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("窗口启动失败");
}
