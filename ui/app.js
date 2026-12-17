const invoke = window.__TAURI__.core.invoke;

const el = (id) => document.getElementById(id);
const listEl = el("list");
const errEl = el("err");
const sourceEl = el("source");

// 记录上一帧字节数，用差值算瞬时速度
const last = new Map(); // "bt:1" / "dl:2" -> { bytes, at }
const rows = new Map(); // "bt:1" / "dl:2" -> DOM 引用

const keyOf = (t) => `${t.kind || "bt"}:${t.id}`;

function human(bytes) {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let v = Number(bytes) || 0;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u++;
  }
  return u === 0 ? `${v} B` : `${v.toFixed(2)} ${units[u]}`;
}

function speedOf(key, bytes) {
  const prev = last.get(key);
  const now = performance.now();
  let speed = 0;
  if (prev) {
    const dt = Math.max((now - prev.at) / 1000, 0.001);
    speed = Math.max(bytes - prev.bytes, 0) / dt;
  }
  last.set(key, { bytes, at: now });
  return speed;
}

/* ---------------- 任务行 ---------------- */

function rowFor(t) {
  const key = keyOf(t);
  let row = rows.get(key);
  if (row) return row;

  const isDl = t.kind === "dl";
  const wrap = document.createElement("div");
  wrap.className = "task" + (isDl ? " dl" : "");
  wrap.innerHTML = `
    <div class="top">
      <div class="name"></div>
      <span class="state"></span>
      <button class="toggle"></button>
      <button class="del" title="移除任务（保留已下载的文件）">删除</button>
    </div>
    <div class="barwrap"><div class="bar"></div></div>
    <div class="meta">
      <span class="pct"></span>
      <span class="size"></span>
      <span class="spd"></span>
      <span class="hash"></span>
    </div>`;

  const toggle = wrap.querySelector(".toggle");
  toggle.addEventListener("click", async () => {
    const id = Number(wrap.dataset.id);
    const paused = wrap.dataset.paused === "1";
    try {
      await invoke(paused ? "resume_task" : "pause_task", { id });
      last.delete(keyOf({ kind: "bt", id }));
      refresh();
    } catch (e) {
      showErr(String(e));
    }
  });

  // 删除：第一次点变成「确认？」，3 秒内再点才真删，避免误触
  const del = wrap.querySelector(".del");
  let confirmTimer = null;
  del.addEventListener("click", async () => {
    if (del.dataset.confirm !== "1") {
      del.dataset.confirm = "1";
      del.textContent = "确认？";
      del.classList.add("confirm");
      confirmTimer = setTimeout(() => {
        del.dataset.confirm = "";
        del.textContent = "删除";
        del.classList.remove("confirm");
      }, 3000);
      return;
    }
    clearTimeout(confirmTimer);
    const id = Number(wrap.dataset.id);
    try {
      if (wrap.dataset.kind === "dl") await doRemoveDl(id);
      else await doRemove(id, false);
    } catch (e) {
      showErr(String(e));
    }
  });

  wrap.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    // 网页视频任务只有「移除」（文件在磁盘上，删不删由用户自己决定）
    if (wrap.dataset.kind === "dl") return;
    openMenu(e.clientX, e.clientY, Number(wrap.dataset.id));
  });

  listEl.appendChild(wrap);
  row = {
    wrap,
    name: wrap.querySelector(".name"),
    state: wrap.querySelector(".state"),
    toggle,
    del,
    bar: wrap.querySelector(".bar"),
    pct: wrap.querySelector(".pct"),
    size: wrap.querySelector(".size"),
    spd: wrap.querySelector(".spd"),
    hash: wrap.querySelector(".hash"),
  };
  rows.set(key, row);
  return row;
}

/* ---------------- 右键菜单 ---------------- */

const menuEl = el("ctxmenu");

