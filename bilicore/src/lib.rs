//! B 站视频下载：贴链接 → 解析 → 下载 → （必要时）ffmpeg 合并。
//!
//! 这里做的是所有「解析站」都在做的事：调 B 站自己的 web 接口拿播放地址，
//! 带 Referer/UA 把 CDN 上的流拉下来。
//!
//! 两条路：
//! - qn <= 64（720P 及以下）：走 `fnval=1` 的 durl，音视频已经是混好的单文件，零依赖；
//! - qn > 64（1080P 起）：走 `fnval=4048` 的 DASH，视频和音频是两条流，必须 ffmpeg `-c copy` 合并。
//!   没找到 ffmpeg 时自动退回 720P 单文件，不让用户白等。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/* ---------------- 任务列表（网页视频） ---------------- */

#[derive(Serialize, Clone)]
pub struct DlTaskDto {
    pub id: usize,
    pub title: String,
    /// 解析中 / 下载中 / 合并中 / 已完成 / 已取消 / 出错
    pub stage: String,
    /// 质量、分段之类的补充说明
    pub detail: String,
    pub done: u64,
    pub total: u64,
    pub percent: f64,
    pub path: Option<String>,
    pub error: Option<String>,
}

struct DlTask {
    id: usize,
    title: String,
    stage: String,
    detail: String,
    done: u64,
    total: u64,
    percent: f64,
    path: Option<String>,
    error: Option<String>,
    cancel: Arc<AtomicBool>,
}

impl DlTask {
    fn dto(&self) -> DlTaskDto {
        DlTaskDto {
            id: self.id,
            title: self.title.clone(),
            stage: self.stage.clone(),
            detail: self.detail.clone(),
            done: self.done,
            total: self.total,
            percent: self.percent,
            path: self.path.clone(),
            error: self.error.clone(),
        }
    }
}

pub struct DlStore {
    tasks: Mutex<Vec<Arc<Mutex<DlTask>>>>,
    next: AtomicUsize,
}

impl DlStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            tasks: Mutex::new(Vec::new()),
            next: AtomicUsize::new(1),
        })
    }

    pub fn snapshot(&self) -> Vec<DlTaskDto> {
        let tasks = self.tasks.lock().unwrap();
        tasks.iter().map(|t| t.lock().unwrap().dto()).collect()
    }

    /// 只把任务从列表摘掉并打取消标记，已下载的文件保留
    pub fn remove(&self, id: usize) {
        let mut tasks = self.tasks.lock().unwrap();
        if let Some(pos) = tasks.iter().position(|t| t.lock().unwrap().id == id) {
            let task = tasks.remove(pos);
            task.lock().unwrap().cancel.store(true, Ordering::Relaxed);
        }
    }

    fn create(&self, title: String, detail: String) -> (Arc<Mutex<DlTask>>, Arc<AtomicBool>) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        let task = Arc::new(Mutex::new(DlTask {
            id,
            title,
            stage: "解析中".into(),
            detail,
            done: 0,
            total: 0,
            percent: 0.0,
            path: None,
            error: None,
            cancel: cancel.clone(),
        }));
        self.tasks.lock().unwrap().push(task.clone());
        (task, cancel)
    }
}

/* ---------------- 对外入口 ---------------- */

pub struct BiliCtx {
    pub out_dir: PathBuf,
    pub ffmpeg: Option<PathBuf>,
    pub cookie: String,
}

/// 起一个后台线程干活，界面靠 800ms 的轮询看进度
pub fn start(store: Arc<DlStore>, ctx: BiliCtx, input: String, qn: u32) {
    let (task, cancel) = store.create(detect_bvid(&input).unwrap_or_else(|| input.clone()), String::new());
    std::thread::spawn(move || {
        let result = run(&task, &cancel, &ctx, &input, qn);
        let mut t = task.lock().unwrap();
        match result {
            Ok(path) => {
                t.stage = "已完成".into();
                t.percent = 100.0;
                // detail 保留清晰度信息（鼠标悬停能看到落盘路径），不覆盖
                t.path = Some(path.display().to_string());
            }
            Err(e) => {
                if cancel.load(Ordering::Relaxed) {
                    t.stage = "已取消".into();
                } else {
                    t.stage = "出错".into();
                    t.error = Some(e);
                }
            }
        }
    });
}

