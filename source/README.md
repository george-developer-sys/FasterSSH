# 源码说明

FasterSSH 是一个单可执行文件的 Windows SSH 客户端：eframe/egui 0.38（glow 后端）画界面，
russh 0.66 走 SSH 协议，vte 0.15 做终端仿真。源码 99.7% 是 Rust，没有 JS/C/Lua，
Win32 部分是手写的 `extern "system"` 声明。

## 构建

```sh
# Git Bash 下必须先把 MSVC 的链接器目录放到 PATH 最前面，
# 不然 Git 自带的 /usr/bin/link 会顶掉真正的 link.exe（报 “missing operand”）
export PATH="/c/Program Files (x86)/Microsoft Visual Studio/<年份>/BuildTools/VC/Tools/MSVC/<版本>/bin/Hostx64/x64:$PATH"

cargo build --release          # target/release/FasterSSH.exe，约 2~4 分钟
cargo test                     # 270 个测试，约 30 秒
```

重新构建前先 `taskkill //F //IM FasterSSH.exe`：正在运行的实例会锁住 exe，
cargo 会报 “failed to remove file … 拒绝访问 (os error 5)”，甚至报一个假的 Finished。

## 模块

| 文件 | 职责 |
| --- | --- |
| `main.rs` | 命令行参数、日志文件、eframe 启动选项，声明所有 `tests_*` 模块 |
| `app.rs` | 状态根：标签页 / 分屏 / 覆盖层 / 提示，`pre_frame()` 是每帧入口（同步字体→轮询 SSH 事件→热重载配置），`poll()` 排空 SSH 事件 |
| `ui.rs` | 布局：标签栏、侧栏、中央终端、各种对话框与面板 |
| `settings.rs` | 设置窗口九页（外观/主题/字体/终端/连接/配置文件/配置原文/热键/关于） |
| `config.rs` | 配置模型与 TOML 读写、分组继承、快速连接语法解析、DPAPI 口令存储、版本迁移 |
| `ssh.rs` | 独立线程 + current-thread Tokio：认证顺序、跳板机、ProxyCommand、SOCKS5/HTTP 出站代理、-L/-R/-D 转发、x11/agent 转发、连接复用 |
| `term/` | 终端：`grid.rs` 网格与回滚缓冲、`vt.rs` vte 转义序列、`input.rs` 键鼠编码、`view.rs` 交互、`search.rs` 正则搜索 |
| `split.rs` | Tabby 的 `SplitContainer` 移植：方向 / 比例 / 归一化 / 等分 / 相邻面板导航 |
| `hotkeys.rs` | Tabby 的热键表移植：加速键命名、多键序列匹配、用户覆盖 |
| `theme.rs` `fonts.rs` `chrome.rs` `win.rs` | 44 套配色、字体引擎与图标层、不透明拟物绘制套件、DWM/DPAPI/通知等 Win32 调用 |

## 测试

- `tests_audit.rs` —— UI 审计。在 8 组 “窗口尺寸 × UI 字号(14~24) × 侧栏宽度 × 明暗模式”
  组合下，断言每个面板里的控件完整落在容器内、整行输入框两端对齐、
  文字没有画到自己的裁剪区之外。改布局先看它红没红。
- `tests_ui.rs` —— 无头 UI 框架：`step/step_size`（必须走 `pre_frame`，绕过它就测不到真东西）、
  `click_at`、`key`、`type_text`、`scroll_area`，以及 `form_point()`（按 App 上记录的矩形定位控件，
  取代逐像素扫描）。
- `tests_flow.rs` —— 对着本机启动的真实 russh 测试服务器跑日常流程。
- `tests_ssh.rs` `tests_term.rs` `tests_config.rs` `tests_split*.rs` `tests_hotkeys.rs`
  `tests_groups.rs` `tests_startpage.rs` `tests_detach.rs` `tests_layout.rs` `tests_perf.rs` 等
  分别覆盖协议、VT 仿真、配置、分屏、热键、分组、起始页、拖出窗口、布局、性能。

审计用的矩形数据都挂在 `App` 的 “测试缝” 字段上（`form_fields`、`foot_rects`、
`icon_cell_rects`、`menu_item_rects`、`pane_rects` 等）。生产代码从不读它们，
但每帧都会重建，所以不会拿到上一帧的旧值。

## 排查布局问题

设 `FASTERSSH_LAYOUT_LOG=1` 再启动，侧栏与底部区的实际矩形会写进
`%APPDATA%\FasterSSH\fasterssh.log`，用来确认控件有没有画到容器外。

## 有意不做的部分

插件系统、webgl/sixel/连字/copyAsHTML、serial/telnet/本地 shell 配置文件、
SFTP 与 WinSCP 面板、遥测与自动更新、托盘/Dock、整配置库加密、configSync、语言包。
