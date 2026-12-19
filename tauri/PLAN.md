# RunningManager 2.0 — Rust + Tauri 重写方案（定稿）

本文件是**可直接照做的实施规格**。目标：把现有 Dear ImGui（C++）的进程管理器重写为
**Rust + Tauri 2 + 原生 HTML/CSS/JS**，一套代码同时支持 Windows 与 Linux，功能与现有版本对等，
界面在原有三套主题的基础上做得更美观、大气、简洁。

参考实现（旧代码，勿删除）：`../src/`（`UIManager.cpp` 界面、`ProcessManager_*.cpp` 进程、
`SystemMonitor_*.cpp` 系统信息）。本方案中标注「对齐旧版」的规则都可在旧代码中核到出处。

---

## 0. 已确定的技术决策（不要再重新选择）

| 项目 | 决定 |
| --- | --- |
| 桌面框架 | Tauri **2.x**（已锁定 tauri 2.13.1 / tauri-build 2.8.1 / tao 0.38 / wry 0.58） |
| 前端 | 原生 HTML + CSS + Vanilla JS，**无构建步骤**，`withGlobalTauri: true` 直接用 `window.__TAURI__.core.invoke` |
| 取数 | `sysinfo` **0.38.4**（**不要升级**：0.40 需要 rustc 1.95，本机是 1.92.0） |
| 目录 | 全部新代码放 `tauri/`，旧的 C++/CMake/debian 打包**原样保留** |
| 设置文件 | 沿用 `~/.runningmanager/.env`（KEY=VALUE），与旧版**互相兼容** |
| 窗口装饰 | 使用系统原生标题栏（不做自定义无边框标题栏） |
| 轮询 | 前端每 **1000ms** 调一次 `get_snapshot`，单次 IPC 返回系统信息 + 进程列表 |

工具链（已验证可用）：`rustc 1.92.0`、`cargo 1.92.0`、`node v24.11.1`、`npm 11.6.2`。

---

## 1. 当前进度（已完成，勿重复做）

```
tauri/
  src-tauri/
    Cargo.toml        已写好：tauri 2 / tauri-build 2 / serde(derive) / serde_json / sysinfo 0.38.4
                      release profile: opt-level="s", lto, strip
    Cargo.lock        已生成（377 个包）
    build.rs          已写好：tauri_build::build()
    src/main.rs       已写好：调用 runningmanager_lib::run()
    src/lib.rs        **占位**：目前只有裸 Builder，需要替换成完整实现
    icons/            已复制：icon.ico / icon.png / 32x32.png / 128x128.png / app.svg
```

**尚未创建**（本次要做的）：`tauri/package.json`、`tauri/src-tauri/tauri.conf.json`、
`tauri/src-tauri/capabilities/default.json`、`tauri/src-tauri/src/*`（业务代码）、`tauri/ui/*`（前端）。

---

## 2. 目标目录结构

```
tauri/
  package.json                 # 仅 devDependency: @tauri-apps/cli@^2，脚本 dev/build
  README.md                    # 新版构建与运行说明
  src-tauri/
    Cargo.toml  build.rs  Cargo.lock  tauri.conf.json
    capabilities/default.json
    icons/
    src/
      main.rs                  # 入口
      lib.rs                   # run()：Builder、manage(state)、invoke_handler、启动后台线程
      model.rs                 # 全部 DTO（serde Serialize，camelCase）
      state.rs                 # AppState：Mutex<Monitor> + 图标缓存 + GPU 采样缓存
      monitor.rs               # sysinfo 采样：进程列表 + CPU/内存/磁盘
      gpu.rs                   # GPU 名称/显存/占用（平台分支 + 后台线程）
      settings.rs              # ~/.runningmanager/.env 读写
      platform/mod.rs          # 统一入口：is_admin / window 探测 / bring_to_front / open_file_location / icon
      platform/windows.rs
      platform/linux.rs
  ui/
    index.html
    styles.css
    app.js
```

---

## 3. 配置文件（照抄）

### 3.1 `tauri/package.json`

```json
{
  "name": "runningmanager-tauri",
  "private": true,
  "version": "2.0.0",
  "scripts": {
    "dev": "tauri dev",
    "build": "tauri build"
  },
  "devDependencies": {
    "@tauri-apps/cli": "^2"
  }
}
```

### 3.2 `tauri/src-tauri/tauri.conf.json`