function openMenu(x, y, id) {
  menuEl.innerHTML = "";
  const add = (label, danger, onClick) => {
    const item = document.createElement("button");
    item.className = "ctx-item" + (danger ? " danger" : "");
    item.textContent = label;
    item.addEventListener("click", () => onClick(item));
    menuEl.appendChild(item);
    return item;
  };

  add("移除任务（保留文件）", false, async (item) => {
    closeMenu();
    try {
      await doRemove(id, false);
      toast("已移除任务，文件保留");
    } catch (e) {
      showErr(String(e));
    }
  });

  add("移除任务并删除文件", true, async (item) => {
    if (item.dataset.confirm !== "1") {
      item.dataset.confirm = "1";
      item.textContent = "再点一次确认删除文件";
      setTimeout(() => {
        if (!menuEl.contains(item)) return;
        item.dataset.confirm = "";
        item.textContent = "移除任务并删除文件";
      }, 3000);
      return;
    }
    closeMenu();
    try {
      await doRemove(id, true);
      toast("已移除任务并删除文件");
    } catch (e) {
      showErr(String(e));
    }
  });

  menuEl.classList.add("open");
  // 先渲染再量尺寸，防止超出窗口右/下边
  const rect = menuEl.getBoundingClientRect();
  const left = Math.min(x, window.innerWidth - rect.width - 8);
  const top = Math.min(y, window.innerHeight - rect.height - 8);
  menuEl.style.left = `${Math.max(8, left)}px`;
  menuEl.style.top = `${Math.max(8, top)}px`;
}

function closeMenu() {
  menuEl.classList.remove("open");
}

async function doRemove(id, deleteFiles) {
  await invoke("remove_task", { id, deleteFiles });
  const key = keyOf({ kind: "bt", id });
  last.delete(key);
  const row = rows.get(key);
  if (row) {
    row.wrap.remove();
    rows.delete(key);
  }
  refresh();
}

/// 网页视频任务：只摘任务，文件留在磁盘上
async function doRemoveDl(id) {
  await invoke("dl_remove", { id });
  const key = keyOf({ kind: "dl", id });
  last.delete(key);
  const row = rows.get(key);
  if (row) {
    row.wrap.remove();
    rows.delete(key);
  }
  refresh();
}

document.addEventListener("mousedown", (e) => {
  if (!menuEl.contains(e.target)) closeMenu();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeMenu();
});
window.addEventListener("blur", closeMenu);
listEl.addEventListener("scroll", closeMenu);

// 关掉 WebView2 自带的右键菜单（刷新/另存为/打印/检查）。
// 只对自己画的菜单放行，别处一律吞掉：这里是应用不是浏览器。
document.addEventListener("contextmenu", (e) => e.preventDefault());

sourceEl.addEventListener("contextmenu", (e) => e.preventDefault());

/* ---------------- 一次性提醒弹窗 ---------------- */

const modalEl = el("modal");

function showModal(title, text) {
  el("modal-title").textContent = title;
  el("modal-text").textContent = text;
  modalEl.classList.add("open");
}

function closeModal() {
  modalEl.classList.remove("open");
}

el("modal-ok").addEventListener("click", closeModal);
modalEl.addEventListener("mousedown", (e) => {
  if (e.target === modalEl) closeModal();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && modalEl.classList.contains("open")) closeModal();
});

function setState(row, text, cls) {
  row.state.textContent = text;
  row.state.className = "state " + (cls || "");
}

