# SimpleDownloader

Tauri 2 + librqbit 的桌面下载器：BT / 磁力链接 + B 站网页视频，和 `D:\DoubaoTest\btclient` 的 CLI 共用同一个引擎库 `btcore`；B 站那部分抽成了 `bilicore`，GUI 和命令行共用。

- 单文件 exe：**8.7 MB**，无运行时依赖（用系统自带 WebView2）
- 界面是纯 HTML/CSS/JS，**不需要 npm**，`cargo build --release` 直接出包
- 无系统边框，标题栏自绘，和内容区连成一块
- 主界面只有三样东西：顶栏（图标 / ☰ / 名称 / 状态胶囊 / 打开目录 / 窗口按钮）、一条添加栏、任务列表
- 所有设置收在**左侧**抽屉里（图标在左，抽屉也从左滑出），保存后自动关闭
- B 站视频**不内置 ffmpeg**：720P 及以下直接下混流单文件，1080P 才需要系统里的 ffmpeg
- 同时提供命令行版 `sdcli.exe`（10 MB 级，BT + B 站都能下，见「命令行版」一节）

## 直接运行

```
D:\DoubaoTest\SimpleDownloader\SimpleDownloader.exe     :: 图形界面
D:\DoubaoTest\SimpleDownloader\sdcli.exe -h              :: 命令行
```

首次运行会在 exe 同目录创建 `downloads\` 作为下载目录，配置写到 `settings.json`。

## 界面

```
┌──────────────────────────────────────────────────────────────┐
│ SD ☰  SimpleDownloader  librqbit·Tauri  不限速 监听 DHT UPnP  打开目录   － □ ×│
├──────────────────────────────────────────────────────────────┤
│ [ 粘贴磁力链接...                            ] [粘贴] [种子文件…] [添加任务] │
│                                                              │
│  ┌────────────────────────────────────────────────────────┐  │
│  │ debian-13.8.0-amd64-netinst.iso        下载中   暂停   │  │
│  │ ████████████░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░   │  │
│  │ 26.5%  201.00 MiB / 758.00 MiB  ↓ 4.64 MiB/s  e75a...  │  │
│  └────────────────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────────────────┘
```

三种输入方式，按使用习惯分开：

| 来源 | 操作 |
|---|---|
| 磁力链接 | 直接 Ctrl+V 粘到输入框，或点「粘贴」从剪贴板读入 |
| `.torrent` 文件 | 点「种子文件…」→ 系统原生打开对话框（带 `*.torrent` 过滤）→ 自动加任务 |
| 下载目录 | 设置抽屉里点「选择…」→ 系统原生选择文件夹对话框，定位到当前目录 |
| B 站视频 | 粘贴视频链接 / BV 号直接添加，清晰度在设置抽屉里选（默认 720P） |

启动时如果剪贴板里正好是磁力链接、`.torrent` 路径或 B 站链接，会自动填进输入框。

顶栏：拖标题栏空白处移动窗口，双击在最大化／还原之间切换，`－ □ ×` 为自绘的最小化／最大化／关闭。「打开目录」在资源管理器里打开当前下载目录。

## 任务管理

每条任务右侧有「暂停 / 继续」和「删除」。删除是**两步确认**：第一次点变成红色「确认？」，3 秒内再点才真删，超时自动复原。删除只把任务从列表和会话里摘掉，**磁盘上的文件保留**。

在任务行上右键还有两个选项：

| 菜单项 | 行为 |
|---|---|
| 移除任务（保留文件） | 同删除按钮 |
| 移除任务并删除文件 | 连带删掉已下载的文件（同样要点两次确认） |

还没拿到元数据的磁力任务（界面显示「找种子中」）也会占一行，虽然没有文件表、不能暂停，但**随时可以删掉**，不会像以前那样把添加按钮卡死。

## 重复添加 / 本地已有文件

**不覆盖、也不改名加「（1）」，而是校验后复用。**

librqbit 打开已存在的文件时用 `truncate(false)` 复用同一个路径，添加后先跑一遍 `initial_check`：把磁盘上已有的分片按 info 里的 SHA1 逐块校验，对得上的直接标记为已完成，只补缺的部分。

所以三种情况：

| 本地情况 | 结果 |
|---|---|
| 已经下完 | 校验一遍后直接 100%，秒完成，不发数据（实测 758 MiB 文件 6 秒内到 96% 以上，速度显示成「266 MiB/s」那种假速度） |
| 下到一半（比如断电/关程序） | 从校验通过的位置续传，不会从头再来 |
| 同名但内容不同（别的种子同名文件） | 校验不过的分片会被**原地重写**，仍然是同一个文件名 |

代价是每次添加都要读一遍已有数据做校验，文件很大时开头会有一段「CPU 和磁盘在跑、网速是 0」的时间；好处是不会悄悄多出一堆 `xxx (1).iso`，也不会误删你自己放的同名文件。

## 它不是浏览器：右键、刷新、另存为全关掉

WebView2 默认带着一层浏览器的壳，在桌面应用里全是坑：

- 任意位置右键会弹出「刷新 / 另存为 / 打印 / 检查」，自己的自绘右键菜单被盖住；
- 点「另存为」能把整个界面存成一个 .html；
- 按 F5 / Ctrl+R 会重载页面，界面状态整套丢掉——**实测重载后还会多出一次落在「添加任务」按钮上的点击**，而启动逻辑刚把剪贴板里的磁力填进输入框，于是同一条磁力被重新提交。表现出来的现象就是用户报的那句「用刷新把刚删掉的假种子任务刷回来了」。

所以不只在前端 `preventDefault`，直接在 WebView2 的 Settings 上关掉（`main.rs` 的 `harden_webview`，启动时执行）：

| 设置 | 效果 |
|---|---|
| `AreDefaultContextMenusEnabled(false)` | 系统默认右键菜单彻底不出现 |
| `AreBrowserAcceleratorKeysEnabled(false)` | F5、Ctrl+R、Ctrl+P、Ctrl+S 这些浏览器快捷键全部失效 |
| `AreDevToolsEnabled(false)` | F12 / 审查元素关闭，release 版不该有调试面板 |

前端另加一道 `document.addEventListener("contextmenu", e => e.preventDefault())` 作双保险，任务行右键仍然弹出应用自己的菜单。

`with_webview` 需要 `webview2-com` 和 `windows-core` 两个 crate，**版本必须和 wry 用的一致**（当前 wry 0.58.2 → webview2-com 0.39 / windows-core 0.62），否则 `controller()` 返回的 COM 接口类型对不上、编不过。

## 网页视频（B 站）

粘贴 `https://www.bilibili.com/video/BV...`、`b23.tv` 短链或纯 BV 号，直接点「添加任务」即可 —— 添加栏不会因为这个功能多任何控件。任务和 BT 任务排在同一个列表里，左侧多一条竖线作区分。