```json
{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "RunningManager",
  "version": "2.0.0",
  "identifier": "dev.runningmanager.desktop",
  "build": {
    "frontendDist": "../ui"
  },
  "app": {
    "withGlobalTauri": true,
    "windows": [
      {
        "label": "main",
        "title": "RunningManager",
        "width": 1200,
        "height": 760,
        "minWidth": 900,
        "minHeight": 560,
        "resizable": true
      }
    ],
    "security": {
      "csp": "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; connect-src ipc: http://ipc.localhost"
    }
  },
  "bundle": {
    "active": true,
    "icon": ["icons/32x32.png", "icons/128x128.png", "icons/icon.png", "icons/icon.ico"]
  }
}
```

> 图标数据用 `data:` URL，所以 CSP 的 `img-src` 必须允许 `data:`。

### 3.3 `tauri/src-tauri/capabilities/default.json`

```json
{
  "identifier": "default",
  "windows": ["main"],
  "permissions": ["core:default"]
}
```

> 自定义 `#[tauri::command]` 在 Tauri 2 默认对本应用窗口开放，不需要额外权限条目；`core:default`
> 只是为了让事件/窗口基础能力可用。

### 3.4 `Cargo.toml` 追加依赖

```toml
[dependencies]
base64 = "0.22"
png = "0.17"

[target.'cfg(windows)'.dependencies]
windows = { version = "0.59", features = [
  "Win32_Foundation",
  "Win32_Graphics_Dxgi",
  "Win32_Graphics_Gdi",
  "Win32_Security",
  "Win32_System_Performance",
  "Win32_System_Threading",
  "Win32_UI_Shell",
  "Win32_UI_WindowsAndMessaging",
] }

[target.'cfg(target_os = "linux")'.dependencies]
x11rb = "0.13"
libc = "0.2"
```

> 说明：`x11rb` 是纯 Rust 的 X11 协议实现，**不依赖 libX11 链接**，无需 `libx11-dev`，
> 避免旧版那种「有/无 X11 头文件」的双份代码。Wayland 会话下连不上 X11，此时走 `xdotool` 兜底。

---

## 4. 后端设计

### 4.1 数据模型（`model.rs`）

全部 `#[derive(Serialize)]` + `#[serde(rename_all = "camelCase")]`，前端拿到的就是 camelCase。

```rust
pub struct Snapshot {
    pub system: SystemInfo,
    pub processes: Vec<ProcessInfo>,   // 已按 pid 升序
    pub timestamp: u64,                // unix ms
}

pub struct SystemInfo {
    pub cpu_usage: f32,          // 0..100
    pub cpu_name: String,
    pub memory_total: u64,       // bytes
    pub memory_used: u64,
    pub memory_usage: f32,       // 0..100
    pub disks: Vec<DiskInfo>,
    pub gpu_name: String,
    pub gpu_usage: f32,          // 0..100；gpu_available=false 时前端显示 N/A
    pub gpu_available: bool,
    pub gpu_memory: u64,         // 显存 bytes，0 = 未知
}

pub struct DiskInfo {
    pub name: String,            // 展示名：Windows "C:"，Linux 挂载点
    pub mount_point: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub usage_percentage: f32,
}

pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,            // 展示名（见 4.3）
    pub username: String,
    pub full_path: String,       // 可执行文件完整路径，空 = 未知
    pub status: String,          // 英文展示文案："Running"/"Sleeping"/"Disk Wait"/"Zombie"/"Stopped"/"Idle"/"Not Responding"
    pub status_kind: String,     // 配色键："running"|"sleeping"|"disk"|"zombie"|"stopped"|"idle"|"notresponding"
    pub cpu_usage: f32,          // 百分比；cpu_valid=false 时前端显示 "-"
    pub cpu_valid: bool,
    pub memory_bytes: u64,
    pub is_admin: bool,
    pub has_window: bool,        // 是否有可见主窗口（决定「置前」是否可用、双击行为）
    pub not_responding: bool,    // 仅 Windows
}

pub struct Settings {
    pub theme: String,           // "blue" | "pink" | "dark"
    pub sidebar_width: f32,      // CSS px
    pub sort_column: i32,        // 0..6，见 4.6
    pub sort_descending: bool,
}
```

### 4.2 状态与采样（`state.rs` / `monitor.rs`）

