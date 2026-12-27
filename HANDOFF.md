# FasterSSH 交接文档

> 面向接手的 Agent。写于 2026-12-25，对应 `master` = `42cb2ec`（已推送到
> https://github.com/george-developer-sys/FasterSSH ，public / MIT）。
> 文中所有数字、路径、行号都在本机实测过；未验证的地方会明确写「未验证」。

---

## 1. 这是什么

纯 Rust 的 Windows SSH 客户端 + 本机终端。界面照 Tabby 的交互模型做，视觉语言移植自
prism_ui（Flutter 库，只移植设计规格，不引依赖）。刻意不用 Electron：目标是不安装、
双击即用、内存占用远低于 Tabby（glow 后端启动约 0.2–0.3s，常驻约 120MB）。

- 源码：`source/src/`，**29,533 行 Rust**（含测试）
- 测试：`cargo test` → **314 passed / 0 failed**
- 质量线（用户明确要求，不能降）：`cargo test` 全绿 **且** `cargo build --release` **0 警告**
- 依赖：eframe/egui 0.38（glow）、russh 0.66、vte 0.15、tokio、portable-pty 0.8.1、
  serde/toml、arboard、fontdb、dirs、log/env_logger、regex、bytes、base64、unicode-width

## 2. 模块地图

| 文件 | 职责 |
|---|---|
| `prism.rs` | 设计 token 层：CIE Lab/LCh 色彩引擎、`TonalPalette`、`Scheme::seeded`、`SurfaceLevel`、圆角/度量刻度、状态层、`Glass` 配方。**纯数据，不绘制** |
| `theme.rs` | `ThemeSpec`（108 套内置主题）→ `Palette`（界面角色色 + 终端调色板）→ 写 `egui::Style`。`ChromeTuning{corner,style,glass,animation}` 是设置到渲染层的桥梁 |
| `chrome.rs` | 所有控件绘制：`button`/`nav_item`/`segmented`/`tab_item`/`icon_button`/`win_button`、`field_frame`/`field_h`/`pill_frame`、`focus_ring`、`plate` |
| `app.rs` | 状态机：Tab/连接/分屏/拖窗/热键/配置读写/启动逻辑。`AppCmd` 是命令枚举 |
| `ui.rs` | 绘制层：`root()` → 面板 → 浮层。含标题栏、侧栏、起始区、设置面板挂载点 |
| `settings.rs` | 设置九页（外观/主题/字体/终端/连接/配置文件/配置原文/热键/关于） |
| `config.rs` | 所有设置结构 + `Session` + `AppConfig` + **`migrate()` 配置版本迁移链** |
| `ssh.rs` | russh 封装：`ConnectParams`/`SshEvent`/`SshControl`/`EventReceiver`、跳板、隧道、known_hosts |
| `term/` | `mod.rs`(Term) + `vt.rs`(vte 桥) + `grid.rs`(网格/选区/回滚) + `view.rs`(绘制+输入) + `search/` |
| `shells.rs` | 本机 shell 探测（PowerShell 7 / Windows PowerShell / cmd / Git Bash）、UTF-8 引导参数、注册表 PATH 现读 |
| `local.rs` | ConPTY 桥：`portable-pty` → 产出与 SSH 同型的 `(SshControl, EventReceiver)` |
| `split.rs` | 分屏树（`Container`/`Item`/比例） |
| `hotkeys.rs` | `DEFAULTS` 动作表 + 多键序列匹配 |
| `win.rs` | 裸 Win32 FFI：DWM 标题栏配色、DPAPI、通知、蜂鸣 |
| `build.rs` | 用 Windows SDK 的 `rc.exe` 把 `.ico` + 版本信息编成 `.res` 交给 link.exe |

## 3. 交付物与打包

```
portable/FasterSSH/FasterSSH.exe        11,998,720   便携版，双击即用
FasterSSH-0.1.0-portable-win-x64.zip     5,388,033   便携版压缩包
installer/FasterSSH-0.1.0-win-x64.msi    4,284,416   WiX v5 每机器安装
installer/FasterSSH-0.1.0-win-x64-Setup.exe 4,520,960 内嵌 MSI 的向导启动器
```