下载视频是附加功能，所以清晰度不进主界面：

- **默认 720P**，不需要 ffmpeg，音画已混流，下完就能播；
- **第一次添加视频任务会弹一次提醒**，说明默认清晰度和去哪里改（记在 localStorage，之后不再弹）；
- **清晰度在设置抽屉里改**，只有两档：720P / 1080P。选 1080P 时会自动检测 ffmpeg，找不到就当场提示「没找到 ffmpeg」。

它做的事和各类「解析站」一样：调 B 站自己的 `view` / `playurl` 接口拿播放地址，带 `Referer` 和 UA 把 CDN 上的流拉下来。

两条路径，按设置里的清晰度自动选：

| 清晰度 | 接口 | 产物 | 需要 ffmpeg |
|---|---|---|---|
| 720P 及以下 | `fnval=1` 的 `durl` | 音视频已混流好的单个 mp4 | **不需要** |
| 1080P 及以上 | `fnval=4048` 的 DASH | 视频流 + 音频流两条 `.m4s`，`-c copy` 合并成 mp4 | 需要 |

`playurl` 现在必须带 WBI 签名（`w_rid` + `wts`），程序会自己从 `nav` 接口取 `img_key`/`sub_key`、按混淆表算出 `mixin_key` 再算 md5，全程不用管。

### ffmpeg 怎么处理（不打包进 exe）

按这个顺序找：

1. 配置里记下的路径（`ffmpeg_path`，可以是 exe，也可以是目录）
2. `D:\dev\ffmpeg\ffmpeg.exe`（本机工具链目录，写死在候选里）
3. `PATH` 里的 `ffmpeg`

ffmpeg 路径在抽屉里**只做展示**（灰字、不可编辑），旁边一个「自动查找」按钮：点一下按上面的顺序找，找到就把路径填进展示框并弹 toast；一个都找不到就弹系统文件选择框让你自己指 `ffmpeg.exe`，选中的路径会写回配置，下次直接命中。默认 720P 不需要 ffmpeg，所以找不到也照样能下载；exe 体积因此保持在 8.7 MB，ffmpeg 自己升级也不用重新打包。