function render(tasks) {
  if (!tasks.length) {
    if (!listEl.querySelector(".empty")) {
      listEl.innerHTML = '<div class="empty">还没有任务</div>';
      rows.clear();
    }
    return;
  }
  const empty = listEl.querySelector(".empty");
  if (empty) empty.remove();

  const seen = new Set();
  for (const t of tasks) {
    const key = keyOf(t);
    seen.add(key);
    const row = rowFor(t);
    const isDl = t.kind === "dl";
    row.wrap.dataset.id = t.id;
    row.wrap.dataset.kind = t.kind || "bt";
    row.wrap.dataset.paused = t.paused ? "1" : "0";

    row.name.textContent = t.name;
    row.name.title = t.path || t.source || t.detail || t.name;

    const speed = speedOf(key, t.progress);
    row.bar.style.width = `${Math.min(t.percent, 100)}%`;
    row.pct.textContent = `${t.percent.toFixed(1)}%`;
    row.size.textContent = isDl
      ? t.total > 0
        ? `${human(t.progress)} / ${human(t.total)}`
        : human(t.progress)
      : t.awaiting_metadata
        ? "等待文件列表"
        : `${human(t.progress)} / ${human(t.total)}`;
    row.hash.textContent = isDl ? t.detail : t.info_hash;

    const finished = t.finished || t.percent >= 99.999;
    row.bar.classList.toggle("done", finished || t.paused);

    if (isDl) {
      // 网页视频：阶段由后端给，取消/出错/完成各一种颜色
      const stage = t.stage || "";
      const cls =
        stage === "已完成" ? "done" : stage === "出错" ? "err" : stage === "已取消" ? "paused" : "down";
      setState(row, stage, cls);
      if (stage === "已完成") {
        row.spd.textContent = "—";
      } else if (stage === "出错") {
        row.spd.textContent = t.error || "";
      } else {
        row.spd.textContent = speed > 0 ? `↓ ${human(speed)}/s` : "—";
      }
      row.toggle.style.display = "none";
    } else if (t.error) {
      setState(row, "出错", "err");
      row.spd.textContent = t.error;
    } else if (finished) {
      setState(row, "已完成", "done");
      row.spd.textContent = "—";
    } else if (t.paused) {
      setState(row, "已暂停", "paused");
      row.spd.textContent = "—";
    } else if (t.awaiting_metadata) {
      setState(row, "找种子中", "down");
      row.spd.textContent = "等待元数据";
    } else {
      setState(row, "下载中", "down");
      row.spd.textContent = `↓ ${human(speed)}/s`;
    }

    // 等元数据的任务没法暂停（连文件表都还没有），只留删除
    const canToggle = !isDl && !finished && !t.error && !t.awaiting_metadata;
    row.toggle.style.display = canToggle ? "" : "none";
    row.toggle.textContent = t.paused ? "继续" : "暂停";
  }

  for (const [key, row] of rows) {
    if (!seen.has(key)) {
      row.wrap.remove();
      rows.delete(key);
      last.delete(key);
    }
  }
}

/* ---------------- 顶部状态 ---------------- */

function showErr(msg) {
  errEl.textContent = msg || "";
}

let infoReady = false;
function renderInfo(m) {
  el("pill-listen").textContent = `监听 ${m.listen || "未监听"}`;
  el("pill-listen").className = "pill " + (m.listen ? "on" : "off");

  el("pill-dht").textContent = `DHT ${m.dht ? "开" : "关"}`;
  el("pill-dht").className = "pill " + (m.dht ? "on" : "off");

  el("pill-upnp").textContent = `UPnP ${m.upnp ? "开" : "关"}`;
  el("pill-upnp").className = "pill " + (m.upnp ? "on" : "off");

  el("pill-limit").textContent = m.limit_kib ? `限速 ${m.limit_kib} KiB/s` : "不限速";
  el("pill-limit").className = "pill " + (m.limit_kib ? "warn" : "");

  if (!infoReady) {
    infoReady = true;
    el("cb-upnp").checked = !!m.upnp;
    el("in-limit").value = m.limit_kib ?? 0;
    el("in-dir").value = m.out_dir ?? "";
    el("sel-video-qn").value = String(m.video_qn ?? 64);
    el("btn-open-dir").title = m.out_dir;
  }
  // ffmpeg 路径只做显示，自动探测结果变了就跟着变（找不到就清空，别留假路径）
  el("in-ffmpeg").value = m.ffmpeg ?? "";
  if (typeof m.has_sessdata === "boolean") {
    el("in-sessdata").placeholder = m.has_sessdata
      ? "SESSDATA 已保存（重新输入可覆盖）"
      : "SESSDATA（可选，1080P 需要登录）";
  }
}

