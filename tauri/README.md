# RunningManager — Rust + Tauri 版

跨平台进程管理器 / 任务管理器。后端 Rust（`sysinfo` 采集），前端原生 HTML/CSS/JS，
一套代码同时产出 Windows 与 Linux 应用，取代原来分别为 Win32+D3D11 和 SDL2+OpenGL
各写一套入口的做法。

这是 GitHub Release 工作流构建和发布的版本。仓库根目录下的 `src/`、`CMakeLists.txt`、
`debian/` 是旧的 Dear ImGui (C++) 实现，保留作为参考。

## 功能

- 实时进程列表：名称（含图标）、PID、状态、用户、管理员、CPU、内存
- 表头点击排序，Shift + 点击追加次级排序（多列稳定排序）
- 搜索：进程名 / PID / 用户 / 完整路径 / 状态，以及 `admin`、`root` 等关键字
- 右键菜单：窗口置前、打开文件位置、结束进程；双击有窗口的进程直接置前
- 系统概览环形仪表：CPU、内存、各磁盘、GPU（名称、显存、占用；不可用时如实显示 N/A）。
  环内显示标题与百分比，设备名称、内存/磁盘用量等详细信息在悬停提示中
- 浅蓝 / 浅粉 / 深色三套主题；紧凑侧栏（112px），自定义标题栏带最小化 / 最大化 / 关闭按钮
- 启动时窗口居中放到第二块显示器（只有一块显示器时居中放到主屏），并始终保持置顶
  （与旧版 C++ 实现一致，见 `src/main.cpp` 与 `src/main_linux.cpp`）
- 设置写入 `~/.runningmanager/.env`，与 C++ 版共用同一份配置文件
- 万级进程列表下保持流畅：虚拟滚动 + 行节点复用（每秒刷新只更新可见行内容，不重建行元素，
  因此 hover、点击、双击和右键菜单不会被轮询打断）

## 环境要求

Rust（stable）与 Node.js（20+，CI 使用 22）。

- Windows：WebView2 运行时（Win11 自带；Win10 需安装 Evergreen Runtime）。
  从源码构建还需要 Visual Studio Build Tools 的「使用 C++ 的桌面开发」工作负载（MSVC 与 Windows SDK）。
- Linux（Debian / Ubuntu 22.04+）：

  ```bash
  sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev patchelf
  ```

  AppImage 打包另外需要 `libfuse2`（Ubuntu 24.04 上包名为 `libfuse2t64`）。
  Wayland 会话下若无法连接 X11，「窗口置前」会退回调用 `xdotool`（需系统已安装）。

## 开发 / 构建

```bash
cd tauri
npm ci
npm run dev      # 开发运行
npm run build    # 构建当前平台的全部默认安装包
```

也可以只构建指定的安装包：

```bash
npm run build -- --bundles nsis            # Windows: NSIS 安装程序
npm run build -- --bundles deb,appimage    # Linux: .deb 与 AppImage
```

构建产物位于 `src-tauri/target/release/`（可执行文件为 `runningmanager.exe` /
`runningmanager`）以及 `src-tauri/target/release/bundle/`（安装包）。

Rust 后端单元测试：

```bash
cd tauri/src-tauri
cargo test --locked
```

## 目录结构

```
src-tauri/
  src/
    lib.rs          Tauri 入口、IPC 命令
    state.rs        AppState（Monitor、图标缓存、GPU 采样）
    model.rs        传给前端的 DTO
    monitor.rs      sysinfo 采样（进程 / CPU / 内存 / 磁盘）
    gpu.rs          GPU 名称、显存与占用（独立线程，不阻塞快照）
    settings.rs     ~/.runningmanager/.env 读写
    platform/       窗口探测、置前、打开文件位置、图标、管理员判定
    window.rs       启动时的窗口放置（副屏居中）与置顶
  tauri.conf.json
ui/
  index.html        界面结构
  styles.css        三套主题与布局
  app.js            轮询、排序、搜索、虚拟滚动、右键菜单
```

`gen/`（Tauri 生成的权限 schema）与 `target/` 是构建产物，不纳入版本管理。

## IPC 命令