```rust
pub struct AppState {
    pub monitor: Mutex<Monitor>,                 // sysinfo 采样器
    pub icons: Mutex<HashMap<String, Option<String>>>,  // exe path -> data URL
    pub gpu: Arc<Mutex<GpuSample>>,              // 后台线程写入
}
```

`Monitor` 内部持有 `System`、`Disks`、`Users`，**整个进程生命周期只创建一次**（重建会让
CPU 差值归零）。

`get_snapshot` 的采样顺序：

1. `system.refresh_processes(ProcessesToUpdate::All, true)`
2. `system.refresh_cpu_usage()`、`system.refresh_memory()`
3. `disks.refresh(false)`（保留未列出的磁盘，避免列表抖动）
4. `users.refresh()`（每 30 次采样一次即可）
5. 读 `gpu` 缓存（**不要在命令里 fork 进程**，见 4.5）
6. 组装 `Snapshot` 返回

**关键坑**：`sysinfo` 的 CPU 百分比依赖两次采样差值，且要求间隔 ≥ `MINIMUM_CPU_UPDATE_INTERVAL`（200ms）。
前端 1000ms 轮询满足要求；**启动时必须预热**——在 `run()` 里先 `refresh_all()` 一次，`sleep(250ms)`，
再 `refresh_all()` 一次，否则首屏 CPU 全是 0。`cpu_valid` 用于区分「还没有差值」与「真的是 0%」：
首次采样（进程刚出现、无上一次数据）置 `false`。

已核对可用的 sysinfo 0.38.4 API（源码已在本机 registry，可再核）：

- `System::new_all()`、`System::processes() -> &HashMap<Pid, Process>`、`System::cpus()`、
  `System::global_cpu_usage() -> f32`、`total_memory() / used_memory() -> u64`
- `Process::pid() / name() -> &OsStr / exe() -> Option<&Path> / cmd() -> &[OsString] /
  memory() -> u64 / cpu_usage() -> f32 / status() -> ProcessStatus /
  user_id() -> Option<&Uid> / effective_user_id() -> Option<&Uid> / kill() -> bool /
  kill_with(Signal) -> Option<bool>`
- `ProcessStatus` 变体：`Idle, Run, Sleep, Stop, Zombie, Tracing, Dead, Wakekill, Waking, Parked,
  LockBlocked, UninterruptibleDiskSleep, Suspended, Kernel, Userland`
- `Disks::new_with_refreshed_list()`、`Disks::refresh(bool)`、`Disks::list()`、
  `Disk::{name() -> &OsStr, mount_point() -> &Path, total_space(), available_space(), file_system()}`
- `Users::new_with_refreshed_list()`、`Users::refresh()`、`Users::list()`、
  `User::{id() -> &Uid, name() -> &str}`
- `Uid` 实现了 `Clone + PartialEq + Eq + Hash + Ord + Debug`，可直接做 `HashMap<Uid, String>` 的键
- `Cpu::brand() -> &str`

### 4.3 进程字段的取值规则（对齐旧版）

| 字段 | 规则 |
| --- | --- |
| 展示名 `name` | 优先 `exe()` 的文件名；取不到用 `name()`；Linux 需去掉 `exe` 末尾的 `" (deleted)"`；仍为空则 `"pid <N>"` |
| 内核线程过滤（Linux） | `exe()` 为 `None` **且** `cmd()` 为空 → 跳过不展示（对齐旧版） |
| `full_path` | `exe().to_string_lossy()`，无则空串 |
| `username` | 用 `user_id()`（取不到则 `effective_user_id()`）在 `Users` 列表里查名字；查不到用 uid 的十进制字符串；Windows 的 `Uid` 是 SID，**不要**当数字处理 |
| `memory_bytes` | `process.memory()`（RSS） |
| `cpu_usage` | `process.cpu_usage()`，**不做 100 上限截断**（多线程进程在 Windows 上可能 >100）；前端表格显示 1 位小数，侧栏仪表才 clamp 到 100 |
| `status` / `status_kind` | 见下表；`not_responding` 为真时强制 `Not Responding` / `notresponding`（对齐旧版优先级） |
| `is_admin` | Linux：`effective_user_id()` 为 0；Windows：令牌提升状态（见 4.4） |
| `has_window` | 平台探测（见 4.4） |

状态映射（`ProcessStatus` → 文案 / 配色键）：