### 登录态（可选）

设置里填 `SESSDATA` 就能下 1080P 及以上；不填也能用，但有两个降级：

- 选了 1080P 而没登录 → **自动按 720P 走 `durl`**，任务行标注「（未登录，最高 720P）」。注意未登录时 DASH 接口最高只给 480P，比 `durl` 的 720P 还差，所以这里必须降级而不是硬走 DASH。
- 有大会员 cookie 才有 1080P+ / 4K。

`SESSDATA` 存在 `settings.json` 里，输入框是密码型，保存后清空不回显（占位文字变成「已保存」）。

### 限制

- **目前只支持 B 站**（`bilibili.com/video/BV…`、`b23.tv` 短链、纯 BV 号）。公众号、YouTube、抖音等站点没有通用解析，代码里也没有通用适配层。
- 只下当前 P（链接带 `?p=3` 就下第 3 P），合集/番剧整季批量还没做。
- 不带弹幕、字幕、封面，只有视频本体。
- 长视频若被切成多段 `durl`，会逐段下载再合并（同样需要 ffmpeg），没有 ffmpeg 时保留分片文件。
- 接口和风控是 B 站说了算，报 `-352` 就是触发风控，等一会儿或换个 cookie。

## 设置项

点 ☰ 从**左侧**滑出设置抽屉（带半透明遮罩），里面是：下载目录、下载限速、UPnP、网页视频（清晰度 / ffmpeg / SESSDATA）、保存。点「保存」写入配置并自动收起；点遮罩、点右上角 ×、按 Esc 都能关。

```json
{
  "upnp": true,
  "listen_port": 0,
  "dht": true,
  "out_dir": "D:\\DoubaoTest\\SimpleDownloader\\downloads",
  "limit_kib": 512,
  "ffmpeg_path": "",
  "sessdata": "",
  "video_qn": 64
}
```

界面上只暴露四样：下载目录、下载限速、UPnP、网页视频（清晰度 / ffmpeg / SESSDATA）。`listen_port` 和 `dht` **仍在配置文件里但不进界面**——DHT 是磁力链接的命脉（关了基本没速度），端口几乎没人关心，做成开关只会让人误关。

| 字段 | 含义 | 生效时机 |
|---|---|---|
| `out_dir` | 下载落地目录。改完新加的任务落到新目录，已在跑的不动 | 立即（对下一个任务） |
| `limit_kib` | 全局下载限速，单位 KiB/s，0 = 不限速 | **立即生效**，不用重启 |
| `upnp` | 是否用 UPnP 让路由器开端口。关掉就只往外连，速度略降但不会报错 | 重启后 |
| `listen_port` | 入站监听端口，0 = 随机（不在界面里） | 重启后 |
| `dht` | 固定为 `true`（不在界面里） | 重启后 |
| `ffmpeg_path` | ffmpeg 的 exe 或所在目录。界面不可编辑，由「自动查找」按钮写入 | 立即（对下一个任务） |
| `sessdata` | B 站登录 cookie，1080P 及以上需要 | 立即（对下一个任务） |
| `video_qn` | 网页视频清晰度，64 = 720P（默认），80 = 1080P | 立即（对下一个任务） |

为什么分两种生效时机：UPnP / 端口 / DHT 在创建 BT 会话时就要定型，中途改必须重建会话、会把任务全丢掉，不值得；限速走 librqbit 的 session 级 limiter（`session.ratelimits.set_download_bps`），本身就能热改；目录靠 `AddTorrentOptions.output_folder` 逐任务指定，同样不用重建会话。

限速是**全局**的，不是单任务。librqbit 只暴露了 session 级、可热改的 limiter；单任务级只能在添加时通过 `AddTorrentOptions.ratelimits` 定一次，之后改不了，做成可调节控件会误导人。

## 图标

`SD` 字母 + 下箭头的深色圆角方块，AI 生成原图 `icon-src.png`（1536×1536），`make-icon.ps1` 把它缩成 16/24/32/48/64/128/256 七种尺寸、手写 ICO 头（PNG 压缩条目）输出到 `src-tauri/icons/icon.ico`。

想换图标：替换 `icon-src.png` 后重跑 `make-icon.ps1`，再编译即可。