/// 解析链接，给前端做预览（标题、分 P、时长）
pub fn resolve(input: &str, cookie: &str) -> Result<Value, String> {
    let agent = agent();
    let bvid = resolve_bvid(&agent, input)?;
    let view = api_json(
        &agent,
        cookie,
        &format!("https://api.bilibili.com/x/web-interface/view?bvid={bvid}"),
    )?;
    let data = view.get("data").ok_or("接口没返回视频信息")?;
    Ok(serde_json::json!({
        "bvid": data["bvid"],
        "title": data["title"],
        "cover": data["pic"],
        "duration": data["duration"],
        "pages": data["pages"].as_array().map(|ps| ps.iter().map(|p| serde_json::json!({
            "cid": p["cid"],
            "page": p["page"],
            "part": p["part"],
        })).collect::<Vec<_>>()).unwrap_or_default(),
    }))
}

/* ---------------- 主流程 ---------------- */

fn run(
    task: &Mutex<DlTask>,
    cancel: &AtomicBool,
    ctx: &BiliCtx,
    input: &str,
    qn: u32,
) -> Result<PathBuf, String> {
    let agent = agent();
    let (bvid, cid, title) = resolve_full(&agent, &ctx.cookie, input)?;
    {
        let mut t = task.lock().unwrap();
        t.title = title.clone();
        t.stage = "下载中".into();
    }

    let safe = sanitize(&title);
    let dir = ctx.out_dir.clone();
    std::fs::create_dir_all(&dir).map_err(|e| format!("建目录失败：{e}"))?;

    // 高清晰度需要 DASH；但未登录时 B 站给 DASH 最高只有 480P，
    // 反而不如 durl 的 720P 单文件，所以没 cookie 就直接按 720P 走。
    let mut want = qn;
    let mut note = String::new();
    if want > 64 && ctx.cookie.trim().is_empty() {
        want = 64;
        note = "（未登录，最高 720P）".to_string();
    } else if want > 64 && ctx.ffmpeg.is_none() {
        want = 64;
        note = "（未找到 ffmpeg，已改用 720P 单文件）".to_string();
    }

    if want <= 64 {
        durl_path(task, cancel, &agent, ctx, &bvid, cid, want, &safe, &dir, &note)
    } else {
        dash_path(task, cancel, &agent, ctx, &bvid, cid, want, &safe, &dir)
    }
}