| ProcessStatus | status | status_kind |
| --- | --- | --- |
| `Run` | Running | running |
| `Sleep` | Sleeping | sleeping |
| `UninterruptibleDiskSleep` | Disk Wait | disk |
| `Zombie` | Zombie | zombie |
| `Stop` / `Tracing` / `Suspended` | Stopped | stopped |
| `Idle` / `Parked` | Idle | idle |
| 其他（含 `Dead`/`Kernel`/`Userland`/未知） | Running | running |

### 4.4 平台能力（`platform/`）

统一入口（`platform/mod.rs`）：

```rust
pub fn is_admin(pid: u32) -> bool;                 // 每进程管理员/root 判定
pub fn collect_window_pids() -> HashSet<u32>;      // 有可见主窗口的 pid 集合
pub fn is_not_responding(pid: u32) -> bool;        // Windows 才有意义，Linux 恒 false
pub fn bring_to_front(pid: u32) -> Result<(), String>;
pub fn open_file_location(path: &str) -> Result<(), String>;
pub fn extract_icon(path: &str) -> Option<Vec<u8>>; // RGBA 32x32，仅 Windows
```

**Windows（`platform/windows.rs`，用 `windows` crate）**

- `is_admin`：`OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` → `OpenProcessToken(TOKEN_QUERY)` →
  `GetTokenInformation(TokenElevation)` → `TOKEN_ELEVATION.TokenIsElevated != 0`。
  拿不到句柄/令牌时返回 `false`（不要 panic）。启动时调一次 `EnableDebugPrivilege`（对齐旧版）。
- `collect_window_pids`：`EnumWindows` 回调里用 `GetWindowThreadProcessId` 取 pid，保留
  `IsWindowVisible` 且无 `WS_EX_TOOLWINDOW`、有标题的顶层窗口。
- `is_not_responding`：对目标 pid 的窗口调 `IsHungAppWindow`。
- `bring_to_front`：找到目标窗口后 `ShowWindow(SW_RESTORE)` + `SetForegroundWindow`；
  找不到窗口返回 `Err("no window")`。
- `open_file_location`：`Command::new("explorer").arg("/select,").arg(path)`，路径需转宽字符；
  不要等它退出（`spawn` 后立即返回）。
- `extract_icon`：`ExtractIconExW(path, 0, &mut large, &mut small, 1)` → `GetIconInfo` →
  `CreateDIBSection` 32bpp 32×32 + `DrawIconEx` → `GetDIBits` 拿 BGRA → 转 RGBA
  （图标是预乘 alpha，直接按 alpha 通道输出即可）→ 返回 `Vec<u8>`（RGBA，长度 32*32*4）。
  `DestroyIcon` / `DeleteObject` 必须释放。失败返回 `None`。

**Linux（`platform/linux.rs`，用 `x11rb` + `libc`）**

- `is_admin`：`effective_user_id()` 为 0（走 sysinfo，不重复读 `/proc`）。
- `collect_window_pids`：连接 X11（`x11rb::connect(None)`，失败即返回空集合），读根窗口
  `_NET_CLIENT_LIST`，对每个窗口读 `_NET_WM_PID`；跳过 `_NET_WM_WINDOW_TYPE` 为
  `DOCK`/`DESKTOP`/`TOOLTIP`/`NOTIFICATION` 的窗口；只保留 `map_state == IsViewable`
  （对齐旧版 `CollectGuiPids`）。
- `bring_to_front`：同上找窗口（优先可见、非 override_redirect；否则取第一个候选），
  向根窗口发 `_NET_ACTIVE_WINDOW` ClientMessage（`data.l[0] = 2`，`CurrentTime`），
  再 `map_raised` + `set_input_focus`。X11 不可用时兜底执行
  `xdotool search --onlyvisible --pid <pid> windowactivate --sync`（用 `Command`，
  先探测 `xdotool` 是否存在；没有则返回 `Err`）。
- `open_file_location`：`Command::new("xdg-open").arg(parent_dir).spawn()`；父目录为空时用 `/`。
- `is_not_responding`：恒 `false`。
- `extract_icon`：恒 `None`（前端渲染彩色字母徽标，对齐旧版 Linux 行为）。

### 4.5 GPU（`gpu.rs`）