**打包顺序不能错**（`launcher` 用 `include_bytes!` 嵌 MSI，先建 Setup 再建 MSI 会嵌进旧包）：

```sh
export PATH="/c/Program Files (x86)/Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.51.36231/bin/Hostx64/x64:$PATH"
(cd source && cargo build --release)
cp source/target/release/FasterSSH.exe portable/FasterSSH/FasterSSH.exe
# zip → MSI → Setup
(cd installer && export PATH="/c/Program Files/dotnet:$PATH" && dotnet wix build product.wxs -o FasterSSH-0.1.0-win-x64.msi --nologo)
(cd installer/launcher && cargo build --release && cp target/release/fasterssh-setup.exe ../FasterSSH-0.1.0-win-x64-Setup.exe)
```

**收口验证（每次都做）**：

```sh
./installer/FasterSSH-0.1.0-win-x64-Setup.exe --extract-only "D:\\abs\\path\\_v.msi"
msiexec /a installer/FasterSSH-0.1.0-win-x64.msi /qn TARGETDIR=D:\\abs\\_vfy
sha256sum portable/.../FasterSSH.exe _vfy/PFiles64/FasterSSH/FasterSSH.exe \
          installer/*.msi _v.msi      # 两两必须相等
```

`--extract-only` 的目标**必须给 Windows 绝对路径**，传 `/tmp/...` 会静默写到别处导致误判 MISMATCH。

## 4. 环境硬事实