#[allow(clippy::too_many_arguments)]
fn durl_path(
    task: &Mutex<DlTask>,
    cancel: &AtomicBool,
    agent: &ureq::Agent,
    ctx: &BiliCtx,
    bvid: &str,
    cid: u64,
    qn: u32,
    safe: &str,
    dir: &Path,
    note: &str,
) -> Result<PathBuf, String> {
    let v = playurl(agent, &ctx.cookie, bvid, cid, qn, 1)?;
    let durl = v
        .pointer("/data/durl")
        .and_then(|d| d.as_array())
        .ok_or("接口没给 durl（这个清晰度需要登录，或该视频不允许下载）")?;
    if durl.is_empty() {
        return Err("durl 是空的".into());
    }
    let codec = if v.pointer("/data/format").and_then(|f| f.as_str()) == Some("flv") {
        "flv"
    } else {
        "mp4"
    };

    let single = dir.join(format!("{safe}.{codec}"));

    // 以服务器实际返回的 quality 为准，而不是我们请求的 qn
    let real_qn = v
        .pointer("/data/quality")
        .and_then(|q| q.as_u64())
        .unwrap_or(qn as u64);
    let mut label = format!("{}{}", qn_name(real_qn), note);
    if real_qn < qn as u64 {
        label.push_str("（服务器只给到这个清晰度：检查 SESSDATA 是否失效）");
    }

    if durl.len() == 1 {
        let url = durl[0]["url"].as_str().ok_or("durl 缺少 url")?;
        set_detail(task, &format!("{label} 单文件"));
        download(agent, &ctx.cookie, url, &single, task, cancel)?;
        return Ok(single);
    }

    // 长视频会被切成几段，逐段下完再合并
    set_detail(task, &format!("{label} 共 {} 段", durl.len()));
    let mut parts = Vec::new();
    for (i, seg) in durl.iter().enumerate() {
        let url = seg["url"].as_str().ok_or("durl 缺少 url")?;
        let part = dir.join(format!("{safe}.part{i}.{codec}"));
        download(agent, &ctx.cookie, url, &part, task, cancel)?;
        parts.push(part);
    }
    if let Some(ffmpeg) = &ctx.ffmpeg {
        set_stage(task, "合并中");
        merge_parts(ffmpeg, &parts, &single)?;
        for p in &parts {
            let _ = std::fs::remove_file(p);
        }
        Ok(single)
    } else {
        // 没有 ffmpeg 就把分片留在原地，至少内容是全的
        set_detail(task, "已下载全部片段（没有 ffmpeg，未合并）");
        Ok(parts.remove(0))
    }
}

#[allow(clippy::too_many_arguments)]
fn dash_path(
    task: &Mutex<DlTask>,
    cancel: &AtomicBool,
    agent: &ureq::Agent,
    ctx: &BiliCtx,
    bvid: &str,
    cid: u64,
    qn: u32,
    safe: &str,
    dir: &Path,
) -> Result<PathBuf, String> {
    let ffmpeg = ctx.ffmpeg.as_ref().ok_or("DASH 需要 ffmpeg")?;
    let v = playurl(agent, &ctx.cookie, bvid, cid, qn, 4048)?;
    let dash = v.pointer("/data/dash").ok_or("接口没给 dash（这个清晰度需要大会员登录）")?;

    let videos = dash["video"].as_array().ok_or("没有视频流")?;
    let video = videos
        .iter()
        .filter(|s| s["id"].as_u64().unwrap_or(0) <= qn as u64)
        .max_by_key(|s| s["bandwidth"].as_u64().unwrap_or(0))
        .or_else(|| {
            videos
                .iter()
                .min_by_key(|s| s["id"].as_u64().unwrap_or(0))
        })
        .ok_or("没有可用的视频流")?;

    let audios = dash["audio"].as_array().ok_or("没有音频流")?;
    let audio = audios
        .iter()
        .max_by_key(|s| s["bandwidth"].as_u64().unwrap_or(0))
        .ok_or("没有可用的音频流")?;

    let v_url = stream_url(video).ok_or("视频流缺少地址")?;
    let a_url = stream_url(audio).ok_or("音频流缺少地址")?;
    let real_qn = video["id"].as_u64().unwrap_or(qn as u64);
    let mut label = format!(
        "{} {}",
        qn_name(real_qn),
        video["codecs"].as_str().unwrap_or("")
    );
    if real_qn < qn as u64 {
        label.push_str("（服务器只给到这个清晰度：检查 SESSDATA 是否失效）");
    }
    set_detail(task, &label);

    let v_tmp = dir.join(format!("{safe}.video.m4s"));
    let a_tmp = dir.join(format!("{safe}.audio.m4s"));
    download(agent, &ctx.cookie, v_url, &v_tmp, task, cancel)?;
    download(agent, &ctx.cookie, a_url, &a_tmp, task, cancel)?;

    set_stage(task, "合并中");
    let out = dir.join(format!("{safe}.mp4"));
    merge_av(ffmpeg, &v_tmp, &a_tmp, &out)?;
    let _ = std::fs::remove_file(&v_tmp);
    let _ = std::fs::remove_file(&a_tmp);
    Ok(out)
}