**名称与显存**：启动时取一次并缓存。
**占用率**：由**后台线程**每 1000ms 采样一次，写入 `Arc<Mutex<GpuSample>>`；
`get_snapshot` 只读缓存，**绝不在命令里 fork 子进程**（`nvidia-smi` 会拖慢整个快照）。

Windows：
- 名称/显存：`CreateDXGIFactory1` → `EnumAdapters1` → `GetDesc1`，取第一个非软件适配器的
  `Description` 与 `DedicatedVideoMemory`。
- 占用率：PDH 通配计数器 `\GPU Engine(*)\Utilization Percentage`
  （`PdhOpenQueryW` → `PdhAddEnglishCounterW` → `PdhCollectQueryData` →
  `PdhGetFormattedCounterArrayW(PDH_FMT_DOUBLE)`），取所有实例中的**最大值**并 clamp 到 0..100。
  任一步失败 → `gpu_available = false`。

Linux（对齐旧版，名称来源换掉——Tauri 里没有 GL 上下文可读 `GL_RENDERER`）：
- 名称：先试 `nvidia-smi --query-gpu=name --format=csv,noheader`；再读
  `/sys/class/drm/card*/device/vendor` 映射 PCI 厂商（`0x1002` AMD、`0x10de` NVIDIA、
  `0x8086` Intel、`0x1af4` virtio），映射不到就 `"Unknown GPU"`。
- 显存：`/sys/class/drm/card*/device/mem_info_vram_total` 的最大值。
- 占用率：先 AMD `/sys/class/drm/card*/device/gpu_busy_percent`；否则若存在 `/dev/nvidiactl`
  则 `nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits`；都没有 →
  `gpu_available = false`（如实显示 N/A，不要编造数字）。

### 4.6 设置（`settings.rs`）

沿用旧文件与格式，**与旧版互兼容**：

- 路径：Windows `%USERPROFILE%\.runningmanager\.env`，Linux `$HOME/.runningmanager/.env`
  （用 `dirs`? 不引入新依赖：Windows 读 `USERPROFILE`，Linux 读 `HOME`，与旧版一致）。
- 解析：逐行 `trim`；空行与 `#` 开头跳过；按第一个 `=` 拆 key/value，两边 `trim`。
- 键：`RM_THEME`（`blue|pink|dark`）、`RM_SIDEBAR_WIDTH`（f32，CSS px）、
  `RM_SORT_COLUMN`（0..6，越界忽略）、`RM_SORT_DIRECTION`（`desc` 为降序，其余升序）。
- 写出：先建目录，文件头写 `# RunningManager settings (generated automatically)`，
  四行 `KEY=VALUE`，`RM_SIDEBAR_WIDTH` 保留 1 位小数。
- **排序列索引必须与旧版表格列序一致**：`0 NAME, 1 PID, 2 STATUS, 3 USER, 4 ADMIN, 5 CPU, 6 MEMORY`。
- 默认值：`blue` / `250.0` / `5` / `desc`。
- 触发保存：切换主题、拖动侧栏分隔条结束、改变排序列或方向（对齐旧版，不做定时写盘）。

### 4.7 Tauri 命令（`lib.rs`）

```rust
#[tauri::command] fn get_snapshot(state: State<AppState>) -> Snapshot
#[tauri::command] fn kill_process(state: State<AppState>, pid: u32) -> Result<(), String>
#[tauri::command] fn bring_to_front(pid: u32) -> Result<(), String>
#[tauri::command] fn open_file_location(path: String) -> Result<(), String>
#[tauri::command] fn get_process_icon(state: State<AppState>, path: String) -> Option<String>
#[tauri::command] fn get_settings() -> Settings
#[tauri::command] fn save_settings(settings: Settings) -> Result<(), String>
```

规则：
- `kill_process`：`pid <= 1` 直接 `Err("refused")`（对齐旧版保护 init）；否则
  `system.process(pid).kill()`，返回 `false` 时 `Err("kill failed")`。
  前端不需要二次确认（对齐旧版）。
- `get_process_icon`：仅 Windows；命中缓存直接返回；否则 `extract_icon` → `png` 编码 32×32 →
  `base64` → `"data:image/png;base64,<...>"`；失败缓存 `None`（避免反复重试）。