- **Git Bash 里必须把 MSVC 的 `link.exe` 目录放 PATH 最前**，否则 Git 自带的 `/usr/bin/link` 顶掉它，链接失败。
- `cargo test` 会重新链接 `target/debug/.../FasterSSH-*.exe`；有残留测试进程占着该文件 → `LNK1104 拒绝访问`。先 `Get-Process FasterSSH | Stop-Process -Force`。
- **不要用 `cargo test | grep | head`**：head 提前退出会把 cargo 打成僵尸并锁住 exe，下次构建失败。改成 `cargo test > /tmp/x.log 2>&1` 再 grep 文件。
- 本机 DPI 150%（144）。PowerShell 默认被 DPI 虚拟化骗：`GetWindowRect` 会返回除以 1.5 的假值。
- **合成鼠标/键盘事件送不进这个应用窗口**，所以真机交互验证做不了，只能靠无头测试驱动 `RawInput` + 截图看静态结果。
- `rc.exe` 不在 VS BuildTools 下，在 `E:\Windows Kits\10\bin\10.0.28000.0\x64\`（`build.rs` 会自己找几个候选根目录）。
- crates.io 可达（portable-pty 就是现拉的）；但 WiX 的 `WixToolset.UI.wixext` 离线装不上，所以 Setup.exe 是自研 launcher 而不是 Burn bundle。

## 5. 配置与数据位置

```
%APPDATA%\FasterSSH\config.toml        真实用户数据，不是可丢弃的测试状态
%APPDATA%\FasterSSH\config.toml.bak    每次覆盖写前自动留一份
%APPDATA%\FasterSSH\known_hosts
%APPDATA%\FasterSSH\fasterssh.log
```

`CONFIG_VERSION = 5`。迁移链在 `config.rs::migrate(doc) -> bool`，必须**幂等**
（`tests_config::migration_is_idempotent_and_keeps_unknown_future_fields` 盯着）。

### 血泪教训：曾经真的删过用户数据

`AppConfig::load()` 解析失败时原本静默回退 `AppConfig::default()`（空会话列表），
随后任何 `mark_dirty()` + 自动保存就把用户配置整体覆盖。**我在测试期间冲掉了用户一条
真实会话**，从 `%APPDATA%\glass-ssh\config.toml`（迁移源）取回 `[[sessions]]` 块、
用 `tomllib` 校验后合并才恢复。

已修：解析失败时禁止 `autosave`/`save` 落盘；覆盖写前留 `.bak`。
**任何会写配置的验证动作，先备份、事后核对会话条目没少。**

---

## 6. 修改记录（按轮次）

| 提交 | 内容 |
|---|---|
| `9a17b7c` | 0.1.0 初版：纯 Rust Windows SSH 客户端 |
| `900588f` | 安装器可用化（可选安装路径、ARP 元数据）+ 界面改为贴边连续布局 |
| `3ac686e` | 自绘标题栏：侧栏开关/标签/工具键/窗口键同处一行；确认框改为排队 |
| `a54e9ba` | 本机终端（ConPTY）取代「终端预览」；标题栏右端五个等大按钮 |
| `e989d8f` | 配置迁移 v4：内置 `s-welcome` 改名「本机终端」 |
| `17fb53d` | 修正标题栏按钮没有垂直居中（`available_height()` 陷阱） |
| `cfce8af` | 闲置标签加胶囊描边；修「+」与工具键重叠；导入 Termius 64 套配色 |
| `38fccd9` | exe 嵌 PE 资源图标（快捷方式/资源管理器不再占位图）+ 窗口图标 |
| `7617858` | 终端单击不再留高亮块；拖选出界不中断；本机 shell Tab 补全修好；页脚按钮等分；浮层挡滚轮；设置不被点外关闭；字号默认 22、状态栏默认关 |
| `537dd29` | 浮层输入隔离（键盘/鼠标/滚轮/焦点）；右键粘贴与菜单互斥；copy_on_select 真正生效；清屏按 shell 区分；修 8 个失效设置项 |
| `42cb2ec` | 修复制/粘贴热键录不进去（egui-winit 吞 Key 事件）；**删除起始页整个功能**；设置页去重；本机 shell 接通 `startup_command`/`cwd`/`login_scripts` |

---

## 7. 踩过的坑（接手前必读）

### egui 0.38 API

1. **没有 `LineSegment`** → `painter.hline/vline` 或 `line_segment([Pos2;2], stroke)`。
2. **`Rect` 没有 `shortest_side()`** → `rect.width().min(rect.height())`。
3. **`Margin::symmetric(i8, i8)` 是整数**，不是 f32。
4. **`TextEdit::margin()` 与 `.frame()` 互斥**：设了 frame，margin 被完全忽略
   （builder.rs 里 margin 只在 else 分支生效）。内边距必须写进 `Frame::inner_margin`。
5. **`TextEdit::vertical_align` 已废弃** → `.align(Align2)`；**`.frame()` 收 `Frame` 不收 `bool`**
   → 用 `egui::Frame::NONE`。
6. **`ScrollArea::max_scroll_width()` 改名 `max_width()`**。
7. **`WidgetText` 没有 `.mono()`/`.font()`** → 用 `egui::RichText::new(..).monospace()`。
8. **`Ui::id()` / `Id::new` 已废弃** → `ui.scope_id()`、`Id::unique`、`IdSalt`。
9. **`Color32::from_hex` 收 `&str` 返回 Result** → 用 `from_rgb` 或自写 `hex(u32)`。
10. **`float as u8` 是截断** → 圆角一律 `.round() as u8`。
11. **`PointerState::position()` 不存在** → `interact_pos()` / `latest_pos()` / `hover_pos()`。
12. **`tokio::sync::mpsc::Receiver` 没有 `recv_timeout()`**（那是 crossbeam 的）；
    有 `try_recv()` / `is_closed()` / `blocking_recv()`（后者只能在非 async 线程调）。
    接收端变量要 `mut`。
13. **egui 不会因为点击自动把焦点给可聚焦控件**，必须自己 `request_focus()`。
14. **单行 TextEdit 回车时已经交还焦点**，判断回车要用 `lost_focus() && key_pressed(Enter)`，
    不能用 `has_focus()`。
15. **没有 `Ui::last_response`**。

### egui 行为陷阱（这几个各花了我一轮以上）

16. **命中优先级 = 注册顺序，后注册的赢。** 覆盖式交互（遮罩、拖拽条、缩放边、浮层）
    必须在被覆盖的内容**之后**注册。
    - 侧栏拖不动/回弹的真正根因：`Panel::resizable` 的把手在「显示面板那一刻」注册，
      而 CentralPanel（终端有一整块 `click_and_drag`）注册更晚抢走拖动。
      解法：`.resizable(false).exact_size(w)` 自持宽度 + 在所有面板之后自绘拖拽条。
    - 整屏遮罩不能注册 `Sense::click()`：会把浮层面板内按钮的点击一起抢走（5 个测试突然失败）。
      只给面板**四周**的四块矩形注册命中区。
17. **嵌套 `ui.horizontal` 里 `ui.available_height()` 会退化成 0。** 靠它取格高再 `.max(30.0)`
    兜底，会让按钮贴着栏顶往下挂（实测偏 11px）。格高必须由调用方显式传入。
18. **横向 `ScrollArea` 在 `left_to_right` 布局里会吃掉整条可用宽度**，排在它后面的控件
    被挤到区域外并抢走点击。要先给后面的控件预留宽度预算。
19. **`Memory::handle_input` 在任何 UI 闭包执行之前**就把裸 Tab / 方向键 / Esc 当成焦点跳转处理。
    所以终端收不到 Tab，shell 补全整体失效。唯一出口是
    `ctx.memory_mut(|m| m.set_focus_lock_filter(resp.id, EventFilter{..}))`。
    **必须用 `resp.id`**，`ui.scope_id().with("terminal")` 是另一个 id，用错完全不生效。
20. **egui-winit 会吞掉剪贴板命令的 Key 事件**：`is_copy_command/is_cut_command/is_paste_command`
    命中时只 push `Event::Copy/Cut/Paste` 然后 `return`，`Event::Key` 不入队。
    判定用 `command_only()`（纯 Ctrl），Windows 上还包括 `Ctrl+Insert`/`Shift+Insert`/`Shift+Delete`。
    后果：**唯独「复制/粘贴」两条热键录不进去**。
    不能全局关 `clipboard_shortcuts`（TextEdit 的复制粘贴依赖这些事件），eframe 也没暴露运行时
    开关（`egui_winit::State` 被私有化在 glow/wgpu integration 里）。只能在录入模式下把这三个
    事件补成对应组合键。
21. **`ui.available_width()` 在 ScrollArea 里可能不是你以为的值**，配合固定宽度的
    `allocate_exact_size` 时 `horizontal_wrapped` 不一定换行。窄面板下的多字段并排，
    优先改成纵向排列，别赌换行。
22. **`Frame::show` 或 `in_rect`（`UiBuilder::max_rect`）包 `ComboBox` 会让下拉框整个不画**，
    还会把后续字段挤出面板。ComboBox 在 0.38 与 Button 共用 atom 样式，背景取
    `WidgetVisuals::weak_bg_fill` —— 要底色就改视觉配置，不要包容器。
23. **`DragValue` 与 `ComboBox` 自己不画任何背景**（源码里没有 `rect_filled`/`bg_fill`）。
24. **同一个 `field_h` 走两条代码路径会得到不同高度**：`TextEdit` 自带 Frame 算出的外框
    与 `allocate_exact_size(field_h)` 差 6.6px。尺寸必须只有一个权威（现在 `ftext` 内部也走
    `field_slot`）。

### 逻辑/流程坑

25. **按钮文字截断的「删一个字符再补省略号」会死循环**：`chars().count()` 恒定 →
    永远满足 `count() > 1`。表现为 cargo test 挂 900 秒。必须对原始 `Vec<char>` 单独递减。
26. **负数 `wrap_width` 会让 egui 文本排版转不出来**（布局死转）。所有
    `width - 常量` 的排版预算都要 `.max(60.0)` 兜底。
27. **工具键的响应处理必须放在绘制之后**，否则本帧点击时标志位还没置上，按钮永远失灵。
28. **`icon_rects.retain(前缀)` 必须在所有 push 之前**，否则会把本帧刚记的矩形删掉。
29. **`float as u8` 截断、`with_alpha` 与 `mix` 混用**时注意 alpha 会被二次乘。
30. **WiX v5：`<Package>` 没有 `Platform` 属性**（架构由 64 位构造推断）；`<Feature>` 没有
    `Absent`；不要手写 `TARGETDIR`（WIX5437）；Property 值里不能嵌套引用别的 Property（WIX1077），
    要 `[X]` 引用就用 `<SetProperty After="CostFinalize">`。
31. **第三方卸载器（Hibit）接管失败的真正原因是 ARP 元数据缺失**
    （`ARPINSTALLLOCATION` / `EstimatedSize` / `ARPPRODUCTICON`），不是平台标记。
32. **PowerShell 5.1 读 MSI 表唯一可用写法**：
    `$t=[Type]::GetTypeFromProgID("WindowsInstaller.Installer"); $si=[Activator]::CreateInstance($t);
    $t.InvokeMember(...)`。`New-Object -ComObject` 再 `$obj.GetType().InvokeMember` 会
    `DISP_E_UNKNOWNNAME`；SQL 里的反引号标识符要放**单引号**字符串。

### 测试写法坑（我反复在这里「假绿」）

33. **空白测试标签没有 `control`，`Term::send` 是空操作** → 任何「有没有发出字节」的断言
    都会假绿。必须 `term.attach(SshControl::new(tx, rz, sd), recv)` 再读 channel。
34. **egui 每帧重置 `platform_output.commands`**，`ctx.output()` 在下一帧读不到上一帧的
    `CopyText`。要验复制必须用返回 `FullOutput` 的 `step_out()`，在**释放那一帧立刻**读。
35. **右键菜单内容在弹出的下一帧才绘制**，只采样释放帧会让「没弹菜单」这种断言白过。
    要采样释放帧 + 之后 2 帧。
36. **剪贴板是系统级全局状态**，涉及它的用例必须用进程内 mutex 串行（`CLIPBOARD_LOCK`），
    否则并行跑断言随机翻转。
37. **release 启动自带一条本机终端标签**，`app.tabs[0]` 不是第一条真会话，按下标取会拿错。
38. **无头测试绝不能真的起 shell**：`open_default_local()` 在 `#[cfg(test)]` 下除非
    `FASTERSSH_TEST_PTY` 有值，否则退化成 `open_blank("本机终端")`。