## 实测（Debian 13.8.0 netinst 758 MiB）

| 动作 | 结果 |
|---|---|
| 界面添加 `.torrent` | 立即出现任务行，1 秒内出速度 |
| 粘磁力链接（Ctrl+V）回车 | 立即出现任务行，1.5 MiB/s 级别起速 |
| 点「粘贴」 | 剪贴板磁力链接填入输入框 |
| 点「种子文件…」 | 弹出系统原生打开对话框，过滤 `.torrent` |
| 点「选择…」 | 弹出系统原生选择文件夹对话框，定位到当前下载目录 |
| 拖标题栏 | 窗口跟随移动 |
| 双击标题栏 | 最大化 ↔ 还原 |
| `－ □ ×` | 最小化 / 最大化切换 / 退出 |
| 点「删除」两次 | 第一次变红「确认？」，第二次任务消失，文件留在磁盘 |
| 右键 → 移除任务（保留文件） | 任务消失，文件仍在 |
| 右键 → 移除任务并删除文件 | 两次确认后任务和文件一起消失 |
| 移除后重新添加同一磁力 | 进度直接跳回原来的位置继续，不产生 `(1)` 副本 |
| 添加死链磁力（不存在的 info hash） | 立刻出现「找种子中」占位行，可随时删除，不卡界面 |
| 空白处右键 | 无任何菜单（系统菜单已关，自绘菜单只出现在任务行） |
| 按 F5 / Ctrl+R | 无效，页面不重载，任务列表保持原样 |
| 删掉死种任务后按 F5 | 任务不再复活（这正是关闭浏览器加速键要解决的问题） |
| 粘 B 站链接（默认 720P） | 首次弹出一次提醒说明默认清晰度；任务行显示标题、`720P 单文件`，40–50 MiB 的视频约 20 秒下完，产物 `1280x720 h264 + aac`，无 ffmpeg 参与 |
| 添加栏 | 识别到 B 站链接也不多出任何控件，布局和只有 BT 时完全一致 |
| 设置里选 1080P | 自动跑一次 ffmpeg 检测；settings.json 里 `video_qn` 变 80，下一次添加按 1080P 走 |
| 选 1080P 但没登录 | 自动降级 720P，行尾标注「（未登录，最高 720P）」，不报错 |
| 设置抽屉 | 只剩下载目录、限速、UPnP、网页视频三样；监听端口和 DHT 已从界面移除 |
| 设置抽屉里点「自动查找」 | 展示框填上 `D:\dev\ffmpeg\ffmpeg.exe`，右下角 toast「已找到 ffmpeg」 |
| 把 ffmpeg 藏起来再点「自动查找」 | 候选位置全空 → 弹系统文件选择框（过滤器 `ffmpeg (*.exe)`）；取消后提示「没有选择 ffmpeg：1080P 会用不了，720P 不受影响」，展示框随探测结果清空 |
| 选 1080P 且有 SESSDATA | 走 DASH 下两条 `.m4s`，调 ffmpeg `-c copy` 合并成 mp4，临时文件自动删掉 |
| 进度刷新 | 800ms 一轮，显示百分比 / 已下载 / 总量 / 瞬时速度 / info_hash |
| 暂停 / 继续 | 徽标「已暂停」→「下载中」，断点续传 |
| 点 ☰ 开抽屉 | 左侧滑出，遮罩覆盖主界面，目录自动填当前值 |
| 保存并关闭 | `settings.json` 写入正确，抽屉自动收起，顶部限速徽标同步变「限速 512 KiB/s」，底部弹出提示 |
| 限速 512 KiB/s | 实速稳定在 320–460 KiB/s，未越过上限 |
| 完整下载 | 一路下到完成，徽标变绿色「已完成」 |

## 源码结构