- 错误统一用 `String`（Tauri 会自动序列化成 reject 消息）。
- `run()` 里：`tauri::Builder::default().manage(AppState::new()).invoke_handler(tauri::generate_handler![...]).setup(|_| { 预热采样; 启动 GPU 线程; Ok(()) }).run(tauri::generate_context!())`。
- 慢操作（图标提取、`bring_to_front`、`open_file_location`）**不要持有 `monitor` 锁**。

---

## 5. 前端设计（`ui/`）

### 5.1 视觉基调

在旧版三套配色上做「大气简洁」升级：更克制的圆角（卡片 16px、控件 9~10px）、
1px 描边卡片、柔和阴影仅用于浮层（菜单/Toast）、数字统一 `font-variant-numeric: tabular-nums`，
行高 32px，表格斑马纹极淡。

**主题用 CSS 变量**挂在 `<html data-theme="blue|pink|dark">` 上，取值完全沿用旧版调色板：

| 变量 | 浅蓝 blue | 浅粉 pink | 深色 dark |
| --- | --- | --- | --- |
| `--bg` | `#EFF3FA` | `#FBF1F4` | `#0E1117` |
| `--card` | `#FFFFFF` | `#FFFFFF` | `#161A22` |
| `--card-hover` | `#F6F9FF` | `#FFF8FA` | `#1A1F29` |
| `--border` | `#E3E8F1` | `#F1E1E6` | `#242A36` |
| `--border-soft` | `#EDF1F7` | `#F7ECEF` | `#1E242E` |
| `--text` | `#1B2333` | `#2B2024` | `#E7EBF3` |
| `--text-dim` | `#7B8598` | `#93808A` | `#8B95A7` |
| `--accent` | `#3B82F6` | `#E2607F` | `#5B9DFF` |
| `--accent-hover` | `#2E74E8` | `#D45173` | `#6FA9FF` |
| `--accent-active` | `#2463CC` | `#C24467` | `#4A8CF0` |
| `--input-bg` | `#F5F7FB` | `#FDF6F8` | `#1B202A` |
| `--header-bg` | `#F4F7FC` | `#FCF3F6` | `#1A1F28` |
| `--row-alt` | `#F8FAFE` | `#FFF9FA` | `#191E27` |
| `--track` | `#E9EEF6` | `#F3E5E9` | `#262D3A` |

仪表配色（浅色 / 深色）：
CPU `#3B82F6` / `#60A5FA`，内存 `#9333EA` / `#C084FC`，磁盘 `#0D9488` / `#2DD4BF`，
GPU `#EA580C` / `#FB9278`。

状态色（浅色 / 深色用「提亮 38%」的旧版规则，可直接按下列近似值实现）：
running 绿 `#1A9E6B` / 提亮，sleeping 蓝灰 `#6B8CAD`，disk 琥珀 `#D98C21`，
zombie 红 `#CC3D47`，stopped 橙 `#E07A26`，idle 灰 `#8C919E`，notresponding 红 `#D44747`。
CPU 数值着色：≥60 用红、≥25 用琥珀、否则正文色（对齐旧版阈值）。

字体栈：`"Segoe UI Variable Text", "Segoe UI", "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", sans-serif`；
字号沿用旧版比例：正文 16px、标题 21px、说明 12px。

### 5.2 布局（对齐旧版结构）

```
┌──────────────────────────────────────────────────────────────────────────┐
│ [图标] RunningManager                         ●  ●  ●   (三套主题色块)    │  横幅卡片
│        Process & System Monitor                                         │
├───────────────┬──────────────────────────────────────────────────────────┤
│ SYSTEM SUMMARY│  Processes  (N)                                          │
│  ◯ CPU        │  [ 🔍 Search by name, PID, user or status            × ] │  头部卡片
│  ◯ Memory     ├──────────────────────────────────────────────────────────┤
│  ◯ Disk C:    │  NAME | PID | STATUS | USER | ADMIN | CPU | MEMORY       │
│  ◯ GPU        │  ...（虚拟滚动表格）...                                  │  表格卡片
│               │                                                          │
│ RunningManager│  120 processes                    Right-click a row ... │
└───────────────┴──────────────────────────────────────────────────────────┘
```

- 侧栏宽度可拖动（中间分隔条，hover 显示 `col-resize` 光标），范围 clamp：
  最小 `84*1.5 + 2*12 + 10 = 160px`，最大 `min(520, 窗口内容宽 - 650)`；默认 250px。
  拖动中只改 CSS 变量，**松手时**才调 `save_settings`（对齐旧版）。