39. **测试断言本身可能就是 bug 的化石**。例：`wheel_scrolls_scrollback_and_resumes` 把错误的
    滚轮方向固化成了断言；`per_profile_timing_overrides_fall_back_to_global` 把
    `keepalive.max(1)`（让「关闭」这个选项不存在）固化成了断言。改行为时要连测试一起纠正。
40. **写「几个控件要一致」的测试，必须同时断言它们与容器的关系**。只断言彼此之间的关系，
    等于把共同的错误也断言成了正确（标题栏五键全部贴顶时我的测试照样绿，用户一眼看出）。
41. **每条「修好了」的测试都要把修复回退跑一遍确认它会红。** 这条纪律在本项目里至少抓出
    5 次空断言。

### 截图/量像素

42. **`SetProcessDpiAwarenessContext(-4)` 只是必要条件**；必须用
    `ClientToScreen(client_origin)` 作为 `CopyFromScreen` 的起点。从 `GetWindowRect` 起截会把
    边框外的桌面残影收进来，表现成「标题栏上方一条被裁掉的假文字」——那不是应用在画。
43. **裁图要裁到栏下边界那条发丝线**（150% 缩放下 44 逻辑px 的栏是 **66 物理px**）。
    只裁 50px 会把栏下半截掉，量出来「居中」是假象。

