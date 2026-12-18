//! 供 CLI 和 GUI 共用的 BitTorrent 引擎封装。
//!
//! 这里只做三件事：建会话、加任务、读状态。
//! 进度怎么展示、界面长什么样，交给调用方。

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use anyhow::Context;
use librqbit::{
    AddTorrent, AddTorrentOptions, DhtSessionConfig, ListenerOptions, ManagedTorrent, Session,
    SessionOptions, TorrentStatsState,
};
use librqbit::api::TorrentIdOrHash;
use std::sync::Arc;

/// 引擎配置。默认值刻意保守：UPnP 打开、端口随机。
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// 下载落地目录
    pub out_dir: PathBuf,
    /// 是否尝试用 UPnP 在路由器上开端口
    pub upnp: bool,
    /// 监听端口，0 表示让系统随机分配
    pub listen_port: u16,
    /// 是否启用 DHT（关掉就只能靠 tracker）
    pub dht: bool,
}

impl EngineConfig {
    pub fn new(out_dir: impl Into<PathBuf>) -> Self {
        Self {
            out_dir: out_dir.into(),
            upnp: true,
            listen_port: 0,
            dht: true,
        }
    }
}

/// 一个任务的对外快照。UI 轮询这个结构就行。
#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: usize,
    pub name: Option<String>,
    pub info_hash: String,
    pub source: String,
    pub total_bytes: u64,
    pub progress_bytes: u64,
    pub percent: f64,
    pub finished: bool,
    pub paused: bool,
    pub error: Option<String>,
    /// 等待元数据的磁力链接：还没拿到文件列表
    pub awaiting_metadata: bool,
}

struct Task {
    id: usize,
    source: String,
    /// 磁力链接在拿到元数据前只有 info hash，先记下来好显示和辨别
    info_hash: String,
    /// 磁力链接要等元数据到达才有句柄；这期间是 None，界面显示「找种子中」
    handle: Option<Arc<ManagedTorrent>>,
    /// 拿元数据期间用户可能已经把任务删了，这里打标记，回来再补删
    cancel: Arc<AtomicBool>,
}

pub struct Engine {
    session: Arc<Session>,
    out_dir: PathBuf,
    tasks: Mutex<Vec<Task>>,
    next_id: AtomicUsize,
}

impl Engine {
    pub async fn new(cfg: EngineConfig) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(&cfg.out_dir)
            .with_context(|| format!("无法创建目录 {}", cfg.out_dir.display()))?;

        // 库默认 listen 为 None = 不监听入站端口，只能主动连别人。
        // 打开 TCP 监听（端口可配）能在对端主动连入时占便宜。
        let listener = ListenerOptions {
            enable_upnp_port_forwarding: cfg.upnp,
            listen_addr: (std::net::Ipv6Addr::UNSPECIFIED, cfg.listen_port).into(),
            ..Default::default()
        };

        let options = SessionOptions {
            listen: Some(listener),
            // Some(..) 启用 DHT，None 则只靠 tracker
            dht: if cfg.dht {
                Some(DhtSessionConfig::default())
            } else {
                None
            },
            ..Default::default()
        };

        let session = Session::new_with_opts(cfg.out_dir.clone(), options).await?;