- 侧栏仪表：内容宽 ≥ `2*(84+24)+12` 时两列，否则一列（对齐旧版断点）。
- 仪表：SVG 环形，直径 84px、线宽 8px、12 点钟起顺时针、圆头端点；中心 `NN%` 或 `N/A`；
  下方居中换行的标签 + 灰色说明（说明用小字号，允许折行，不要省略号）。
  - CPU 说明 = CPU 名称；内存说明 = `已用 / 总量`；磁盘说明 = `已用 of 总量`；
    GPU 说明 = GPU 名称 +（有显存时）`X.X GB VRAM`。
- 字节格式化对齐旧版：`>=1GB` → `x.x GB`，`>=1MB` → `x.x MB`，`>=1KB` → `x.x KB`，否则 `N B`。

### 5.3 表格

- 7 列，列宽：NAME 伸缩（最小 90px），PID 56、STATUS 124、USER 76、ADMIN 56、CPU 64、MEMORY 80。
- **宽度不足时隐藏 USER 与 ADMIN**（对齐旧版）：当表格可用宽 < 固定列合计(456) + 单元格内边距 + 90 时隐藏。
  用 CSS 容器查询或 JS 计算均可。
- 表头：12px 字号、62% 透明度文字、点击切换升/降序、**Shift+点击追加次级排序**（多列排序，
  稳定排序，先按主列再按次列）。排序变化即 `save_settings`。
- 行：左侧 3px accent 竖条表示选中；名称列 = 20px 图标 + 8px 间距 + 名称 +（有窗口时）3px 圆点。
- 单元格对齐：PID 右对齐且用 `--text-dim`；STATUS 居中胶囊（底色 = 状态色 14% 透明度）；
  USER 居中；ADMIN 居中（`Yes` 绿色 / `No` 灰）；CPU 右对齐（`cpu_valid=false` 显示 `-`）；
  MEMORY 右对齐。
- **虚拟滚动**：行高固定 32px，只渲染可视区 ±20 行（上下用占位行撑高度），保证 1000ms 刷新不掉帧。
- **增量更新**：维护 `Map<pid, rowElement>`，每帧只更新变化单元格的文本/类名；仅当 pid 集合、
  过滤或排序变化时重建行顺序。刷新时**不要**打断正在进行的 hover、右键菜单和输入焦点。
- 图标：先查前端缓存 `Map<path, dataUrl>`；缺失且该行可见时批量调 `get_process_icon`
  （每轮最多 50 个，按 path 去重）。Windows 取不到图标时回退徽标。
  徽标算法对齐旧版：`FNV-1a(name) ^ pid` → `hue = hash % 360`，`sat 0.42`、
  `val` 浅色 0.86 / 深色 0.72，圆角 28%；字符取名称里第一个 ASCII 字母数字（转大写），
  否则取第一个 CJK 字符，都没有用 `?`。
- 空状态：居中放大镜图标 + `No matching processes` + 提示
  `Try a different name, PID, user or status.`
- 页脚：搜索为空时 `N processes`，否则 `N of M processes`；右侧 `Right-click a row for actions`。

### 5.4 交互

- **搜索**：输入即过滤（不区分大小写的子串匹配），匹配字段 = 名称、用户名、完整路径、
  状态文案、PID；额外支持 `admin` / `isadmin` / `yes` / `root` 命中管理员进程（对齐旧版）。
  右侧 `×` 清空。占位文案：`Search by name, PID, user or status`。
- **左键单击**行 = 选中；**双击**且 `hasWindow` = 调 `bring_to_front`。
- **右键菜单**（自绘 DOM 菜单，非系统菜单，样式跟主题走）：
  1. `Bring to Front` —— 仅 `hasWindow` 时显示
  2. `Open File Location` —— `fullPath` 为空时禁用置灰
  3. 分隔线
  4. `Kill Process` —— 红色文字，`pid <= 1` 时禁用
  点菜单项后关闭菜单；`Esc` 或点击别处也关闭。
- **主题色块**：横幅右侧三个 15px 圆点（`#3B82F6` / `#E2607F` / `#000000`），当前主题加外圈描边，
  hover 显示 tooltip（`Light Blue` / `Light Pink` / `Dark`），点击切换并立即 `save_settings`。