---

## 8. 设计约定（改 UI 前要知道）

- **贴边连续布局**：侧栏/内容 `shrink2` 归零、不圆角、不投影，只隔一条发丝线；
  终端底色用 `CornerRadius::ZERO`（圆角会在它与外层面板之间露底色缝隙）；
  分屏边界只画右/下两条线（四边描框会在相邻面板间产生双线）。
  模态浮层保留悬浮玻璃卡片，那是正确的层级语义。
- **选中/未选中标签**：未选中也必须有胶囊描边（淡底 + `pal.border` 发丝线），
  选中时该描边随 `sel` 动画淡出、由强调色容器 + 左侧竖向强调轨接管。
- **标题栏右端五个整格高按钮**（终端搜索、设置、最小化、最大化、关闭）共用
  `chrome::win_button`，46×栏高、零间距、垂直居中。`CAPTION_W=138`、`TOOL_W=92`。
  明暗切换按钮已按用户要求移除。
- **配色派生**：`window` 必须等于主题 `bg`（`tests_theme` 有断言）；其余层级以
  「主题底色 = 页面层」为锚点用 `shift_tier` 推移，既尊重用户选的终端底色又拿到 iOS 层次。
  整套界面角色色由主题的 `accent` 派生 —— 所以换 `ColorStyle` 等于换一整套配色。