| 命令 | 说明 |
| --- | --- |
| `get_snapshot` | 一次返回系统信息与完整进程列表 |
| `kill_process` | 结束进程（PID ≤ 1 拒绝） |
| `bring_to_front` | 激活该进程的主窗口 |
| `open_file_location` | 在文件管理器中打开并选中可执行文件 |
| `get_process_icon` | 返回 exe 图标的 PNG data URL（Linux 返回 null） |
| `get_settings` / `save_settings` | 读写用户设置 |

## 平台差异

| 功能 | Windows | Linux |
| --- | --- | --- |
| 进程 / CPU / 内存 / 磁盘 | sysinfo（Toolhelp32 + PSAPI） | sysinfo（/proc） |
| GPU 名称、显存 | DXGI | nvidia-smi / /sys/class/drm |
| GPU 占用 | PDH `GPU Engine` 计数器 | AMD `gpu_busy_percent` / `nvidia-smi` |
| 进程图标 | Shell 图标提取 | 彩色首字母徽标 |
| 管理员 | 令牌提升状态 | 有效 UID 为 0 |
| 窗口置前 | `SetForegroundWindow` | EWMH `_NET_ACTIVE_WINDOW`，回退 `xdotool` |
| 启动位置 | 副屏居中，单屏时主屏居中 | 同左（由 X11 / Wayland 合成器决定） |
| 窗口置顶 | `WS_EX_TOPMOST` | EWMH `_NET_WM_STATE_ABOVE` |
| 打开文件位置 | `explorer /select,` | `xdg-open` 打开所在目录 |
| 未响应检测 | `IsHungAppWindow` | 不支持（内核线程已过滤） |

## 设置文件

```ini
# RunningManager settings (generated automatically)
RM_THEME=blue
RM_SIDEBAR_WIDTH=112.0
RM_SORT_COLUMN=5
RM_SORT_DIRECTION=desc
```

- 路径：Windows `%USERPROFILE%\.runningmanager\.env`，Linux `$HOME/.runningmanager/.env`
- `RM_THEME`：`blue` | `pink` | `dark`
- `RM_SIDEBAR_WIDTH`：Tauri 界面使用固定 112px 紧凑侧栏，但会读取旧版写入的值并在保存时原样保留，
  避免新旧版本互相覆盖用户设置
- `RM_SORT_COLUMN`：`0 NAME 1 PID 2 STATUS 3 USER 4 ADMIN 5 CPU 6 MEMORY`（与旧版列索引一致）
- `RM_SORT_DIRECTION`：`asc` | `desc`

删除该文件即恢复默认（浅蓝主题、CPU 降序）。

## 验证与发布

本地已完成的验证：

- Windows x64（MSVC，Rust 1.100.0，Node 26.13.1）：`cargo test --locked` 4 项通过；
  `npm run build -- --bundles nsis` 产出安装程序；实际启动应用验证界面与进程数据。
- Linux x64（Ubuntu 24.04，WSL2 + WSLg，Rust 1.100.1，Node 22.20.0）：
  `cargo test --locked` 4 项通过；`npm run build -- --bundles deb,appimage` 产出
  `.deb` 与 AppImage；实际启动应用验证界面与进程数据。

GitHub Actions（`.github/workflows/release.yml`）在推送到 `main` 时：

1. 从 `tauri.conf.json` 解析版本并校验 `package.json`、`Cargo.toml` 一致，生成
   `v<version>-<sha>` 标签；标签对应的 Release 已存在时跳过构建；
2. 在 `windows-latest`（x64）与 `windows-11-arm`（arm64）上运行 Rust 测试，构建
   NSIS 安装程序与便携 zip；
3. 在 `ubuntu-22.04`（x64）与 `ubuntu-22.04-arm`（arm64）上安装 Tauri 依赖，运行
   Rust 测试，构建 `.deb` 与 AppImage，并校验产物；
4. 发布 GitHub Release 并上传上述全部产物。

当前发布工作流覆盖 Windows 与 Linux 的 x64、arm64。arm64 使用 GitHub 托管的
ARM64 运行器原生构建（Windows arm64 仅提供 NSIS 安装程序与便携 zip，不构建 MSI），
尚未在本地 ARM64 设备上单独验证。

## 许可证

见上级目录 [LICENSE](../LICENSE)。