```
src-tauri/
  src/main.rs        21 个命令：info / list_tasks / add_task / pause_task / resume_task /
                     remove_task / open_dir / set_settings / pick_torrent / pick_folder /
                     read_clipboard / bili_resolve / bili_start / dl_list / dl_remove /
                     ffmpeg_probe / find_ffmpeg_auto / win_min / win_toggle_max / win_close / win_drag
  tauri.conf.json    productName=SimpleDownloader，decorations=false，980×660，frontendDist 指 ../ui
  Cargo.toml         package 名 simpledownloader，btcore 与 bilicore 都走 path 依赖，
                     rfd 0.15 + arboard 3，opt-level=s + lto + strip
  capabilities/      窗口权限清单（core:default 等）
  icons/icon.ico     SD 图标，7 种尺寸
bilicore/
  src/lib.rs         B 站核心：BV 解析 / WBI 签名 / durl 与 DASH 两条下载路 / ffmpeg 合并 / 任务列表
cli/
  src/main.rs        sdcli：命令行版入口，BT 与 B 站两个子命令，文本进度
  Cargo.toml         package 名 sdcli，依赖 btcore + bilicore
ui/
  index.html  style.css  app.js     自绘标题栏 + 左侧抽屉 + 右键菜单，window.__TAURI__.core.invoke 调后端
icon-src.png        AI 生成的图标原图
make-icon.ps1       PNG → 多尺寸 ICO
```

`bilicore` 不依赖任何 GUI 框架（只用 `serde` / `serde_json` / `ureq` / `md-5`），所以命令行也能直接复用；GUI 那边原来的 `src/bili.rs` 已经删掉，改成 `bilicore` 依赖。

## 编译

```powershell
$env:PATH = "D:\dev\rust\cargo\bin;" + $env:PATH
$env:CARGO_HOME = "D:\dev\rust\cargo"
$env:RUSTUP_HOME = "D:\dev\rust\rustup"
Set-Location D:\DoubaoTest\SimpleDownloader\src-tauri
cmd /c '"D:\dev\VSBuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul 2>&1 && cargo build --release'
```

产物在 `src-tauri\target\release\simpledownloader.exe`，复制出来就是绿色版。

命令行版同样的环境，换目录即可：

```powershell
Set-Location D:\DoubaoTest\SimpleDownloader\cli
cmd /c '"D:\dev\VSBuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul 2>&1 && cargo build --release'
```

产物在 `cli\target\release\sdcli.exe`（首次编要编 librqbit，约 5 分钟；之后增量 1–2 分钟）。

踩过的坑：

1. **`tauri-build` 强制要求 `icons/icon.ico`**，没有就报 `required for generating a Windows Resource file`。不必装 Tauri CLI，手写 ICO 头即可。
2. **不用 `cargo tauri dev`**：本机没装 Tauri CLI / npm，但 `frontendDist` 指静态目录时，`cargo build` 会把前端直接嵌进二进制。改前端要重新编译（增量约 2 分半，lto 全量重链）。
3. **`tauri::Window` 没有 `toggle_maximize()`**，要自己 `is_maximized()` 分支调 `maximize()` / `unmaximize()`。
4. **双击最大化不能用 `dblclick`**：标题栏 `mousedown` 调 `win_drag` 会进入 Windows 系统级拖拽循环，浏览器收不到第二次点击，`dblclick` 永远不触发。改成在 `mousedown` 里按 400ms 时间差自己判双击。
5. **`data-tauri-drag-region` 在本工程不生效**：它走 `plugin:window|start_dragging`，需要 capabilities 里的窗口权限，配了也未必立刻可用，直接自绘更可控。
6. **原生文件对话框对 SendKeys 不响应**，自动化测试时要用 `keybd_event`；应用内窗口用 `SendKeys {ENTER}` 也常被吞。
7. **`session.delete` 在没元数据时会 panic**：librqbit 9.1.0 的 `Session::delete` 里 `metadata.load_full().expect("TODO")`，对还在找种子的磁力任务调用会直接 panic。现在的做法是先给任务占位、打取消标记，等元数据到了再补删。
8. **`add_torrent` 对**磁力**是「等到元数据才返回」**：死种会一直挂着不返回。前端因此不等 `add_task` 的结果（提交后立刻 refresh），否则「添加任务」按钮会永久置灰。
9. **`DataTransfer`/表单状态会跨 reload 复活**：F5 之后 WebView2 既保留输入框里的内容，又实测投递了一次按钮点击，于是剪贴板磁力被重复提交。别指望前端拦得干净，直接在 `AreBrowserAcceleratorKeysEnabled(false)` 上断掉 reload 这条路。
10. **`with_webview` 的闭包在 webview 线程执行**，里面别再碰 `AppState`，只用 `controller()` 拿到的 COM 指针；另外 `ICoreWebView2Settings3` 要从 `Settings` 上 `cast` 得到，得引 `windows-core` 的 `Interface`。
11. **改 Cargo.toml 后 cargo 有时不重编**，报 `Finished in 1.89s` 却没任何 `Compiling` 行——碰一下就 `(Get-Item src\main.rs).LastWriteTime = Get-Date` 再编。
12. **`x/web-interface/nav` 未登录就返回 `code: -101`，但 `data.wbi_img` 照样有**。WBI 签名要的正是这两个 key，所以取 key 时不能走统一的 `code != 0` 报错分支，否则没 cookie 时连 720P 都下不了（表现为「B 站接口返回 -101：账号未登录」）。
13. **没登录时 DASH 最高只给 480P**，比 `durl` 的 720P 还差。所以 qn > 64 且没有 cookie 时必须显式降级到 `durl` 720P，不能天真地「用户要 1080 就去请求 DASH，选最大的那条」。
14. **`fnval` 决定返回结构**：`1` 返回 `data.durl`（混流整文件，可能多段），`4048` 返回 `data.dash.{video,audio}`（分离流）。两者字段名混用 `baseUrl` 和 `base_url`，读取时都要兼容。
15. **`cmd.exe` 默认 936 代码页会把 UTF-8 中文打成乱码**（在 PowerShell 里跑没事，一进 `cmd /c` 或 `Start-Job` 就花）。CLI 启动时用 `SetConsoleOutputCP(65001)` 临时切 UTF-8，并用一个 Drop 守卫在退出时还原原代码页，免得污染用户的命令行窗口。

