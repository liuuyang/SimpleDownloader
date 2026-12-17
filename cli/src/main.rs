//! sdcli —— SimpleDownloader 的命令行版。
//!
//! 和 GUI 共用同一套核心：`btcore`（BT / 磁力）+ `bilicore`（B 站视频）。
//! 命令行只保留最必要的东西：一个来源、一个输出目录、几个开关。

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use btcore::{Engine, EngineConfig};

/// 把控制台输出代码页切成 UTF-8，进程结束（Drop）时还原原来的代码页
#[cfg(windows)]
struct ConsoleUtf8(u32);

#[cfg(windows)]
impl ConsoleUtf8 {
    fn new() -> Self {
        unsafe {
            let old = GetConsoleOutputCP();
            if old != 0 && old != 65001 {
                SetConsoleOutputCP(65001);
            }
            ConsoleUtf8(old)
        }
    }
}

#[cfg(windows)]
impl Drop for ConsoleUtf8 {
    fn drop(&mut self) {
        unsafe {
            if self.0 != 0 && self.0 != 65001 {
                SetConsoleOutputCP(self.0);
            }
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetConsoleOutputCP() -> u32;
    fn SetConsoleOutputCP(cp: u32) -> i32;
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

fn qn_name(qn: u32) -> &'static str {
    match qn {
        64 => "720P",
        80 => "1080P",
        _ => "默认画质",
    }
}

fn usage() {
    println!("sdcli —— SimpleDownloader 的命令行版（BT / 磁力链接 / B 站视频）");
    println!();
    println!("用法:");
    println!("  sdcli <磁力链接 | .torrent 文件 | http(s) 种子> [选项]");
    println!("  sdcli bili <视频链接 | BV 号> [选项]");
    println!("  sdcli info <视频链接 | BV 号>            只看解析结果，不下载");
    println!();
    println!("选项:");
    println!("  -o, --out <目录>     输出目录（默认 downloads）");
    println!("  --limit <KiB/s>      BT 下载限速，0 或省略表示不限（1024 = 1 MiB/s）");
    println!("  --no-upnp            不尝试用 UPnP 开端口");
    println!("  --no-dht             关闭 DHT，只走 tracker");
    println!("  --port <端口>        BT 监听端口，0 或省略表示随机");
    println!();
    println!("B 站专用:");
    println!("  --qn <720|1080>      清晰度，默认 720（不需要 ffmpeg）");
    println!("  --cookie <SESSDATA>  登录 cookie；带不带 SESSDATA= 前缀都行，也可以设环境变量 SESSDATA");
    println!("  --ffmpeg <路径>      ffmpeg 的 exe 或所在目录，省略则自动找（D:\\dev\\ffmpeg → PATH）");
    println!();
    println!("  -h, --help           显示本帮助");
    println!();
    println!("示例:");
    println!("  sdcli \"magnet:?xt=urn:btih:...\" -o D:\\Downloads");
    println!("  sdcli --limit 2048 debian.torrent");
    println!("  sdcli bili https://www.bilibili.com/video/BV1GJ411x7h7");
    println!("  sdcli bili BV1GJ411x7h7 --qn 1080 --cookie \"SESSDATA=xxx\" -o D:\\Videos");
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // 中文提示在 cmd.exe 默认的 936 代码页下会变乱码，临时切到 UTF-8，退出时还原
    #[cfg(windows)]
    let _console = ConsoleUtf8::new();

    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        usage();
        return Ok(());
    }

    let mut upnp = true;
    let mut dht = true;
    let mut port: u16 = 0;
    let mut limit_kib: u32 = 0;
    let mut out: Option<PathBuf> = None;
    let mut qn: u32 = 64;
    let mut cookie: Option<String> = None;
    let mut ffmpeg: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--no-upnp" => upnp = false,
            "--no-dht" => dht = false,
            "--port" => {
                i += 1;
                port = args.get(i).and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            "--limit" => {
                i += 1;
                limit_kib = args.get(i).and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            "-o" | "--out" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    out = Some(PathBuf::from(v));
                }
            }
            "--qn" => {
                i += 1;
                qn = match args.get(i).map(|s| s.to_ascii_lowercase()) {
                    Some(v) if v == "720" || v == "64" || v == "720p" => 64,
                    Some(v) if v == "1080" || v == "80" || v == "1080p" => 80,
                    other => other.and_then(|v| v.parse().ok()).unwrap_or(64),
                };
                if qn > 64 {
                    qn = 80;
                }
            }
            "--cookie" => {
                i += 1;
                cookie = args.get(i).cloned();
            }
            "--ffmpeg" => {
                i += 1;
                ffmpeg = args.get(i).cloned();
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    let cookie = cookie
        .or_else(|| std::env::var("SESSDATA").ok())
        .unwrap_or_default();

    let Some(cmd) = positional.first().cloned() else {
        usage();
        return Ok(());
    };

    match cmd.as_str() {
        "bili" => {
            let input = positional
                .get(1)
                .cloned()
                .context("bili 后面要跟视频链接或 BV 号")?;
            bili_download(input, out, qn, cookie, ffmpeg).await
        }
        "info" => {
            let input = positional
                .get(1)
                .cloned()
                .context("info 后面要跟视频链接或 BV 号")?;
            bili_info(input, cookie).await
        }
        _ => bt_download(cmd, out, upnp, dht, port, limit_kib).await,
    }
}

/* ---------------- BT / 磁力 ---------------- */

async fn bt_download(
    source: String,
    out: Option<PathBuf>,
    upnp: bool,
    dht: bool,
    port: u16,
    limit_kib: u32,
) -> anyhow::Result<()> {
    let out = out.unwrap_or_else(|| PathBuf::from("downloads"));
    println!("[sdcli] 输出目录: {}", out.display());
    println!(
        "[sdcli] UPnP: {}  DHT: {}  端口: {}  限速: {}",
        if upnp { "开" } else { "关" },
        if dht { "开" } else { "关" },
        if port == 0 {
            "随机".to_string()
        } else {
            port.to_string()
        },
        if limit_kib == 0 {
            "不限".to_string()
        } else {
            format!("{limit_kib} KiB/s")
        }
    );

    let engine = Engine::new(EngineConfig {
        out_dir: out.clone(),
        upnp,
        listen_port: port,
        dht,
    })
    .await?;

    if limit_kib > 0 {
        engine.set_download_limit(Some(limit_kib.saturating_mul(1024)));
    }
    if let Some(addr) = engine.listen_addr() {
        println!("[sdcli] 本地监听: {addr}");
    }

    let id = engine.add(&source).await?;

    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    let mut last_bytes: Option<u64> = None;
    let mut last_at = Instant::now();
    let mut announced_size = false;

    loop {
        ticker.tick().await;

        let Some(task) = engine.snapshot().into_iter().find(|t| t.id == id) else {
            println!("\n[sdcli] 任务已消失");
            break;
        };

        let speed = match last_bytes {
            Some(prev) => {
                let elapsed = last_at.elapsed().as_secs_f64().max(0.001);
                task.progress_bytes.saturating_sub(prev) as f64 / elapsed
            }
            None => 0.0,
        };
        last_bytes = Some(task.progress_bytes);
        last_at = Instant::now();

        if let Some(err) = &task.error {
            engine.stop().await;
            bail!("下载出错：{err}");
        }

        if task.awaiting_metadata {
            print!("\r[sdcli] 等待元数据 (DHT 中查找持有者)...        ");
            std::io::stdout().flush().ok();
            continue;
        }

        if !announced_size {
            if let Some(name) = &task.name {
                println!("[sdcli] 任务: {name}");
            }
            println!(
                "[sdcli] 总大小: {}  info_hash: {}",
                human(task.total_bytes),
                task.info_hash
            );
            announced_size = true;
        }

        print!(
            "\r[sdcli] {:>5.1}%  {} / {}  ↓ {}/s      ",
            task.percent,
            human(task.progress_bytes),
            human(task.total_bytes),
            human(speed as u64)
        );
        std::io::stdout().flush().ok();

        if task.finished {
            println!("\n[sdcli] 下载完成，文件在 {}", out.display());
            break;
        }
    }

    engine.stop().await;
    Ok(())
}

/* ---------------- B 站 ---------------- */

async fn bili_info(input: String, cookie: String) -> anyhow::Result<()> {
    let v = tokio::task::spawn_blocking(move || bilicore::resolve(&input, &cookie))
        .await
        .context("解析任务异常退出")?
        .map_err(|e| anyhow::anyhow!(e))?;

    println!("[sdcli] BV 号: {}", v["bvid"].as_str().unwrap_or("-"));
    println!("[sdcli] 标题: {}", v["title"].as_str().unwrap_or("-"));
    let secs = v["duration"].as_u64().unwrap_or(0);
    println!(
        "[sdcli] 时长: {}:{:02}",
        secs / 60,
        secs % 60
    );
    if let Some(pages) = v["pages"].as_array() {
        println!("[sdcli] 分 P: {} 个", pages.len());
        for p in pages.iter().take(10) {
            println!(
                "         P{} {}",
                p["page"].as_u64().unwrap_or(0),
                p["part"].as_str().unwrap_or("")
            );
        }
        if pages.len() > 10 {
            println!("         …… 其余 {} 个略", pages.len() - 10);
        }
    }
    Ok(())
}

async fn bili_download(
    input: String,
    out: Option<PathBuf>,
    qn: u32,
    cookie: String,
    ffmpeg: Option<String>,
) -> anyhow::Result<()> {
    let out = out.unwrap_or_else(|| PathBuf::from("downloads"));
    let ff = bilicore::find_ffmpeg(&ffmpeg.unwrap_or_default());

    println!("[sdcli] 输出目录: {}", out.display());
    println!(
        "[sdcli] 清晰度: {}  登录: {}  ffmpeg: {}",
        qn_name(qn),
        if cookie.trim().is_empty() { "否" } else { "是" },
        ff.as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "未找到".into())
    );

    let store = bilicore::DlStore::new();
    let ctx = bilicore::BiliCtx {
        out_dir: out.clone(),
        ffmpeg: ff,
        cookie,
    };
    bilicore::start(store.clone(), ctx, input, qn);

    let mut printed_title = String::new();
    loop {
        tokio::time::sleep(Duration::from_millis(400)).await;

        let snap = store.snapshot();
        let Some(t) = snap.first() else {
            bail!("任务意外消失");
        };

        if !t.title.is_empty() && t.title != printed_title {
            printed_title = t.title.clone();
            println!("\n[sdcli] 标题: {}", printed_title);
        }

        let stage = t.stage.as_str();
        let line = format!(
            "\r[sdcli] {} {:>5.1}%  {} / {}  {}      ",
            stage,
            t.percent,
            human(t.done),
            human(t.total),
            t.detail
        );
        print!("{line}");
        std::io::stdout().flush().ok();

        match stage {
            "已完成" => {
                println!("\n[sdcli] 下载完成: {}", t.path.clone().unwrap_or_default());
                if !t.detail.is_empty() {
                    println!("[sdcli] 说明: {}", t.detail);
                }
                return Ok(());
            }
            "出错" => {
                let err = t.error.clone().unwrap_or_else(|| "未知错误".into());
                println!();
                bail!("{err}");
            }
            "已取消" => {
                println!();
                bail!("任务已取消");
            }
            _ => {}
        }
    }
}