fn qn_name(qn: u64) -> &'static str {
    match qn {
        6 => "240P",
        16 => "360P",
        32 => "480P",
        64 => "720P",
        74 => "720P60",
        80 => "1080P",
        112 => "1080P+",
        116 => "1080P60",
        120 => "4K",
        125 => "HDR",
        127 => "8K",
        _ => "原始画质",
    }
}

fn stream_url(s: &Value) -> Option<&str> {
    s["baseUrl"]
        .as_str()
        .or_else(|| s["base_url"].as_str())
        .or_else(|| s["backupUrl"].as_array().and_then(|a| a.first()).and_then(|u| u.as_str()))
        .or_else(|| s["backup_url"].as_array().and_then(|a| a.first()).and_then(|u| u.as_str()))
}

/* ---------------- ffmpeg ---------------- */

/// 找 ffmpeg：设置里指定的 → D:\dev\ffmpeg（本机工具链目录）→ PATH
pub fn find_ffmpeg(preferred: &str) -> Option<PathBuf> {
    let preferred = preferred.trim();
    if !preferred.is_empty() {
        let p = PathBuf::from(preferred);
        if p.is_file() {
            return Some(p);
        }
        let exe = p.join("ffmpeg.exe");
        if exe.is_file() {
            return Some(exe);
        }
    }
    let dev = PathBuf::from(r"D:\dev\ffmpeg\ffmpeg.exe");
    if dev.is_file() {
        return Some(dev);
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join("ffmpeg.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn ffmpeg_cmd(ffmpeg: &Path) -> Command {
    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：别让控制台窗口闪一下
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn merge_av(ffmpeg: &Path, video: &Path, audio: &Path, out: &Path) -> Result<(), String> {
    let output = ffmpeg_cmd(ffmpeg)
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(video)
        .arg("-i")
        .arg(audio)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(out)
        .output()
        .map_err(|e| format!("调用 ffmpeg 失败：{e}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffmpeg 合并失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn merge_parts(ffmpeg: &Path, parts: &[PathBuf], out: &Path) -> Result<(), String> {
    let list = out.with_extension("concat.txt");
    let mut text = String::new();
    for p in parts {
        text.push_str(&format!("file '{}'\n", p.display()));
    }
    std::fs::write(&list, text).map_err(|e| format!("写分片清单失败：{e}"))?;

    let output = ffmpeg_cmd(ffmpeg)
        .args(["-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i"])
        .arg(&list)
        .args(["-c", "copy"])
        .arg(out)
        .output()
        .map_err(|e| format!("调用 ffmpeg 失败：{e}"))?;
    let _ = std::fs::remove_file(&list);
    if !output.status.success() {
        return Err(format!(
            "ffmpeg 合并分片失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/* ---------------- 接口调用 ---------------- */

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent(UA)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build()
}

/// 把用户填的 SESSDATA 变成合法的 Cookie 头。
///
/// 用户从浏览器里复制时常常只拿到值（`40bd18eb%2C1...`），少了 `SESSDATA=` 这个名，
/// 直接当 Cookie 头发出去 B 站是不认的——表现为「明明填了 cookie，却只给 480P」。
fn cookie_header(raw: &str) -> Option<String> {
    let v = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let v = v.trim_end_matches(';').trim();
    if v.is_empty() {
        return None;
    }
    if v.contains('=') {
        Some(v.to_string())
    } else {
        Some(format!("SESSDATA={v}"))
    }
}

/// 只发请求 + 解析 JSON，不看 code（给 wbi_img 这种「未登录也有数据」的接口用）
fn raw_json(agent: &ureq::Agent, cookie: &str, url: &str) -> Result<Value, String> {
    let mut req = agent
        .get(url)
        .set("Referer", "https://www.bilibili.com")
        .set("Origin", "https://www.bilibili.com");
    if let Some(h) = cookie_header(cookie) {
        req = req.set("Cookie", &h);
    }
    let resp = req.call().map_err(|e| format!("请求失败：{e}"))?;
    let text = resp.into_string().map_err(|e| format!("读取响应失败：{e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("返回的不是 JSON：{e}"))
}

fn api_json(agent: &ureq::Agent, cookie: &str, url: &str) -> Result<Value, String> {
    let v = raw_json(agent, cookie, url)?;
    if let Some(code) = v["code"].as_i64() {
        if code != 0 {
            let msg = v["message"].as_str().unwrap_or("");
            return Err(format!(
                "B 站接口返回 {code}：{msg}{}",
                match code {
                    -352 => "（触发风控，检查 cookie 或稍后再试）",
                    -404 => "（视频不存在或已删除）",
                    -10403 => "（地区限制）",
                    -101 => "（这个清晰度需要登录，请填写 SESSDATA）",
                    _ => "",
                }
            ));
        }
    }
    Ok(v)
}

/// 链接 → bvid。支持短链 b23.tv、带 ?p= 的完整 URL、纯 BV 号
fn resolve_bvid(agent: &ureq::Agent, input: &str) -> Result<String, String> {
    if let Some(bv) = detect_bvid(input) {
        return Ok(bv);
    }
    let trimmed = input.trim();
    if trimmed.contains("b23.tv") || trimmed.contains("bili2233") {
        let resp = agent
            .get(trimmed)
            .set("Referer", "https://www.bilibili.com")
            .call()
            .map_err(|e| format!("短链解析失败：{e}"))?;
        let final_url = resp.get_url().to_string();
        if let Some(bv) = detect_bvid(&final_url) {
            return Ok(bv);
        }
    }
    Err("没从链接里找到 BV 号".into())
}

fn detect_bvid(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i + 12 <= bytes.len() {
        if &bytes[i..i + 2] == b"BV" {
            let tail = &input[i + 2..input.len().min(i + 12)];
            if tail.len() == 10 && tail.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Some(input[i..i + 12].to_string());
            }
        }
        i += 1;
    }
    None
}

fn resolve_full(agent: &ureq::Agent, cookie: &str, input: &str) -> Result<(String, u64, String), String> {
    let bvid = resolve_bvid(agent, input)?;
    let view = api_json(
        agent,
        cookie,
        &format!("https://api.bilibili.com/x/web-interface/view?bvid={bvid}"),
    )?;
    let data = view.get("data").ok_or("接口没返回视频信息")?;
    let title = data["title"].as_str().unwrap_or(&bvid).to_string();

    // ?p=N 选分 P，默认第一 P
    let page_no = input
        .split("p=")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1);
    let pages = data["pages"].as_array().ok_or("没有分 P 信息")?;
    let page = pages
        .get(page_no.saturating_sub(1))
        .or_else(|| pages.first())
        .ok_or("分 P 列表是空的")?;
    let cid = page["cid"].as_u64().ok_or("缺少 cid")?;
    let part = page["part"].as_str().unwrap_or("");
    let title = if pages.len() > 1 && !part.is_empty() {
        format!("{title} - P{} {part}", page_no)
    } else {
        title
    };
    Ok((bvid, cid, title))
}

/// playurl 现在必须带 WBI 签名（w_rid + wts），否则 403/-352
fn playurl(
    agent: &ureq::Agent,
    cookie: &str,
    bvid: &str,
    cid: u64,
    qn: u32,
    fnval: u32,
) -> Result<Value, String> {
    let (img, sub) = wbi_keys(agent, cookie)?;
    let mixin = mixin_key(&img, &sub);
    let ts = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut params = vec![
        ("bvid".to_string(), bvid.to_string()),
        ("cid".to_string(), cid.to_string()),
        ("fnval".to_string(), fnval.to_string()),
        ("fnver".to_string(), "0".to_string()),
        ("fourk".to_string(), "1".to_string()),
        ("qn".to_string(), qn.to_string()),
        ("wts".to_string(), ts.to_string()),
    ];
    params.sort_by(|a, b| a.0.cmp(&b.0));
    let query = params
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let w_rid = md5_hex(&format!("{query}{mixin}"));
    api_json(
        agent,
        cookie,
        &format!("https://api.bilibili.com/x/player/wbi/playurl?{query}&w_rid={w_rid}"),
    )
}

fn wbi_keys(agent: &ureq::Agent, cookie: &str) -> Result<(String, String), String> {
    // 注意：未登录时 nav 会返回 code = -101，但 wbi_img 照样在 data 里，
    // 所以这里不能走 api_json 的 code 检查，否则没 cookie 就直接失败了。
    let nav = raw_json(agent, cookie, "https://api.bilibili.com/x/web-interface/nav")?;
    let img = nav
        .pointer("/data/wbi_img/img_url")
        .and_then(|v| v.as_str())
        .ok_or("拿不到 wbi img_url")?;
    let sub = nav
        .pointer("/data/wbi_img/sub_url")
        .and_then(|v| v.as_str())
        .ok_or("拿不到 wbi sub_url")?;
    Ok((key_from_url(img), key_from_url(sub)))
}

fn key_from_url(url: &str) -> String {
    url.rsplit('/')
        .next()
        .unwrap_or("")
        .split('.')
        .next()
        .unwrap_or("")
        .to_string()
}

/// B 站公开的混淆表，按它重排 img_key+sub_key 取前 32 位
fn mixin_key(img: &str, sub: &str) -> String {
    const TAB: [usize; 64] = [
        46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49, 33, 9, 42, 19,
        29, 28, 14, 39, 12, 38, 41, 13, 37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4,
        22, 25, 54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
    ];
    let orig: Vec<char> = format!("{img}{sub}").chars().collect();
    TAB.iter()
        .take(32)
        .filter_map(|&i| orig.get(i).copied())
        .collect()
}

fn md5_hex(s: &str) -> String {
    use md5::{Digest, Md5};
    let mut hasher = Md5::new();
    hasher.update(s.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/* ---------------- 下载 ---------------- */

fn download(
    agent: &ureq::Agent,
    cookie: &str,
    url: &str,
    dest: &Path,
    task: &Mutex<DlTask>,
    cancel: &AtomicBool,
) -> Result<u64, String> {
    let mut req = agent
        .get(url)
        .set("Referer", "https://www.bilibili.com")
        .set("Origin", "https://www.bilibili.com");
    if let Some(h) = cookie_header(cookie) {
        req = req.set("Cookie", &h);
    }
    let resp = req.call().map_err(|e| format!("下载失败：{e}"))?;
    let len: u64 = resp
        .header("Content-Length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    {
        let mut t = task.lock().unwrap();
        t.total += len;
    }

    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(dest).map_err(|e| format!("建文件失败：{e}"))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(dest);
            return Err("已取消".into());
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => return Err(format!("读取流失败：{e}")),
        };
        file.write_all(&buf[..n]).map_err(|e| format!("写文件失败：{e}"))?;
        got += n as u64;
        let mut t = task.lock().unwrap();
        t.done += n as u64;
        if t.total > 0 {
            t.percent = (t.done as f64 / t.total as f64 * 100.0).min(100.0);
        }
    }
    Ok(got)
}

/* ---------------- 小工具 ---------------- */

fn set_stage(task: &Mutex<DlTask>, stage: &str) {
    task.lock().unwrap().stage = stage.to_string();
}

fn set_detail(task: &Mutex<DlTask>, detail: &str) {
    task.lock().unwrap().detail = detail.to_string();
}

/// 文件名里不能出现的字符全换掉，顺便截断
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r' => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').to_string();
    let capped: String = trimmed.chars().take(80).collect();
    if capped.is_empty() {
        "bilibili-video".to_string()
    } else {
        capped
    }
}