- **玻璃是等效不是真玻璃**：egui 的 glow 后端拿不到背景纹理，做不了真模糊/折射。
  用高 alpha 染色 + 受光描边 + 宽柔投影等效。这一点在 README 里明确写了，别改成暗示「真玻璃」。
- **终端内部颜色不属于界面主题**：搜索高亮、响铃闪烁、IME 候选字必须跟随主题 ANSI /
  `term_fg`，不能被换成界面语义色（否则浅色外壳 + 深色终端时看不见）。

## 9. 本机终端（ConPTY）要点

- 用 **`portable-pty`，不要自己写 `CreatePseudoConsole`**（句柄继承与 EOF 语义极易写错）。
- `local::spawn()` 产出 `(SshControl, EventReceiver)`，所以 `Term`、渲染、搜索、分屏、
  复制粘贴、状态栏**一行没改**就能驱动本地 shell。这是本轮最有价值的一个设计决定。
- **`drop(pair.slave)` 必须写**，否则子进程退出后读端永远等不到 EOF。
- 三个线程：读线程（阻塞 read → `SshEvent::Output`，EOF 后轮询 `try_wait()` 取退出码）、
  输入线程（`blocking_recv` → `write_all`）、控制线程（轮询 resize/shutdown，40ms）。
- UTF-8：PowerShell 的 `-Command` 会把后续多个参数**用空格拼成一行**，两条语句之间没分号就是
  `ParserError` → 引导语句必须是**一个**参数。cmd 用 `/K "chcp 65001>nul"`。
- **绝不回退到 PATH 里的裸 `bash.exe`**（会命中 WindowsApps 的 WSL 转发器，ConPTY 下直接退出）。
- GUI 进程继承的 PATH 是登录时的快照 → `shells::live_path()` 现读注册表系统段 + 用户段。
- 清屏：cmd.exe 不认 Ctrl+L，必须 `cls\r`；PowerShell/Git Bash 用 Ctrl+L。
  用 `Term::clear_sequence` 承载，`connect_local` 按 shell 设置。
- 起始目录/启动命令按 shell 语法分别构造（`shells::startup_input`），
  **不能复用 SSH 那份 POSIX 的 `cd -- '<path>'`**。
- 新标签起始目录默认用户主目录，**绝不能是程序自己的安装目录**。

## 10. 已知不足 / 未做（接手优先级建议）

1. **GitHub Release 仍未建**：二进制不在 git 里，README 的 Releases 链接目前 404。
   上传公开产物需要用户明确点头（用户此前叫停过推送，这次才放行）。
2. **没有做过一次真实的安装 → 卸载验证**：要弹 UAC 改用户机器，未擅自执行。
   `msiexec /a` 管理性解包验过包结构完整、载荷哈希正确。
3. ~~**`DesktopLink` 是 `Level="0"`**（`installer/product.wxs:118`），即安装器**默认不建桌面快捷方式**。
   用户看到的桌面图标是手工建的。要不要改成默认创建，需用户决定。~~
   **已解决（2026-12-25 二轮）**：向导加了「创建桌面快捷方式」勾选框（默认不勾），
   见 §13。
4. **无边框窗口的系统级行为没专门验过**：Aero Snap 贴边、Win+方向键、任务栏右键菜单。
5. **有一批设置功能正常但缺「翻转后断言行为变化」的测试**：
   `cursor_shape`、`blink_ms`、`padding`、`word_chars`、`triple_click_line`、`hide_scrollbar`、
   `alt_is_meta`、`paste_on_middle_click`、`scroll_on_input`、`trim_whitespace_on_paste`、
   `chrome.glass`、`chrome.style`、`local.default_shell`、`ssh.nodelay`。
   （`x11_display`、`agent_path` 随 2026-12-27 瘦身已删除。）