- 横幅图标用 `icons/app.svg`（`../src-tauri/icons/app.svg` 复制到 `ui/` 或用 `tauri://` 资源，
  推荐复制到 `ui/app.svg` 以满足 CSP `default-src 'self'`）。
- 操作失败用底部居中 Toast 展示后端返回的错误字符串，3 秒自动消失。

### 5.5 轮询与性能

```js
let inFlight = false;
setInterval(async () => {
  if (inFlight) return;           // 防止堆积
  inFlight = true;
  try { const snap = await invoke('get_snapshot'); render(snap); }
  catch (e) { /* 保持上一帧，仅在控制台记录 */ }
  finally { inFlight = false; }
}, 1000);
```

---

## 6. 验收清单

功能（Windows 上必须逐项实测）：
1. 进程列表正确显示 PID / 名称 / 状态 / 用户 / 管理员 / CPU / 内存，CPU 有数值（非全 0）。
2. 侧栏 CPU / 内存 / 磁盘 / GPU 仪表有值；GPU 无数据时显示 `N/A`。
3. 点击表头排序、Shift+点击多列排序正确；重启后排序方式保持。
4. 搜索（名称 / PID / 用户 / 状态 / `admin`）过滤正确；`×` 清空。
5. 右键菜单三项可用性正确；结束进程生效；打开文件位置打开资源管理器并选中文件。
6. 双击有窗口的进程能把它提到前台。
7. 主题三套切换正常，重启后保持；侧栏拖动改变宽度，重启后保持。
8. `~/.runningmanager/.env` 被正确写出，且**旧版能读懂**（键名、列索引一致）。
9. 窗口缩放到较窄时 USER/ADMIN 列自动隐藏，名称列不被挤没。

构建：
- Windows：`npm i` → `npm run tauri dev` 可运行；`npm run tauri build` 产出可执行文件。
- Linux：需要 `libwebkit2gtk-4.1-dev`、`build-essential`、`pkg-config`、`libssl-dev`、
  `librsvg2-dev`（Tauri 2 的常规依赖）。**Linux 分支无法在 Windows 上验证**——
  若本机没有 `x86_64-unknown-linux-gnu` 目标，至少要 `cargo check` 通过 Windows 侧，
  并在 Linux 上补一次实机编译运行；未验证的部分必须在交付说明里如实标注。

---

## 7. 已知的坑（务必遵守）

1. **不要每次请求都 `System::new_all()`**——CPU 差值会永远为 0。`System`/`Disks`/`Users` 只建一次。
2. **启动预热**：先 refresh 一次，`sleep(250ms)`，再 refresh 一次，否则首屏 CPU 全 0。
3. **sysinfo 不要升级到 0.40**（需要 rustc 1.95，本机 1.92）。
4. `refresh_processes(All, true)` 会剔除已退出进程；`Disks::refresh(false)` 才不会让磁盘列表抖动。
5. Windows 的 `Uid` 是 SID，**不能**用「等于 0」判断 root；管理员判定必须走令牌提升。
6. `get_snapshot` 里**不要**执行外部进程（`nvidia-smi` 等），一律走后台线程缓存。
7. 图标提取/`bring_to_front`/`open_file_location` 期间**不要**持有 `monitor` 互斥锁。
8. Linux 下 `exe()` 可能带 `" (deleted)"` 后缀，展示名要去掉。
9. 前端刷新**不能**打断 hover、右键菜单和搜索框焦点——所以必须增量更新而不是整表重建。
10. CSP 已限定 `default-src 'self'`，图标走 `data:` URL（已在 `img-src` 放行）；
    不要引入任何 CDN 资源。
11. 排序列索引 `0..6` 的含义必须与旧版一致，否则 `.env` 在新旧版本间会错乱。
12. 侧栏宽度以 CSS px 存储（旧版是「逻辑像素/缩放」），两者在 100% 缩放下等价。

---

## 8. 交付物

- `tauri/` 下完整可编译运行的工程（后端 + 前端）。
- `tauri/README.md`：新版构建、运行、平台差异说明。
- 根 `README.md` / `README.zh-CN.md` 追加一段：说明 `tauri/` 是 Rust + Tauri 的新实现，
  旧 C++ 实现保留作参考。
- 不要删除旧的 `src/`、`CMakeLists.txt`、`debian/`、`.github/workflows/release.yml`
  （CI 是否改为构建 Tauri 版本由维护者另行决定）。