## 已知限制

- 任务列表只在内存里，**关程序即丢任务**（已下载的文件还在，重开再添加同一磁力会自动校验续传）。
- 限速是全局的，不是单任务。
- 没有做种/上传暂停、没有 RSS。
- 一次选多个种子不支持，得一个个来。
- B 站只下当前 P，不支持合集批量、弹幕、字幕、封面。
- B 站任务不能暂停（HTTP 单流下载），只能删了重下。
- `decorations=false` 下没有系统投影/圆角，边缘能拖拽缩放但视觉上不如原生窗口。
- 删除任务不会清理空目录：删文件只删 info 里列出的那些文件，任务自带的多层空文件夹会留下。
- 同名不同内容的文件是**原地覆盖**，不保留旧版本，也不提示。

## 命令行版（sdcli）

GUI 是给人点的，`sdcli.exe` 是给脚本用的：同一个 `bilicore` / `btcore`，没有窗口。

```powershell
sdcli <磁力链接 | .torrent | http(s) 种子> [-o 目录] [--limit 1024] [--no-upnp] [--no-dht] [--port 6881]
sdcli bili <视频链接 | BV 号> [-o 目录] [--qn 720|1080] [--cookie SESSDATA] [--ffmpeg 路径]
sdcli info <视频链接 | BV 号>       # 只解析，打印标题 / 时长 / 分 P
```

和 GUI 的对应关系：

| 能力 | GUI | CLI |
|---|---|---|
| BT / 磁力 / 种子文件 | 添加栏 + 任务列表 | `sdcli <来源>`，文本进度条 |
| B 站视频 | 添加栏识别链接，清晰度在设置里 | `sdcli bili <链接> --qn 1080` |
| 限速 | 设置抽屉 | `--limit <KiB/s>` |
| UPnP / DHT / 端口 | 只剩 UPnP 开关，端口和 DHT 固定在配置里 | `--no-upnp` / `--no-dht` / `--port` |
| 输出目录 | 设置抽屉里选 | `-o`（默认 `downloads`） |
| ffmpeg | 设置里点「自动查找」 | `--ffmpeg`，省略则自动找（`D:\dev\ffmpeg` → PATH） |
| SESSDATA | 设置抽屉里的密码框 | `--cookie`，也可以设环境变量 `SESSDATA` |

行为细节：

- **单任务、前台跑**，下完打印落盘路径就退出；Ctrl+C 直接中断（已下部分保留，但 B 站任务会留下半个文件）。
- 重复下载同一个视频是**原地覆盖**，不加 `(1)`；BT 走 librqbit 的 `overwrite: true`，会先校验已有文件再续传。
- 中文输出在 `cmd.exe` 的 936 代码页下也不会乱码：程序启动时把控制台输出代码页临时切到 UTF-8，退出时还原。
- `--qn 1080` 但没 cookie 会自动降级 720P，行尾标注「（未登录，最高 720P）」；没有 ffmpeg 同样降级并说明原因。
- 退出码：成功 `0`，下载出错 `1`。

---

仅供学习协议实现与个人备份使用。BT 种子与视频内容请自行确保有合法授权，遵守对应网站的服务条款。