async function refresh() {
  try {
    const [bt, dl, meta] = await Promise.all([
      invoke("list_tasks"),
      invoke("dl_list"),
      invoke("info"),
    ]);
    // 两种任务揉成一个列表：BT 在上，网页视频在下
    const tasks = [
      ...bt.map((t) => ({ ...t, kind: "bt" })),
      ...dl.map((t) => ({
        kind: "dl",
        id: t.id,
        name: t.title,
        source: t.detail,
        detail: t.detail,
        path: t.path,
        progress: t.done,
        total: t.total,
        percent: t.percent,
        info_hash: "",
        finished: t.stage === "已完成",
        paused: false,
        error: t.error,
        awaiting_metadata: false,
        stage: t.stage,
      })),
    ];
    render(tasks);
    renderInfo(meta);
  } catch (e) {
    showErr(String(e));
  }
}

/* ---------------- 左侧抽屉 ---------------- */

const sidebar = el("sidebar");
const scrim = el("scrim");

function openSidebar() {
  sidebar.classList.add("open");
  scrim.classList.add("open");
  el("in-dir").focus();
}

function closeSidebar() {
  sidebar.classList.remove("open");
  scrim.classList.remove("open");
}

function sidebarOpen() {
  return sidebar.classList.contains("open");
}

let toastTimer = null;
function toast(msg) {
  let node = document.querySelector(".toast");
  if (!node) {
    node = document.createElement("div");
    node.className = "toast";
    document.body.appendChild(node);
  }
  node.textContent = msg;
  node.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.classList.remove("show"), 2200);
}

/* ---------------- 添加任务 ---------------- */

/// B 站链接 / BV 号：走网页视频那条路
function looksBili(text) {
  return /bilibili\.com|b23\.tv|bili2233/i.test(text) || /^BV[0-9A-Za-z]{10}$/.test(text.trim());
}

/// 一次性提醒：默认 720P，想要更高去设置里改
function firstVideoTip() {
  if (localStorage.getItem("biliTipShown") === "1") return;
  localStorage.setItem("biliTipShown", "1");
  showModal(
    "开始下载网页视频",
    "视频默认下 720P：不需要 ffmpeg，音画合并好直接能播。\n\n想要 1080P，去左侧菜单里把「清晰度」改成 1080P，并确保机器上有 ffmpeg、设置里填了 SESSDATA。"
  );
}

async function submit(source) {
  const text = (source ?? "").trim();
  if (!text) return;
  showErr("");
  sourceEl.value = "";

  if (looksBili(text)) {
    firstVideoTip();
    try {
      await invoke("bili_start", { input: text });
      refresh();
    } catch (e) {
      showErr(String(e));
      if (!sourceEl.value) sourceEl.value = text;
    }
    return;
  }

  // 不阻塞等后端：磁力链接要拿元数据，死种可能一直等。
  // 后端会先占一条「找种子中」的任务，失败则自己撤掉。
  invoke("add_task", { source: text })
    .then(() => refresh())
    .catch((e) => {
      showErr(String(e));
      if (!sourceEl.value) sourceEl.value = text;
      refresh();
    });
}

function addTask() {
  return submit(sourceEl.value);
}

/* ---------------- 窗口拖动 / 按钮 ---------------- */
/* start_dragging 会进入 Windows 系统级拖拽循环，浏览器因此收不到 dblclick，
   所以双击最大化由这里按 mousedown 时间差自行判断。 */

const titlebar = el("titlebar");
let lastDown = 0;

titlebar.addEventListener("mousedown", (e) => {
  if (e.button !== 0) return;
  if (e.target.closest("button, input, .win-controls")) return;
  const now = Date.now();
  if (now - lastDown < 400) {
    lastDown = 0;
    invoke("win_toggle_max").catch(() => {});
    return;
  }
  lastDown = now;
  invoke("win_drag").catch(() => {});
});

el("btn-min").addEventListener("click", () => invoke("win_min").catch(() => {}));
el("btn-max").addEventListener("click", () => invoke("win_toggle_max").catch(() => {}));
el("btn-win-close").addEventListener("click", () => invoke("win_close").catch(() => {}));

/* ---------------- 事件 ---------------- */

el("btn-menu").addEventListener("click", () => (sidebarOpen() ? closeSidebar() : openSidebar()));
el("btn-close").addEventListener("click", closeSidebar);
scrim.addEventListener("click", closeSidebar);

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && sidebarOpen()) closeSidebar();
});