6. **`ssh.default_user` 在真正建连时被绕过**：`app.rs:1472` 的 `build_params` 在会话用户名为空时
   直接读 `USERNAME`/`USER` 环境变量（兜底 `root`），完全不看 `ssh.default_user`。
   而快速连接解析、新建表单、跳板解析那几处确实用了 `default_user` —— 所以这条设置表现为
   「有时候管用有时候不管用」。要么让 `build_params` 也回落到 `default_user`，
   要么把该设置项标注为只作用于新建时的默认填充。
7. **SSH 类设置都是建连时读取**，改完要重连才生效。设置页已标「对新建连接生效」，
   但没有「一键重连使生效」的入口。
8. **`verify_host_keys=false` 会静默作废 `host_key_mode` 和「密钥被替换」的中间人告警**。
   UI 加了红字提示、补了流程测试，但这个设计本身是否该合并成一个三态选项，值得重新讨论。
9. **本机终端没搬 atlas-terminal 的两项**：作业对象 `KILL_ON_JOB_CLOSE`（进程崩溃后子 shell
   会变孤儿）、PEB 读当前目录（本地 `cd` 不靠 shell 集成也能显示在标题/状态栏）。
10. **Termius 配色的合规性由用户判断**：64 套取自商业闭源产品 `Termius 10.4.1` 离线包
    （数据在 `D:\Reverse\Termius\analysis\app-current\ui-process\assets\reconnectSaga-474394e5.js`
    偏移 435817 的 `colorSchemesArray`）。其中大部分本就是第三方开源配色集，剩下的是 Termius
    自己的命名与取色。README 已写明来源。本仓库是公开 MIT —— 若要再分发，这段是否保留由用户定。

## 11. 用户的协作偏好（很重要）

- **严格任务范围**：只做被要求的事；相邻的清理/重构要**问**，不要擅自做。
- **交付前必须真实驱动输入验证**：渲染截图不算验证，要真的敲命令、真的点按钮。
- **汇报用 ✅/🟡/❌ 清单**，不要问「下一步做什么」，自己推进；但**对外写入（push、发布、
  上传）必须单独征求同意**。
- **不要只报问题不修**：让「检查/审查项目」时，同一轮就把发现的问题改掉。
- **不要凭读代码宣布「修好了」**：先写一个能复现的失败测试，修完再确认它会红/会绿。
  我在侧栏回弹问题上靠猜着「修」了五六轮、每轮都汇报已修复，用户为此发火。
- **改动要顺引用链一次清完**：删一个功能就要查设置项、命令枚举、热键表、UI 面板、
  测试文件、配置迁移是否都跟着改。漏一处就是 dead code 或死设置。
- 反馈直接、不客套、中文沟通。

## 12. 快速自检清单（接手后第一次跑）

```sh
cd /d/Github/FasterSSH/source
export PATH="/c/Program Files (x86)/Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.51.36231/bin/Hostx64/x64:$PATH"
cargo test            # 期望 314 passed / 0 failed
cargo build --release # 期望 0 warning
```

然后读一遍 `README.md`（功能与来源说明）和 `installer/README.md`（打包与 WiX 限制）。

---

## 13. 接手更新（2026-12-25 二轮：安装向导重做）

按用户要求把 Setup.exe 从「弹目录框→msiexec」升级为标准向导：
**欢迎 → 选目录 + 可选桌面快捷方式（默认不勾）→ 点「安装」才 UAC 提权 → 自绘进度条 →
完成页可选运行软件**。快速启动栏一项经用户确认删除（Win11 无官方实现）。

