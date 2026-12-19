# RunningManager — Rust + Tauri 版

跨平台进程管理器 / 任务管理器。后端 Rust（`sysinfo` 采集），前端原生 HTML/CSS/JS，
一套代码同时产出 Windows 与 Linux 应用，取代原来分别为 Win32+D3D11 和 SDL2+OpenGL
各写一套入口的做法。

仓库根目录下的 `src/`、`CMakeLists.txt`、`debian/` 是旧的 Dear ImGui (C++) 实现，
保留作为参考；本目录是新的 Tauri 实现。

## 功能

- 实时进程列表：名称（含图标）、PID、状态、用户、管理员、CPU、内存
- 表头点击排序，Shift + 点击追加次级排序（多列稳定排序）
- 搜索：进程名 / PID / 用户 / 完整路径 / 状态，以及 `admin`、`root` 等关键字
- 右键菜单：窗口置前、打开文件位置、结束进程；双击有窗口的进程直接置前
- 系统概览环形仪表：CPU、内存、各磁盘、GPU（名称、显存、占用；不可用时如实显示 N/A）
- 浅蓝 / 浅粉 / 深色三套主题；左侧栏可拖动，宽度足够时仪表自动变两列
- 设置写入 `~/.runningmanager/.env`，与 C++ 版共用同一份配置文件
- 万级进程列表下保持流畅：虚拟滚动 + 增量刷新，1 秒轮询不打断 hover 与输入

## 环境要求

Rust（stable）与 Node.js。

- Windows：WebView2 运行时（Win11 自带；Win10 需安装 Evergreen Runtime）
- Linux（Debian / Ubuntu）：

  ```bash
  sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
  ```

  Wayland 会话下若无法连接 X11，「窗口置前」会退回调用 `xdotool`（需系统已安装）。

## 开发 / 构建

```bash
cd tauri
npm install
npm run dev      # 开发运行
npm run build    # 产出安装包 / 可执行文件
```

构建产物位于 `src-tauri/target/release/` 与 `src-tauri/target/release/bundle/`。

## 目录结构

```
src-tauri/
  src/
    lib.rs          Tauri 入口与 IPC 命令
    model.rs        传给前端的 DTO
    monitor.rs      sysinfo 采样（进程 / CPU / 内存 / 磁盘）
    gpu.rs          GPU 名称、显存与占用（独立线程，不阻塞快照）
    settings.rs     ~/.runningmanager/.env 读写
    platform/       窗口探测、置前、打开文件位置、图标、管理员判定
  tauri.conf.json
ui/
  index.html        界面结构
  styles.css        三套主题与布局
  app.js            轮询、排序、搜索、虚拟滚动、右键菜单
```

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
| 打开文件位置 | `explorer /select,` | `xdg-open` |
| 未响应检测 | `IsHungAppWindow` | 不支持（内核线程已过滤） |

## 设置文件

```ini
# RunningManager settings (generated automatically)
RM_THEME=blue           # blue | pink | dark
RM_SIDEBAR_WIDTH=250.0  # CSS 像素
RM_SORT_COLUMN=5        # 0 NAME 1 PID 2 STATUS 3 USER 4 ADMIN 5 CPU 6 MEMORY
RM_SORT_DIRECTION=desc  # asc | desc
```

删除该文件即恢复默认（浅蓝主题、250px 侧栏、CPU 降序）。

## 许可证

见上级目录 [LICENSE](../LICENSE)。