sourceEl.addEventListener("keydown", (e) => {
  if (e.key === "Enter") addTask();
});

el("btn-add").addEventListener("click", addTask);

// 粘贴：从剪贴板取磁力链接
el("btn-paste").addEventListener("click", async () => {
  try {
    const text = await invoke("read_clipboard");
    if (!text) {
      showErr("剪贴板里没有文本");
      return;
    }
    sourceEl.value = text;
    sourceEl.focus();
    showErr("");
  } catch (e) {
    showErr(String(e));
  }
});

// 种子文件：走系统「打开文件」对话框，选完直接加任务
el("btn-pick").addEventListener("click", async () => {
  try {
    const path = await invoke("pick_torrent");
    if (path) {
      submit(path);
      toast("已提交种子文件");
    }
  } catch (e) {
    showErr(String(e));
  }
});

// 目录：系统「选择文件夹」对话框
el("btn-pick-dir").addEventListener("click", async () => {
  try {
    const dir = await invoke("pick_folder", { current: el("in-dir").value });
    if (dir) el("in-dir").value = dir;
  } catch (e) {
    showErr(String(e));
  }
});

el("btn-open-dir").addEventListener("click", () =>
  invoke("open_dir", {}).catch((e) => showErr(String(e)))
);

el("btn-save").addEventListener("click", async () => {
  try {
    const sess = el("in-sessdata").value.trim();
    const s = await invoke("set_settings", {
      upnp: el("cb-upnp").checked,
      port: 0,
      dht: true,
      outDir: el("in-dir").value,
      limitKib: Number(el("in-limit").value) || 0,
      // ffmpeg 路径不在这里改，交给「自动查找」按钮
      ffmpegPath: null,
      // 空着就别覆盖已存的值
      sessdata: sess ? sess : null,
      videoQn: Number(el("sel-video-qn").value) || 64,
    });
    el("in-sessdata").value = "";
    showErr("");
    closeSidebar();
    toast(`已保存：限速 ${s.limit_kib ? s.limit_kib + " KiB/s" : "不限"}`);
    refresh();
  } catch (e) {
    showErr(String(e));
  }
});

// 自动查找 ffmpeg：先找已知位置，找不到就弹系统文件选择框
el("btn-probe-ffmpeg").addEventListener("click", async () => {
  try {
    const found = await invoke("find_ffmpeg_auto");
    if (found) {
      el("in-ffmpeg").value = found;
      showErr("");
      toast("已找到 ffmpeg");
    } else {
      showErr("没有选择 ffmpeg：1080P 会用不了，720P 不受影响");
    }
  } catch (e) {
    showErr(String(e));
  }
});

// 选 1080P 时自动检查一次 ffmpeg，缺了就当场提示
el("sel-video-qn").addEventListener("change", async () => {
  if (Number(el("sel-video-qn").value) <= 64) {
    showErr("");
    return;
  }
  try {
    const found = await invoke("ffmpeg_probe", { preferred: el("in-ffmpeg").value });
    if (found) {
      el("in-ffmpeg").value = found;
      showErr("");
    } else {
      showErr("没找到 ffmpeg：1080P 要先把音视频合并，点「自动查找」指定一个");
    }
  } catch (e) {
    showErr(String(e));
  }
});

/* ---------------- 启动 ---------------- */

refresh();
setInterval(refresh, 800);

// 启动时如果剪贴板里正好是磁力链接 / 种子路径 / B 站链接，直接填进输入框
(async () => {
  try {
    const text = await invoke("read_clipboard");
    if (!text) return;
    const looksMagnet = text.startsWith("magnet:?");
    const looksTorrent = /\.torrent$/i.test(text);
    if ((looksMagnet || looksTorrent || looksBili(text)) && !sourceEl.value) {
      sourceEl.value = text;
      sourceEl.focus();
      toast("已从剪贴板填入");
    }
  } catch (e) {
    /* 剪贴板读不到就算了，不影响使用 */
  }
})();