- 技术路线：eframe 0.38（钉死 `=0.38.0`，0.38.1 有 API 漂移）自绘向导；
  两阶段提权（UI 进程非提权，点安装后 `ShellExecuteExW(runas)` 重启自己带
  `--install-internal <hex编码的属性串>`——属性串里有反斜杠+引号，走命令行必碎，hex 是唯一稳的）；
  MSI 用 in-process `MsiInstallProductW` 驱动，进度从 `MsiSetExternalUIRecord` 回调来。
- MSI 侧：`StartMenuLink`（Level=1，默认装、可摘除）与 `DesktopLink`（Level=2，默认不装、可加上）
  都是 Main 的子功能 + 独立 ComponentGroup + `Display="hidden"`；向导始终显式传
  `ADDLOCAL=Main[,StartMenuLink][,DesktopLink]`。实测硬坑：Level=0 连 ADDLOCAL 都选不中、
  WiX v5 裁顶层 Level=0 功能、组件混进 AppComponents 会绕过开关、
  **SHELLEXECUTEINFOW 字段顺序必须照抄 SDK shellapi.h（x64 sizeof=112），错一个字段
  runas 直接 ERROR_ACCESS_DENIED 且不弹 UAC**（用户实测翻车后修复，有单测盯尺寸）。
- 快捷方式勾选框：开始菜单默认勾、桌面默认不勾（用户明确要求两者都可选，2026-12-25）。
- MSI FFI 签名陷阱（全部以 SDK `Msi.h` 为准，凭记忆写连翻三轮车）：
  `MSIHANDLE` 是 u32；`MsiSetExternalUIRecord` 是 4 参数、回调收
  `(ctx, iMessageType, hRecord)` 三参；消息号是 `0xNN000000` 形态、
  LOGMODE=`1<<(号>>24)`；PROGRESS 字段 1 是子类型不是位标志；
  **必须同时 `MsiSetInternalUI(NONE)`**，否则系统另弹进度框。
- 测试钩子：`FASTERSSH_SETUP_MSI=<路径>` 让向导装指定包（同 `FASTERSSH_TEST_PTY` 惯例）。
  进度链路用它 + perUser 大文件包验证：`cargo test -- --ignored probe_progress`
  （会真装真卸测试产品，跑完查注册表确认无残留）。
- 验证状态：launcher 10 单测 + 1 探针全绿、release 0 警告；向导页无头越界断言
  （`wizard_pages_render_inside_window`）；快捷方式开关用 perUser 镜像包跑了
  五场景矩阵（默认/仅开始/仅桌面/都不勾/全勾），卸载后文件、注册表零残留；
  收口哈希链（Setup→MSI→/a 解包→portable exe）全对。
- 未验证：真实提权安装（弹 UAC）留给人工，见交付说明；perMachine 非提权时 MSI 走
  服务端会话，进度消息不回客户端——提权子进程里才是客户端进程内会话，回调才有数据。

## 14. 功能瘦身（2026-12-27，保守方案）

按用户决定删除低频功能，备份点 = tag `pre-slim-backup`（提交 2e6821e）。已删：

- **X11 转发**（Session.x11_forwarding、ssh.x11_display、server_channel_open_x11、x11_socket_addr）
- **算法偏好**（AlgorithmPrefs 五列表、apply_algorithm_prefs、表单编辑器）
- **配置文件 weight**（排序退化为 分组名/名称）与 **profile icon**（分组 icon 保留）
- **ProxyCommand**（check_proxy_command/split_command/spawn_proxy/Duplex，传输层退化为 跳板>SOCKS5>HTTP>直连）
- **登录脚本**（LoginScript、login_script_matches、term 接线与表单编辑器）
- **skip_banner**（banner 始终上报）
- **agent 转发**（Session.agent_forwarding、ssh.agent_path、server_channel_open_agent_forward、agent_endpoint、connect_local_endpoint）

保留：SOCKS5/HTTP 出站代理、模板、动态转发 -D、零碎开关。
连带：reuse_signature 不再含算法/x11/agent/proxyCommand；`CONFIG_VERSION` 保持 5
（serde 忽略未知字段，旧配置里被删的键静默丢弃，`tests_config` 的
`agent_forward = false` 样本行正好当容错回归）。
测试数 316 → 303（删 13 个功能专属测试）。
