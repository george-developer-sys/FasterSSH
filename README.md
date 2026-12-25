# FasterSSH

纯 Rust 编写的 Windows SSH 客户端：界面与交互对标开源终端 [Tabby](https://github.com/Eugeny/tabby)，运行时只有一个 exe。

- 首帧约 **200 ms**
- 按键到远端回显约 **1.5 ms**
- 空闲内存约 **120 MB**

之所以不用 Electron：Tabby 的功能够用，但常驻几百 MB 内存、启动要几秒。这个项目用
`russh`（SSH 协议）+ `vte`（终端仿真）+ `egui/eframe`（渲染）把同样的交互重做了一遍，
换来原生级的启动速度和延迟。

## 功能

**终端**
- VT100/xterm 转义序列：SGR 256 色与真彩、DECSCUSR 光标形状、括号粘贴、SGR 鼠标上报、OSC 52 剪贴板、OSC 7 目录上报
- 本机终端：ConPTY 直连 PowerShell 7 / Windows PowerShell / cmd / Git Bash，与 SSH 会话共用同一套渲染与分屏
- 回滚缓冲区、搜索（区分大小写 / 全词 / 正则）、链接 Ctrl+点击
- 一个标签内任意分屏（左右 / 上下），面板可最大化、可拖拽分隔条调比例
- 标签可拖出成独立窗口，再收回主窗口

**会话管理**
- 配置文件分组树、折叠、收藏、模板、标签颜色
- 快速连接：直接粘 `ssh user@host -p 2222` 这种写法
- 跳板机、ProxyCommand、SOCKS5 / HTTP 代理、端口转发（OpenSSH 写法）
- 登录脚本（匹配输出后自动输入）、算法偏好、连接时序可调
- 口令与私钥口令用 Windows DPAPI 加密保存，只有当前 Windows 账户能解密

**界面**
- 无边框窗口：侧栏开关、会话标签、工具键与最小化 / 最大化 / 关闭同处一行，自己接管拖动、双击最大化与八方向缩放
- 108 套内置配色主题（One / Dracula / Nord / Catppuccin / Tokyo Night / GitHub / Gruvbox / Solarized / Rosé Pine / Kanagawa / Everforest …）+ 自定义主题
- 界面所有颜色由主题的强调色派生，四种配色风格：鲜艳 / 沉浸 / 柔和 / 单色
- 明暗两侧同等打磨，支持"浅色外壳 + 深色终端"混搭
- 设计语言移植自 [prism_ui](https://github.com/chen08209/prism_ui)，见下文

## 下载

预编译二进制挂在 [Releases](https://github.com/george-developer-sys/FasterSSH/releases)：

- **便携版**：解压后双击 `FasterSSH.exe`，免安装、不写注册表，整个文件夹可以拷到 U 盘直接用
- **安装版**：双击 `FasterSSH-0.1.0-win-x64-Setup.exe`（或 `.msi`）。向导会让你选安装目录、
  勾选是否创建开始菜单快捷方式（默认建）与桌面快捷方式（默认不建），点「安装」才请求管理员
  权限并显示进度条，装完可选择直接运行。卸载走系统设置的应用列表

## 配置位置

| | |
| --- | --- |
| 配置文件 | `%APPDATA%\FasterSSH\config.toml` |
| 备份 | `%APPDATA%\FasterSSH\config.toml.bak`（每次覆盖写入前自动留一份） |
| 日志 | `%APPDATA%\FasterSSH\fasterssh.log` |

想把整套配置带走，把那个文件夹一起拷走即可——这就是"便携"的全部含义。

> 早期版本叫 `glass-ssh`。第一次启动时如果 `%APPDATA%\FasterSSH` 不存在而
> `%APPDATA%\glass-ssh` 存在，旧配置会被整体复制过来，已有会话不会丢。

## 命令行

```
FasterSSH.exe                 正常启动
FasterSSH.exe --new           启动并直接打开"新建会话"
FasterSSH.exe --settings      启动并直接打开"设置"
FasterSSH.exe --theme <名>    用指定主题启动，例如 one-dark-pro
```

## 从源码构建

```sh
cd source
cargo build --release     # 产物 target/release/FasterSSH.exe
cargo test                # 314 个测试
```

需要 Rust 1.89+ 和 Windows 上的 MSVC 工具链（Visual Studio Build Tools 的「使用 C++ 的桌面开发」）。

**Git Bash 下的一个坑**：必须把 MSVC 的 `link.exe` 目录放到 PATH 最前面，否则 Git 自带的
`/usr/bin/link`（GNU 文档链接工具）会顶掉真正的链接器，报一堆看不懂的错：

```sh
# 版本号目录按你机器上实际的来
export PATH="/c/Program Files (x86)/Microsoft Visual Studio/2022/BuildTools/VC/Tools/MSVC/<版本>/bin/Hostx64/x64:$PATH"
```

打包成 msi / Setup.exe 的方式见 `installer/README.md`。

## 目录结构

| 路径 | 内容 |
| --- | --- |
| `source/src/main.rs` | 入口、窗口参数、命令行解析 |
| `source/src/app.rs` | 应用状态机：标签、分屏、浮层、自动保存 |
| `source/src/ssh.rs` | russh 封装：连接、认证、跳板、转发、事件回传 |
| `source/src/term/` | 终端仿真（`vt.rs` / `grid.rs` / `input.rs` / `view.rs` / `search.rs`） |
| `source/src/prism.rs` | 设计 token：色彩引擎、表面层级、圆角 / 字号 / 度量刻度、玻璃配方 |
| `source/src/theme.rs` | 由主题强调色派生整套界面配色 |
| `source/src/chrome.rs` | 控件绘制层（面板、按钮、列表行、标签、分段控件） |
| `source/src/ui.rs` | 各面板与浮层 |
| `source/src/settings.rs` | 设置九页 |
| `source/src/config.rs` | 配置模型、TOML 读写、分组继承、快速连接解析、DPAPI 口令 |
| `source/src/tests_*.rs` | 单元与无头 UI 测试 |
| `installer/` | WiX 源文件与 Setup 启动器 |

## 关于界面设计

界面不是随手画的，而是把 Flutter 库 [prism_ui](https://github.com/chen08209/prism_ui)（GPL-3.0）的
**设计规格**移植成了 Rust：LCh 色彩引擎与四级表面层级、iOS Dynamic Type 字号表、
圆角与度量刻度、玻璃层的染色与受光描边。

没有复制它的任何一行 Dart 代码——全部按规则用 Rust 重写，因此本仓库按 MIT 发布不受 GPL 传染。
但设计上的功劳属于 prism_ui，值得去看一眼原版。

一个诚实的取舍：egui 的 glow 后端拿不到背景纹理，做不了真正的背景模糊与折射。
所以这里的"玻璃"是用高 alpha 染色 + 受光描边 + 宽柔投影等效出来的，观感接近，但不是真玻璃。

## 关于本机终端

ConPTY 这一层直接用 [portable-pty](https://github.com/wez/wezterm)（MIT，wezterm 的 pty 组件），
没有自己写 `CreatePseudoConsole`——伪终端的句柄继承与 EOF 语义是出了名的容易写错。
shell 探测的候选路径、以及几条踩坑经验取自 [atlas-terminal](https://github.com/akrram0/atlas-terminal)（MIT）：

- 绝不为 Git Bash 回退到 PATH 里的裸 `bash.exe`——那会命中 WindowsApps 的 WSL 转发器，在 ConPTY 下直接退出
- GUI 进程继承的 PATH 是登录时的快照，所以探测与子进程环境都现读注册表的系统段 + 用户段
- 中文 Windows 默认 GBK，PowerShell 要带 `[Console]::OutputEncoding=UTF8` 引导、cmd 要 `chcp 65001`，
  否则 `dir` / `Get-ChildItem` 的中文全是乱码
- 新标签的起始目录是用户主目录，不是程序自己的安装目录

## 关于主题与配色来源

内置主题表里有 64 套取自 Termius 10.4.1 离线包 `ui-process` 资源中的 `colorSchemesArray`
（每套含 16 色 ANSI 板、背景/前景/光标/选区色，以及 `app.terminalUIColor` 强调色——
本项目的整套界面角色色就是从这个强调色派生出来的，见上文 prism_ui 一节）。

需要说清楚的是：这批取色里，Dracula / Nord / Solarized / Tokyo Night / Catppuccin /
Gruvbox / Rosé Pine / Kanagawa / Everforest / Monokai / Material / Ayu / Cobalt2 /
Night Owl / Flexoki / Homebrew / Pro / Red Sands 等本来就是第三方开源配色集，
Termius 只是收录方；剩下的是 Termius 自己的命名与取色，而 Termius 是商业闭源产品。
如果你要把这份代码再分发，请自行判断这部分是否保留。

## 测试覆盖到什么程度

- `cargo test`：**314 passed / 0 failed**，release 构建 0 警告
- `tests_audit.rs`：在 8 组「窗口尺寸 × UI 字号(14~24) × 侧栏宽度 × 明暗模式」组合下，
  逐个面板断言控件完整落在容器内、整行输入框两端对齐、文字没有画到自己的裁剪区外。
  这一层专门用来堵「换个字号就溢出 / 对不齐」那类问题。
- `tests_flow.rs`：对着本机启动的真实 SSH 服务器跑日常流程——连接、认证、拆栏、
  端口转发、跳板、复用连接、拖出窗口。
- `tests_local.rs`：对着本机真的起 ConPTY——跑命令、敲键入、解中文、拿退出码、
  关标签后线程收工，以及 PowerShell 启动参数不报 ParserError。
- `tests_drag.rs`：侧栏宽度调节的回归（拖拽跟手、双向、钳位、静置不回弹、两个胶囊输入框同规格）。

已知限制：合成鼠标 / 滚轮事件在某些 Windows 配置上不能稳定送达应用窗口，
所以像素级的交互验证要靠上面这些无头测试驱动 `RawInput`，而不是截图。

## 贡献

Issue 和 PR 都欢迎。改界面相关代码时请一并跑 `cargo test`，
其中 `tests_audit.rs` 那一层是防回归的关键，别让它变绿得毫无意义。

## 许可

MIT，见 [LICENSE](LICENSE)。