        Ok(Arc::new(Self {
            session,
            out_dir: cfg.out_dir,
            tasks: Mutex::new(Vec::new()),
            next_id: AtomicUsize::new(1),
        }))
    }

    pub fn out_dir(&self) -> &Path {
        &self.out_dir
    }

    pub fn listen_addr(&self) -> Option<SocketAddr> {
        self.session.listen_addr()
    }

    pub fn dht_enabled(&self) -> bool {
        self.session.get_dht().is_some()
    }

    /// 加入一个任务。source 可以是磁力链接、.torrent 路径、或 http(s) 种子地址。
    /// 落到会话默认目录。
    pub async fn add(&self, source: &str) -> anyhow::Result<usize> {
        self.add_to(source, None).await
    }

    /// 加入一个任务并指定落地目录；`out_dir` 为 None 时用会话默认目录。
    ///
    /// 磁力链接会**先占一个任务槽再等元数据**，所以即使对端全死、元数据永远拿不到，
    /// 界面上也会出现一条「找种子中」的任务，用户随时能删掉它。
    pub async fn add_to(
        &self,
        source: &str,
        out_dir: Option<PathBuf>,
    ) -> anyhow::Result<usize> {
        let add = AddTorrent::from_cli_argument(source)?;

        let opts = AddTorrentOptions {
            // 库默认 false，会让重复添加/续传直接报错
            overwrite: true,
            // 每个任务可以落在不同目录，不必重建会话
            output_folder: out_dir.map(|p| p.display().to_string()),
            ..Default::default()
        };

        let info_hash = source
            .strip_prefix("magnet:?")
            .and_then(|_| librqbit::Magnet::parse(source).ok())
            .and_then(|m| m.as_id20())
            .map(|h| h.as_string())
            .unwrap_or_default();

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.tasks.lock().unwrap().push(Task {
            id,
            source: source.to_string(),
            info_hash,
            handle: None,
            cancel: cancel.clone(),
        });

        let response = match self.session.add_torrent(add, Some(opts)).await {
            Ok(r) => r,
            Err(e) => {
                // 加失败（路径不对、种子里解析不出东西）就把占位行撤掉
                self.tasks.lock().unwrap().retain(|t| t.id != id);
                return Err(e);
            }
        };

        let handle = response.into_handle().context("未能获得任务句柄")?;

        let cancelled = {
            let mut tasks = self.tasks.lock().unwrap();
            match tasks.iter_mut().find(|t| t.id == id) {
                Some(_t) if cancel.load(Ordering::Relaxed) => true,
                Some(t) => {
                    t.info_hash = handle.info_hash().as_string();
                    t.handle = Some(handle.clone());
                    false
                }
                None => true,
            }
        };

        if cancelled {
            // 等元数据期间被删了，回来把它从会话里摘掉
            let _ = self.session.delete(TorrentIdOrHash::Id(handle.id()), false).await;
        }

        Ok(id)
    }

    /// 设置全局下载限速（字节/秒），None 表示不限速。
    /// 走 session 级 limiter，改完立刻生效，不用重启也不用重建会话。
    pub fn set_download_limit(&self, bps: Option<u32>) {
        self.session
            .ratelimits
            .set_download_bps(bps.and_then(std::num::NonZeroU32::new));
    }

    /// 当前全局下载限速（字节/秒），None 表示不限速。
    pub fn download_limit(&self) -> Option<u32> {
        self.session
            .ratelimits
            .get_download_bps()
            .map(|v| v.get())
    }

    /// 所有任务的当前状态
    pub fn snapshot(&self) -> Vec<TaskInfo> {
        let tasks = self.tasks.lock().unwrap();
        tasks
            .iter()
            .map(|t| {
                // 磁力链接还没拿到元数据：只有占位行
                let Some(handle) = &t.handle else {
                    return TaskInfo {
                        id: t.id,
                        name: None,
                        info_hash: t.info_hash.clone(),
                        source: t.source.clone(),
                        total_bytes: 0,
                        progress_bytes: 0,
                        percent: 0.0,
                        finished: false,
                        paused: false,
                        error: None,
                        awaiting_metadata: true,
                    };
                };

                let stats = handle.stats();
                let paused = matches!(
                    stats.state,
                    TorrentStatsState::Paused | TorrentStatsState::Initializing { paused: true }
                );
                let percent = if stats.total_bytes == 0 {
                    0.0
                } else {
                    stats.progress_bytes as f64 / stats.total_bytes as f64 * 100.0
                };
                TaskInfo {
                    id: t.id,
                    name: handle.name(),
                    info_hash: handle.info_hash().as_string(),
                    source: t.source.clone(),
                    total_bytes: stats.total_bytes,
                    progress_bytes: stats.progress_bytes,
                    percent,
                    finished: stats.finished,
                    paused,
                    error: stats.error.clone(),
                    awaiting_metadata: stats.total_bytes == 0 && !stats.finished,
                }
            })
            .collect()
    }

    pub async fn pause(&self, id: usize) -> anyhow::Result<()> {
        let handle = self.handle_of(id)?;
        self.session.pause(&handle).await
    }

    pub async fn resume(&self, id: usize) -> anyhow::Result<()> {
        let handle = self.handle_of(id)?;
        self.session.unpause(&handle).await
    }

    /// 移除任务。
    ///
    /// `delete_files = false` 只从会话和列表里摘掉任务，磁盘上已下的文件保留；
    /// `true` 连文件一起删（librqbit 会按 info 里的文件表逐个删）。
    ///
    /// 还在等元数据的磁力任务：打个取消标记、先从列表摘掉，等 `add_to` 那边
    /// 拿到句柄后会自己补删（见 `add_to`）。
    pub async fn remove(&self, id: usize, delete_files: bool) -> anyhow::Result<()> {
        let task = {
            let mut tasks = self.tasks.lock().unwrap();
            let pos = tasks
                .iter()
                .position(|t| t.id == id)
                .with_context(|| format!("找不到任务 {id}"))?;
            tasks.remove(pos)
        };

        let Some(handle) = task.handle else {
            // 元数据还没到，交给 add_to 收尾
            task.cancel.store(true, Ordering::Relaxed);
            return Ok(());
        };

        self.session
            .delete(TorrentIdOrHash::Id(handle.id()), delete_files)
            .await
    }

    fn handle_of(&self, id: usize) -> anyhow::Result<Arc<ManagedTorrent>> {
        self.tasks
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.id == id)
            .with_context(|| format!("找不到任务 {id}"))?
            .handle
            .clone()
            .with_context(|| format!("任务 {id} 还在获取元数据，稍后再操作"))
    }

    pub async fn stop(&self) {
        self.session.stop().await
    }
}
