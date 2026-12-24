//! 配置模型与持久化（含 Windows DPAPI 加密的口令存储）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::theme::ThemeSpec;

// ---------------------------------------------------------------- 路径

pub fn config_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("FasterSSH");
    migrate_legacy_dir(&dir);
    dir
}

/// 这一版把产品名从 glass-ssh 改成了 FasterSSH。
/// 新目录还不存在而旧目录存在时，把旧配置整体拷过来，
/// 否则用户升级后会发现会话、密钥、known_hosts 全没了。
fn migrate_legacy_dir(dir: &Path) {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        let Ok(base) = dirs::config_dir().ok_or(std::io::Error::other("no config dir")) else {
            return;
        };
        let old = base.join("glass-ssh");
        if dir.exists() || !old.exists() {
            return;
        }
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let mut stack = vec![old.clone()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let src = e.path();
                let rel = src.strip_prefix(&old).unwrap_or(&src);
                if rel.components().next().is_none() {
                    continue;
                }
                let dst = dir.join(rel);
                if src.is_dir() {
                    let _ = std::fs::create_dir_all(&dst);
                    stack.push(src);
                } else if src.file_name().map(|n| n != "glass-ssh.log").unwrap_or(false) {
                    let _ = std::fs::copy(&src, &dst);
                }
            }
        }
    });
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn default_known_hosts() -> PathBuf {
    let ssh = dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts"));
    ssh.filter(|p| p.exists()).unwrap_or_else(|| config_dir().join("known_hosts"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ------------------------------------------------------------- 设置项

/// 界面明暗模式。Auto = 跟随所选主题自带的明暗属性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceMode {
    #[default]
    Auto,
    Dark,
    Light,
}

impl AppearanceMode {
    /// 返回 `Some(true)` 强制深色、`Some(false)` 强制浅色、`None` 跟随主题。
    pub fn override_dark(self) -> Option<bool> {
        match self {
            AppearanceMode::Auto => None,
            AppearanceMode::Dark => Some(true),
            AppearanceMode::Light => Some(false),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AppearanceMode::Auto => "跟随主题",
            AppearanceMode::Dark => "深色",
            AppearanceMode::Light => "浅色",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChromeSettings {
    /// 面板圆角档位（point）。
    pub corner: f32,
    /// 控件悬停/选中的过渡动画。
    pub animation: bool,
    /// 由强调色派生整套界面色的风格（prism_ui 的 ColorStyle）。
    pub style: crate::prism::ColorStyle,
    /// 界面层是否用玻璃质感（染色 + 受光描边 + 宽柔投影）。
    pub glass: bool,
}

impl Default for ChromeSettings {
    fn default() -> Self {
        Self { corner: 16.0, animation: true, style: crate::prism::ColorStyle::Vivid, glass: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSettings {
    /// 空 = 使用内置 UI 字体。
    pub ui_family: String,
    pub ui_size: f32,
    /// 终端字体族，空 = Cascadia Mono / Consolas 依次回退。
    pub term_family: String,
    pub term_size: f32,
    /// 行高倍数。
    pub line_height: f32,
    pub letter_spacing: f32,
    /// 中文/emoji 回退字体族，空 = 系统自动。
    pub cjk_fallback: String,
    pub ui_scale: f32,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            ui_family: String::new(),
            ui_size: 14.0,
            term_family: String::new(),
            // 终端字号默认 22px：14 在 2K/4K 屏上偏小，SSH 输出看着费劲
            term_size: 22.0,
            line_height: 1.25,
            letter_spacing: 0.0,
            cjk_fallback: String::new(),
            ui_scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
    Hollow,
}

impl Default for CursorShape {
    fn default() -> Self {
        CursorShape::Block
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BellMode {
    Off,
    Visual,
    Audible,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub scrollback: usize,
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub blink_ms: u32,
    pub bell: BellMode,
    /// 终端区域内边距。
    pub padding: f32,
    pub copy_on_select: bool,
    pub auto_scroll: bool,
    pub word_chars: String,
    /// 右键行为：Windows 上的 Tabby 默认直接粘贴剪贴板。
    pub right_click: RightClickAction,
    /// 中键粘贴（Tabby: pasteOnMiddleClick，Windows 默认关闭）。
    pub paste_on_middle_click: bool,
    /// 有输入时自动回到最新一行（Tabby: scrollOnInput）。
    pub scroll_on_input: bool,
    /// 粘贴多行前警告（Tabby: warnOnMultilinePaste）。
    pub warn_on_multiline_paste: bool,
    /// 粘贴时去掉行尾空白（Tabby: trimWhitespaceOnPaste，默认开）。
    pub trim_whitespace_on_paste: bool,
    /// 粘贴时把换行换成空格（Tabby: replaceNewlinesWithSpacesOnPaste）。
    pub replace_newlines_with_spaces_on_paste: bool,
    /// Alt 作为 Meta：Alt+字母发送高位字节而不是 ESC 前缀（Tabby: altIsMeta）。
    pub alt_is_meta: bool,
    /// 行间距附加像素（Tabby: linePadding）。
    pub line_padding: f32,
    /// 鼠标悬停即把焦点给终端（Tabby: focusFollowsMouse，默认关）。
    pub focus_follows_mouse: bool,
    /// 分屏面板每次缩放的占比步长（Tabby 的 terminal.paneResizeStep，默认 0.1）。
    pub pane_resize_step: f32,
    /// 响铃时闪烁窗口边框（Tabby: bellFlashFrame）。
    pub bell_flash_frame: bool,
    /// 后台标签产生输出时发系统通知（Tabby: desktopNotifications）。
    pub desktop_notifications: bool,
    /// 搜索选项（Tabby: terminal.searchOptions）。
    pub search_regex: bool,
    pub search_whole_word: bool,
    pub search_case_sensitive: bool,
    /// 双击/三击是否选中整行/整段。
    pub triple_click_line: bool,
    pub hide_scrollbar: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            scrollback: 25_000,
            cursor_shape: CursorShape::Block,
            cursor_blink: true,
            blink_ms: 520,
            bell: BellMode::Visual,
            padding: 10.0,
            copy_on_select: true,
            auto_scroll: true,
            right_click: RightClickAction::default(),
        paste_on_middle_click: false,
        scroll_on_input: true,
        warn_on_multiline_paste: true,
        trim_whitespace_on_paste: true,
        replace_newlines_with_spaces_on_paste: false,
        alt_is_meta: false,
        line_padding: 0.0,
        focus_follows_mouse: false,
        pane_resize_step: 0.1,
        bell_flash_frame: false,
        desktop_notifications: true,
        search_regex: false,
        search_whole_word: false,
        search_case_sensitive: false,
        word_chars: " ()[]{}'\"".to_string(),
            triple_click_line: true,
            hide_scrollbar: false,
        }
    }
}

/// 认证方式偏好，对齐 Tabby 的 `profile.auth`（agent 暂未实现，选它等价于 Auto 里跳过 agent）。
/// 会话结束后的行为（Tabby 的 `profile.behaviorOnSessionEnd`）。
/// 标签栏位置（Tabby 的 appearance.tabsLocation）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabsLocation {
    #[default]
    Top,
    Bottom,
}

impl TabsLocation {
    pub fn label(self) -> &'static str {
        match self {
            TabsLocation::Top => "顶部",
            TabsLocation::Bottom => "底部",
        }
    }

    pub fn all() -> [TabsLocation; 2] {
        [TabsLocation::Top, TabsLocation::Bottom]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionEnd {
    /// 远端明确退出（exit code）就关标签，否则保留并提示重连。
    #[default]
    Auto,
    /// 保留标签，提示按任意键重连。
    Keep,
    /// 自动重连。
    Reconnect,
    /// 直接关闭标签。
    Close,
}

impl SessionEnd {
    pub fn label(self) -> &'static str {
        match self {
            SessionEnd::Auto => "自动",
            SessionEnd::Keep => "保留标签",
            SessionEnd::Reconnect => "自动重连",
            SessionEnd::Close => "关闭标签",
        }
    }

    pub fn all() -> [SessionEnd; 4] {
        [SessionEnd::Auto, SessionEnd::Keep, SessionEnd::Reconnect, SessionEnd::Close]
    }
}

/// 会话结束该做什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEndAction {
    CloseTab,
    OfferReconnect,
    ReconnectNow,
}

/// Tabby 的判定：auto = 明确退出才关；其余按设置。
pub fn session_end_action(behavior: SessionEnd, exit_code: Option<u32>) -> SessionEndAction {
    match behavior {
        SessionEnd::Close => SessionEndAction::CloseTab,
        SessionEnd::Reconnect => SessionEndAction::ReconnectNow,
        SessionEnd::Keep => SessionEndAction::OfferReconnect,
        SessionEnd::Auto => {
            if exit_code.is_some() {
                SessionEndAction::CloseTab
            } else {
                SessionEndAction::OfferReconnect
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthMethod {
    /// Tabby 的 null：按计划顺序逐个尝试。
    #[default]
    Auto,
    Password,
    PublicKey,
    KeyboardInteractive,
}

impl AuthMethod {
    pub fn label(self) -> &'static str {
        match self {
            AuthMethod::Auto => "自动",
            AuthMethod::Password => "密码",
            AuthMethod::PublicKey => "公钥",
            AuthMethod::KeyboardInteractive => "交互式",
        }
    }

    pub fn all() -> [AuthMethod; 4] {
        [AuthMethod::Auto, AuthMethod::Password, AuthMethod::PublicKey, AuthMethod::KeyboardInteractive]
    }
}

/// 右键语义（Tabby: terminal.rightClick）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RightClickAction {
    /// 弹出菜单。
    Menu,
    /// 直接粘贴剪贴板（Windows 上 Tabby 的默认值）。
    #[default]
    Clipboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKeyMode {
    /// 首次连接时弹窗确认。
    Ask,
    /// 自动写入 known_hosts（等同于 OpenSSH 的 accept-new）。
    AutoAdd,
    /// 未知主机直接拒绝。
    Strict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshSettings {
    pub default_port: u16,
    pub default_user: String,
    pub term: String,
    pub keepalive_secs: u64,
    /// 关闭 Nagle，命令回显更跟手。
    pub nodelay: bool,
    pub connect_timeout_secs: u64,
    /// 关闭已连接标签前确认（Tabby 的 ssh.warnOnClose 全局值）。
    pub warn_on_close: bool,
    /// 本地 X server 显示（Tabby: ssh.x11Display），空 = localhost:0
    pub x11_display: String,
    /// 本地 agent 套接字/管道；空 = 自动探测（Tabby: ssh.agentPath / agentType）
    pub agent_path: String,
    pub host_key_mode: HostKeyMode,
    /// false 时无条件接受主机密钥（Tabby 的 ssh.verifyHostKeys）。
    pub verify_host_keys: bool,
    /// 空 = 使用 ~/.ssh/known_hosts。
    pub known_hosts: String,
    pub locale: String,
}

impl Default for SshSettings {
    fn default() -> Self {
        Self {
            default_port: 22,
            default_user: String::new(),
            term: "xterm-256color".into(),
            keepalive_secs: 30,
            nodelay: true,
            connect_timeout_secs: 15,
            warn_on_close: false,
            x11_display: String::new(),
            agent_path: String::new(),
            host_key_mode: HostKeyMode::Ask,
            verify_host_keys: true,
            known_hosts: String::new(),
            locale: "zh_CN.UTF-8".into(),
        }
    }
}

/// 当前配置格式版本（迁移链的终点）。
pub const CONFIG_VERSION: u32 = 5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub sidebar_width: f32,
    pub sidebar_visible: bool,
    /// 选择器里显示几条最近使用（Tabby: showRecentProfiles，默认 3）。
    pub show_recent_profiles: usize,
    pub status_bar: bool,
    pub show_tab_close: bool,
    /// 标签上是否显示“…”选项按钮（Tabby 可隐藏）。
    pub show_tab_options: bool,
    /// 全屏时是否仍显示标签栏（Tabby 的 appearance.tabsInFullscreen，默认 false）。
    pub tabs_in_fullscreen: bool,
    /// 启动时打开起始页（Tabby 的 start-page：logo + 命令按钮 + 最近配置）。
    pub start_page: bool,
    /// 新建标签时直接连接的会话 id，空 = 打开会话列表。
    pub startup_session: String,
    /// 标签均分整条标签栏（Tabby: flexTabs）。
    pub flex_tabs: bool,
    /// 关掉最后一个标签时直接关窗口，而不是再开预览（Tabby: lastTabClosesWindow）。
    pub last_tab_closes_window: bool,
    /// Ctrl-Tab 到头是否绕回（Tabby: cycleTabs，默认开）。
    pub cycle_tabs: bool,
    /// 标签栏在顶部还是底部（Tabby: appearance.tabsLocation）。
    pub tabs_location: TabsLocation,
    pub window_width: f32,
    pub window_height: f32,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            sidebar_width: 268.0,
            sidebar_visible: true,
            show_recent_profiles: 3,
            // 状态栏默认收起，需要的人在「设置 → 界面」里打开
            status_bar: false,
            show_tab_close: true,
            show_tab_options: true,
            tabs_in_fullscreen: false,
            start_page: false,
            startup_session: String::new(),
            flex_tabs: false,
            last_tab_closes_window: false,
            cycle_tabs: true,
            tabs_location: TabsLocation::Top,
            window_width: 1280.0,
            window_height: 800.0,
        }
    }
}

/// 本机终端（ConPTY）相关设置。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalSettings {
    /// 默认本机 shell：`pwsh` / `powershell` / `cmd` / `gitbash`，空 = 自动挑最新版 PowerShell。
    pub default_shell: String,
    /// 新标签的起始目录，空 = 用户主目录。
    pub cwd: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    /// 界面明暗模式。
    pub appearance: AppearanceMode,
    pub chrome: ChromeSettings,
    pub fonts: FontSettings,
    pub terminal: TerminalSettings,
    pub ssh: SshSettings,
    pub local: LocalSettings,
    pub ui: UiSettings,
}

// --------------------------------------------------------------- 会话

/// Tabby 里 reuseSession 默认是开的（配置里不写也应为 true）。
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub host: String,
    /// 本机终端类型（`pwsh` / `powershell` / `cmd` / `gitbash`）。
    /// 只在 `host` 为空时有意义：空主机 = 本地 shell，不是某个远端。
    /// 留空表示用设置里的默认本机 shell。
    #[serde(default)]
    pub local_shell: String,
    pub port: u16,
    pub user: String,
    /// 私钥路径（旧字段，等价于 private_keys 的第一项）。
    pub key_path: String,
    /// 私钥列表，按顺序尝试（Tabby 的 `privateKeys: string[]`）。
    pub private_keys: Vec<String>,
    /// 认证方式偏好；Auto 按 Tabby 的顺序逐个尝试。
    pub auth: AuthMethod,
    /// 是否记住口令（DPAPI 加密保存）。
    pub save_password: bool,
    pub group: String,
    pub color: u32,
    /// 连接后自动执行的命令。
    pub startup_command: String,
    /// 关掉 OSC 动态标题，始终显示配置文件名（Tabby 的 disableDynamicTitle）。
    pub disable_dynamic_title: bool,
    /// 复用同一台机器上已建立的连接开新通道（Tabby 的 profile.reuseSession，默认开）。
    #[serde(default = "default_true")]
    pub reuse_session: bool,
    /// SOCKS5 代理主机（Tabby 的 profile.options.socksProxyHost），空 = 不用。
    pub socks_proxy_host: String,
    /// 0 表示用 Tabby 的默认端口 1080。
    pub socks_proxy_port: u16,
    /// HTTP CONNECT 代理主机（Tabby 的 profile.options.httpProxyHost）。
    pub http_proxy_host: String,
    /// 0 表示用 Tabby 的默认端口 8080。
    pub http_proxy_port: u16,
    /// 分屏布局形状（Tabby 的 splitLayoutProfiles：把一组面板存成一个配置文件）。
    pub layout: String,
    /// 列表图标名（Tabby 的 profile.icon）。
    pub icon: String,
    /// 选择器排序权重，大的在前（Tabby 的 profile.weight）。
    pub weight: i32,
    /// 模板：不出现在列表里，只用来“以此新建”继承字段（Tabby 的 profile.isTemplate）。
    pub is_template: bool,
    /// 握手等待上限（毫秒），0 = 用全局 connect_timeout_secs（Tabby: readyTimeout）。
    pub ready_timeout_ms: u64,
    /// 保活间隔（毫秒），0 = 用全局 keepalive_secs（Tabby: keepaliveInterval）。
    pub keepalive_interval_ms: u64,
    /// 连续多少个保活无响应就断开，0 = 用默认 3（Tabby: keepaliveCountMax）。
    pub keepalive_count_max: u32,
    /// 不显示服务器发来的 banner（Tabby: options.skipBanner）。
    pub skip_banner: bool,
    /// 登录后先 cd 到这个目录（Tabby: options.cwd）。
    pub cwd: String,
    /// 记住远端上报的当前目录（Tabby: options.rememberCwd）。
    pub remember_cwd: bool,
    /// 登录脚本（Tabby: options.loginScripts）。
    pub login_scripts: Vec<LoginScript>,
    /// 通过外部命令建立隧道（Tabby: options.proxyCommand）。
    pub proxy_command: String,
    /// 跳板机配置文件的 id 或 user@host:port（Tabby: options.jumpHost）。
    pub jump_host: String,
    /// 端口转发（Tabby: options.forwardedPorts）。
    pub forwarded_ports: Vec<ForwardedPort>,
    /// X11 转发（Tabby: options.x11）。
    pub x11_forwarding: bool,
    /// SSH 代理（agent）转发（Tabby: options.agentForward）。
    pub agent_forwarding: bool,
    /// 算法偏好（Tabby: options.algorithms）。
    pub algorithms: AlgorithmPrefs,
    /// 关闭这个已连接标签前要不要确认（Tabby: warnOnClose，None = 用全局）。
    pub warn_on_close: Option<bool>,
    /// 会话结束后的行为（Tabby 的 behaviorOnSessionEnd）。
    pub behavior_on_end: SessionEnd,
    pub favorite: bool,
    pub last_used: u64,
}

impl Session {
    pub fn new(host: &str, port: u16, user: &str) -> Self {
        Self {
            id: format!("s{:x}", now_secs() << 16 | (rand_byte() as u64)),
            name: if user.is_empty() { host.to_string() } else { format!("{user}@{host}") },
            host: host.to_string(),
            port,
            user: user.to_string(),
            // Tabby 的 profile 默认 reuseSession: true
            reuse_session: true,
            ..Default::default()
        }
    }

    /// 实际要尝试的私钥顺序：private_keys 优先，再补上旧的 key_path，去空去重。
    pub fn key_list(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for k in self.private_keys.iter().chain(std::iter::once(&self.key_path)) {
            let k = k.trim().to_string();
            if !k.is_empty() && !out.contains(&k) {
                out.push(k);
            }
        }
        out
    }

    pub fn display(&self) -> String {
        if self.name.is_empty() {
            format!("{}:{}", self.host, self.port)
        } else {
            self.name.clone()
        }
    }

    pub fn target(&self) -> String {
        if self.user.is_empty() {
            self.host.clone()
        } else {
            format!("{}@{}", self.user, self.host)
        }
    }

    /// 解析快速连接输入，容忍日常写法：
    /// `host`、`user@host`、`host:2222`、`[::1]:2222`、`ssh://user@host:2222`、
    /// `ssh user@host -p 2222 -i ~/.ssh/id_ed25519 [远端命令…]`。
    /// `ssh` 前缀可省略，`-p/-l/-i` 写在主机前后都能识别；主机之后的其余参数当作登录后执行的命令。
    pub fn parse_quick(input: &str, default_port: u16, default_user: &str) -> Option<Session> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }
        // 这些 ssh 选项后面还跟一个参数值，需要一起跳过
        const VALUED: &[&str] = &[
            "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-J", "-L", "-o", "-R", "-S", "-w", "-W",
        ];
        // 这些 ssh 选项是纯开关
        const FLAGS: &[&str] = &[
            "-4", "-6", "-A", "-a", "-C", "-f", "-g", "-M", "-N", "-n", "-q", "-Q", "-s", "-T",
            "-t", "-V", "-v", "-X", "-x", "-Y", "-y",
        ];

        let mut port: Option<u16> = None;
        let mut flag_user: Option<String> = None;
        let mut key_path = String::new();
        let mut target: Option<String> = None;
        let mut command: Vec<String> = Vec::new();

        let mut it = s.split_whitespace();
        while let Some(tok) = it.next() {
            // 远端命令一旦开始，后面全部原样保留，不再按 ssh 选项解释
            if !command.is_empty() {
                command.push(tok.to_string());
                continue;
            }
            let low = tok.to_ascii_lowercase();
            if target.is_none() && (low == "ssh" || low == "ssh.exe") {
                continue;
            }
            if let Some(v) = tok.strip_prefix("--port=") {
                port = Some(v.parse::<u16>().ok()?);
                continue;
            }
            // 端口写在主机前后都认（`ssh host -p 2222` 是最常见的粘贴写法）
            if tok == "-p" || tok == "-P" || tok == "--port" {
                port = Some(it.next()?.parse().ok()?);
                continue;
            }
            if tok.len() > 2 && tok.starts_with("-p") && tok[2..].chars().all(|c| c.is_ascii_digit()) {
                port = Some(tok[2..].parse::<u16>().ok()?);
                continue;
            }
            if let Some(v) = tok.strip_prefix("--user=") {
                flag_user = Some(v.to_string());
                continue;
            }
            match tok {
                "-l" | "--user" => {
                    flag_user = Some(it.next()?.to_string());
                    continue;
                }
                "-i" | "--identity-file" => {
                    key_path = it.next()?.to_string();
                    continue;
                }
                _ => {}
            }
            if tok.len() > 2 && tok.starts_with("-l") {
                flag_user = Some(tok[2..].to_string());
                continue;
            }
            if tok.len() > 2 && tok.starts_with("-i") {
                key_path = tok[2..].to_string();
                continue;
            }
            if tok.starts_with('-') && tok != "-" {
                let valued = VALUED.contains(&tok);
                if valued {
                    let _ = it.next();
                } else if !FLAGS.contains(&tok) && target.is_some() {
                    // 不像 ssh 选项，那就是远端命令的开头：`ssh host ls -la /tmp`
                    command.push(tok.to_string());
                }
                continue;
            }
            if target.is_none() {
                target = Some(tok.to_string());
            } else {
                command.push(tok.to_string());
            }
        }

        let (addr_user, host, addr_port) = split_target(&target?)?;
        let user = addr_user.or(flag_user).unwrap_or_else(|| default_user.to_string());
        let port = port.or(addr_port).unwrap_or(default_port);
        let mut sess = Session::new(&host, port, user.trim());
        sess.key_path = key_path;
        if !command.is_empty() {
            sess.startup_command = command.join(" ");
        }
        sess.name = sess.target();
        Some(sess)
    }
}

/// 拆 `user@host:port` / `[::1]:22` / `ssh://user@host:2222/`。
fn split_target(body: &str) -> Option<(Option<String>, String, Option<u16>)> {
    let body = body
        .strip_prefix("ssh://")
        .unwrap_or(body)
        .trim_end_matches('/');
    if body.is_empty() || body.starts_with('@') {
        return None;
    }
    let (addr, user) = match body.split_once('@') {
        Some((u, h)) if !u.is_empty() => (h, Some(u.to_string())),
        _ => (body, None),
    };
    if addr.is_empty() {
        return None;
    }
    if let Some(inner) = addr.strip_prefix('[') {
        let (h, rest) = match inner.split_once(']') {
            Some((h, rest)) => (h, rest),
            None => (inner.trim_end_matches(']'), ""),
        };
        if h.is_empty() {
            return None;
        }
        let port = rest.strip_prefix(':').and_then(|v| v.parse::<u16>().ok());
        return Some((user, format!("[{h}]"), port));
    }
    match addr.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            p.parse::<u16>().ok().map(|port| (user, h.to_string(), Some(port)))
        }
        _ if addr.ends_with(':') => None,
        _ => Some((user, addr.to_string(), None)),
    }
}

fn rand_byte() -> u8 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one("glass-ssh").to_le_bytes()[0]
}

// --------------------------------------------------------------- 配置

/// 登录脚本（Tabby 的 `LoginScript{expect, send, isRegex, optional}`）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoginScript {
    /// 要匹配的输出文本。
    pub expect: String,
    /// 匹配后发送的输入。
    pub send: String,
    pub is_regex: bool,
    /// 允许 expect 不匹配（不匹配也不算失败）。
    pub optional: bool,
}

/// 把路径转成可以安全塞进单引号里的 shell 参数（Tabby 用 `cd -- '<path>'`）。
pub fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// 登录后要自动送进 shell 的输入：cwd 与 Tabby 一样是敲一条 `cd -- '<path>'`。
pub fn startup_input(sess: &Session) -> Vec<u8> {
    let mut out = Vec::new();
    if !sess.cwd.trim().is_empty() {
        out.extend_from_slice(format!(" cd -- {}\r", shell_single_quote(sess.cwd.trim())).as_bytes());
    }
    if !sess.startup_command.trim().is_empty() {
        out.extend_from_slice(sess.startup_command.trim().as_bytes());
        out.push(b'\r');
    }
    out
}

/// 登录脚本匹配：返回这一批输出里应该发送的脚本内容（每个脚本只触发一次）。
pub fn login_script_matches(scripts: &[LoginScript], fired: &mut Vec<bool>, chunk: &str) -> Vec<String> {
    fired.resize(scripts.len(), false);
    let mut out = Vec::new();
    for (i, sc) in scripts.iter().enumerate() {
        if fired[i] || sc.expect.is_empty() {
            continue;
        }
        let hit = if sc.is_regex {
            // 逐行匹配（终端输出是多行的），非法表达式按不匹配处理
            match regex::RegexBuilder::new(&sc.expect).multi_line(true).build() {
                Ok(re) => re.is_match(chunk),
                Err(_) => false,
            }
        } else {
            chunk.contains(&sc.expect)
        };
        if hit {
            fired[i] = true;
            if !sc.send.is_empty() {
                let mut line = sc.send.clone();
                if !line.ends_with('\n') {
                    line.push('\n');
                }
                out.push(line);
            }
        }
    }
    out
}

/// 端口转发类型（Tabby 的 `PortForwardType`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortForwardType {
    /// -L：本地监听，经 SSH 转到目标。
    #[default]
    Local,
    /// -R：远端监听，回到本地目标。
    Remote,
    /// -D：本地 SOCKS5 动态代理。
    Dynamic,
}

/// 一条端口转发（Tabby 的 `ForwardedPortConfig`）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ForwardedPort {
    pub ptype: PortForwardType,
    /// 监听地址（Local 是本机、Remote 是远端）。
    pub host: String,
    pub port: u16,
    /// 目标地址与端口。
    pub target_address: String,
    pub target_port: u16,
    pub description: String,
}

/// 解析 OpenSSH 风格的转发串：
/// `-L [bind:]bind_port:host:port`、`-R [bind:]bind_port:host:port`、`-D [bind:]port`。
pub fn parse_forwarded(spec: &str) -> Option<ForwardedPort> {
    let spec = spec.trim();
    let (ptype, rest) = match spec.split_once(':') {
        Some(("L", r)) => (PortForwardType::Local, r),
        Some(("R", r)) => (PortForwardType::Remote, r),
        Some(("D", r)) => (PortForwardType::Dynamic, r),
        Some(("l", r)) => (PortForwardType::Local, r),
        Some(("r", r)) => (PortForwardType::Remote, r),
        Some(("d", r)) => (PortForwardType::Dynamic, r),
        _ => (PortForwardType::Local, spec),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let mut f = ForwardedPort { ptype, host: "127.0.0.1".into(), ..Default::default() };
    match ptype {
        PortForwardType::Dynamic => match parts.len() {
            1 => f.port = parts[0].parse().ok()?,
            2 => {
                f.host = parts[0].to_string();
                f.port = parts[1].parse().ok()?;
            }
            _ => return None,
        },
        _ => match parts.len() {
            3 => {
                f.port = parts[0].parse().ok()?;
                f.target_address = parts[1].to_string();
                f.target_port = parts[2].parse().ok()?;
            }
            4 => {
                f.host = parts[0].to_string();
                f.port = parts[1].parse().ok()?;
                f.target_address = parts[2].to_string();
                f.target_port = parts[3].parse().ok()?;
            }
            _ => return None,
        },
    }
    if f.port == 0 {
        return None;
    }
    Some(f)
}

impl ForwardedPort {
    /// 回写成 OpenSSH 风格的字符串（表单编辑时用作初值）。
    pub fn to_spec(&self) -> String {
        let kind = match self.ptype {
            PortForwardType::Local => "L",
            PortForwardType::Remote => "R",
            PortForwardType::Dynamic => "D",
        };
        match self.ptype {
            PortForwardType::Dynamic => format!("{kind}:{}:{}", self.host, self.port),
            _ => format!(
                "{kind}:{}:{}:{}:{}",
                self.host, self.port, self.target_address, self.target_port
            ),
        }
    }
}

/// Tabby 明确拒绝带 shell 元字符的 proxyCommand（`ssh.ts:399-403`），照抄。
pub fn check_proxy_command(cmd: &str) -> Result<(), String> {
    for bad in ["&&", "||", ";", "|", "`", "$(", ">", "<", "\n"] {
        if cmd.contains(bad) {
            return Err(format!("proxyCommand 不允许包含 {bad}；请只写一条可执行程序及其参数"));
        }
    }
    Ok(())
}

/// proxyCommand 拆成程序 + 参数（不经过 shell）。
pub fn split_command(cmd: &str) -> (String, Vec<String>) {
    let mut it = cmd.split_whitespace();
    let prog = it.next().unwrap_or_default().to_string();
    (prog, it.map(|s| s.to_string()).collect())
}

/// 分组默认值：会话里留空的字段用这里的（Tabby 的 `ProfileGroup.defaults`）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupDefaults {
    pub user: String,
    /// 0 表示不覆盖。
    pub port: u16,
    pub key_path: String,
    pub auth: AuthMethod,
    pub startup_command: String,
    /// 0 表示不覆盖。
    pub color: u32,
}

/// 配置文件分组，可嵌套（Tabby 的 ProfileGroup：id / parentGroupId / icon / color / defaults）。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileGroup {
    pub id: String,
    /// 父分组 id，空 = 顶层。
    pub parent: String,
    pub name: String,
    pub icon: String,
    pub color: u32,
    pub defaults: GroupDefaults,
}

impl Default for ProfileGroup {
    fn default() -> Self {
        Self {
            id: String::new(),
            parent: String::new(),
            name: String::new(),
            icon: String::new(),
            color: 0,
            defaults: GroupDefaults::default(),
        }
    }
}

/// 树里的一行；扁平化之后渲染和测试都简单。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRow {
    Group { id: String, title: String, depth: usize, collapsed: bool, count: usize },
    Profile { index: usize, depth: usize },
}

/// 沿父链合并组默认值（越靠近会话的组越优先）。
pub fn inherited_defaults(groups: &[ProfileGroup], group_id: &str) -> GroupDefaults {
    let mut chain: Vec<&ProfileGroup> = Vec::new();
    let mut cur = group_id.to_string();
    while let Some(g) = groups.iter().find(|g| g.id == cur) {
        chain.push(g);
        if g.parent.is_empty() || chain.len() > 32 {
            break;
        }
        cur = g.parent.clone();
    }
    let mut out = GroupDefaults::default();
    for g in chain.iter().rev() {
        let d = &g.defaults;
        if !d.user.is_empty() {
            out.user = d.user.clone();
        }
        if d.port != 0 {
            out.port = d.port;
        }
        if !d.key_path.is_empty() {
            out.key_path = d.key_path.clone();
        }
        if d.auth != AuthMethod::Auto {
            out.auth = d.auth;
        }
        if !d.startup_command.is_empty() {
            out.startup_command = d.startup_command.clone();
        }
        if d.color != 0 {
            out.color = d.color;
        }
    }
    out
}

/// 把组默认值套到会话上：会话里已经填了的字段保持不变。
pub fn apply_group_defaults(groups: &[ProfileGroup], sess: &Session) -> Session {
    let d = inherited_defaults(groups, &sess.group);
    let mut out = sess.clone();
    if out.user.is_empty() {
        out.user = d.user;
    }
    // 组里没设就保持 0（=「没指定」），别在这里填 22：
    // 填了之后 ssh.default_port 这条设置永远轮不到，改默认端口毫无反应。
    if out.port == 0 {
        out.port = d.port;
    }
    if out.key_path.is_empty() {
        out.key_path = d.key_path;
    }
    if out.auth == AuthMethod::Auto && d.auth != AuthMethod::Auto {
        out.auth = d.auth;
    }
    if out.startup_command.is_empty() {
        out.startup_command = d.startup_command;
    }
    if out.color == 0 {
        out.color = d.color;
    }
    if out.name.is_empty() {
        out.name = out.target();
    }
    out
}

/// 算法偏好（Tabby 的 `profile.options.algorithms`）。空列表 = 完全用 russh 默认顺序。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlgorithmPrefs {
    pub kex: Vec<String>,
    pub cipher: Vec<String>,
    pub mac: Vec<String>,
    pub host_key: Vec<String>,
    pub compression: Vec<String>,
}

impl AlgorithmPrefs {
    /// 表单按序号读写五个列表：0 kex、1 cipher、2 mac、3 host key、4 compression。
    pub fn list(&self, idx: usize) -> &Vec<String> {
        match idx {
            0 => &self.kex,
            1 => &self.cipher,
            2 => &self.mac,
            3 => &self.host_key,
            _ => &self.compression,
        }
    }

    pub fn set(&mut self, idx: usize, v: Vec<String>) {
        match idx {
            0 => self.kex = v,
            1 => self.cipher = v,
            2 => self.mac = v,
            3 => self.host_key = v,
            _ => self.compression = v,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.kex.is_empty()
            && self.cipher.is_empty()
            && self.mac.is_empty()
            && self.host_key.is_empty()
            && self.compression.is_empty()
    }
}

/// 解析 jumpHost：Tabby 存的是配置文件 id；这里同时兼容 `user@host:port` 直接写地址。
pub fn resolve_jump(
    spec: &str,
    sessions: &[Session],
    default_port: u16,
    default_user: &str,
) -> Option<Session> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    if let Some(existing) = sessions.iter().find(|x| x.id == spec) {
        return Some(existing.clone());
    }
    Session::parse_quick(spec, default_port, default_user)
}

/// 把 DISPLAY 记法换成本地 X server 的 TCP 地址：`:0`/`host:0` → `host:6000+screen`。
/// 已经写成 `host:6000` 的按字面端口处理（与 OpenSSH 的两种写法一致）。
pub fn x11_socket_addr(display: &str) -> Option<(String, u16)> {
    let d = display.trim();
    let d = if d.is_empty() { "localhost:0" } else { d };
    let (host, rest) = d.split_once(':')?;
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    let n: u16 = rest.split('.').next()?.parse().ok()?;
    // 小于 6000 视为 display/screen 号
    let port = if n < 6000 { 6000 + n } else { n };
    Some((host.to_string(), port))
}

/// 本地 agent 地址：显式配置优先，其次 Windows 的 Pageant/OpenSSH 命名管道，最后 $SSH_AUTH_SOCK。
pub fn agent_endpoint(cfg_path: &str) -> Option<String> {
    let p = cfg_path.trim();
    if !p.is_empty() {
        return Some(p.to_string());
    }
    #[cfg(windows)]
    {
        return Some(r"\\.\pipe\openssh-ssh-agent".to_string());
    }
    #[cfg(not(windows))]
    {
        std::env::var("SSH_AUTH_SOCK").ok().filter(|v| !v.trim().is_empty())
    }
}

/// 每配置文件的连接时序：0 表示沿用全局（Tabby 的 profile → config 回退）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveSshTiming {
    pub connect_timeout_secs: u64,
    pub keepalive_secs: u64,
    pub keepalive_count_max: u32,
}

pub fn effective_timing(sess: &Session, global: &SshSettings) -> EffectiveSshTiming {
    EffectiveSshTiming {
        connect_timeout_secs: if sess.ready_timeout_ms > 0 {
            (sess.ready_timeout_ms / 1000).max(1)
        } else {
            global.connect_timeout_secs.max(1)
        },
        // 0 = 关闭保活（设置页就是这么标的）。之前 .max(1) 把它变成「每 1 秒发一次」，
        // 「关闭」这个选项根本不存在。
        keepalive_secs: if sess.keepalive_interval_ms > 0 {
            (sess.keepalive_interval_ms / 1000).max(1)
        } else {
            global.keepalive_secs
        },
        keepalive_count_max: if sess.keepalive_count_max > 0 { sess.keepalive_count_max } else { 3 },
    }
}

/// 关闭标签前是否需要确认（Tabby：profile 覆盖全局）。
pub fn should_warn_on_close(sess: &Session, global: bool) -> bool {
    sess.warn_on_close.unwrap_or(global)
}

/// 用组名找分组，没有就建一个（Tabby 在配置文件表单里用 typeahead，
/// 这里等价：输入新名字即创建分组）。返回分组 id。
pub fn ensure_group(groups: &mut Vec<ProfileGroup>, name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return String::new();
    }
    if let Some(g) = groups.iter().find(|g| g.name == name) {
        return g.id.clone();
    }
    let id = format!("g-{}", name.to_lowercase().replace(' ', "-"));
    groups.push(ProfileGroup { id: id.clone(), name: name.to_string(), ..Default::default() });
    id
}

/// 分组 id → 显示名（不存在的 id 原样返回，兼容手写的配置）。
pub fn group_title(groups: &[ProfileGroup], id: &str) -> String {
    group_display_name(groups, id)
}

fn group_display_name(groups: &[ProfileGroup], id: &str) -> String {
    match groups.iter().find(|g| g.id == id) {
        Some(g) => g.name.clone(),
        // 会话里写了组名但组不存在时，按 Tabby 的做法当成同名虚拟分组
        None => id.to_string(),
    }
}

fn count_in(sub: &str, sessions: &[Session], groups: &[ProfileGroup]) -> usize {
    let child_ids: Vec<String> = groups.iter().filter(|g| g.parent == sub).map(|g| g.id.clone()).collect();
    let mut n = sessions.iter().filter(|s| s.group == sub && !s.is_template).count();
    for c in child_ids {
        n += count_in(&c, sessions, groups);
    }
    n
}

fn walk(
    id: &str,
    depth: usize,
    sessions: &[Session],
    groups: &[ProfileGroup],
    collapsed: &std::collections::BTreeSet<String>,
    rows: &mut Vec<TreeRow>,
) {
    let is_root = id.is_empty();
    let title = if is_root { String::new() } else { group_display_name(groups, id) };
    let mine: Vec<usize> = sessions
        .iter()
        .enumerate()
        .filter(|(_, s)| s.group == id && !s.is_template)
        .map(|(i, _)| i)
        .collect();
    if !is_root {
        let fold = collapsed.contains(id);
        rows.push(TreeRow::Group {
            id: id.to_string(),
            title,
            depth,
            collapsed: fold,
            count: count_in(id, sessions, groups),
        });
        if fold {
            return;
        }
    }
    let mut sorted = mine;
    sorted.sort_by_key(|i| sessions[*i].name.to_lowercase());
    for i in sorted {
        rows.push(TreeRow::Profile { index: i, depth: if is_root { 0 } else { depth + 1 } });
    }
    if is_root {
        // 顶层分组由调用方逐个走一遍，这里只输出无分组会话，避免子树重复
        return;
    }
    let mut subs: Vec<&ProfileGroup> = groups.iter().filter(|g| g.parent == id).collect();
    subs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    for g in subs {
        let gid = g.id.clone();
        walk(&gid, depth + 1, sessions, groups, collapsed, rows);
    }
}

/// 配置文件树（Tabby 的 profileTree：递归分组 + 组内会话按名字排序）。
///
/// * `filter` 非空时退化成扁平的“筛选结果”列表，和 Tabby 一致。
/// * `collapsed` 里的分组 id 会被折叠，不输出其子组与会话。
pub fn profile_tree(
    sessions: &[Session],
    groups: &[ProfileGroup],
    filter: &str,
    collapsed: &std::collections::BTreeSet<String>,
) -> Vec<TreeRow> {
    let q = filter.trim().to_lowercase();
    if !q.is_empty() {
        let mut hits: Vec<usize> = sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                if s.is_template {
                    return false;
                }
                let gname = group_display_name(groups, &s.group).to_lowercase();
                s.name.to_lowercase().contains(&q)
                    || s.host.to_lowercase().contains(&q)
                    || s.user.to_lowercase().contains(&q)
                    || gname.contains(&q)
            })
            .map(|(i, _)| i)
            .collect();
        hits.sort_by_key(|i| sessions[*i].name.to_lowercase());
        let mut rows = vec![TreeRow::Group {
            id: "\u{1}filter".into(),
            title: "筛选结果".into(),
            depth: 0,
            collapsed: false,
            count: hits.len(),
        }];
        rows.extend(hits.into_iter().map(|i| TreeRow::Profile { index: i, depth: 1 }));
        return rows;
    }

    let mut rows: Vec<TreeRow> = Vec::new();
    let mut roots: Vec<&ProfileGroup> = groups.iter().filter(|g| g.parent.is_empty()).collect();
    roots.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    for g in roots {
        let gid = g.id.clone();
        walk(&gid, 0, sessions, groups, collapsed, &mut rows);
    }
    // 无分组会话直接挂在根上
    walk("", 0, sessions, groups, collapsed, &mut rows);
    // 会话引用了不存在的分组 id：补成虚拟分组
    let mut virtual_ids: Vec<String> = sessions
        .iter()
        .map(|s| s.group.clone())
        .filter(|g| !g.is_empty() && !groups.iter().any(|x| &x.id == g))
        .collect();
    virtual_ids.sort();
    virtual_ids.dedup();
    for vid in virtual_ids {
        walk(&vid, 0, sessions, groups, collapsed, &mut rows);
    }
    rows
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub settings: Settings,
    pub sessions: Vec<Session>,
    /// 配置文件分组（Tabby 的 ProfileGroup 列表）。
    pub groups: Vec<ProfileGroup>,
    pub custom_themes: Vec<ThemeSpec>,
    /// key = 口令条目名，value = base64(DPAPI)。
    pub secrets: BTreeMap<String, String>,
    /// 可编辑热键（Tabby 的 hotkeys 段）：动作 id → 按键序列列表。
    /// 序列用空格分隔，例如 ["Ctrl-Alt-T Ctrl-Alt-C"]。
    pub hotkeys: BTreeMap<String, Vec<String>>,
}

/// 配置版本迁移链（Tabby 的 config.service.ts 迁移）。
/// 返回是否做了改动；每一步都把 version 往前抬一格，老字段改名不丢数据。
pub fn migrate(doc: &mut toml::Value) -> bool {
    let mut changed = false;
    let version = doc.get("version").and_then(|v| v.as_integer()).unwrap_or(0);
    if version < 1 {
        // v0 → v1：补 version 字段
        if let Some(tbl) = doc.as_table_mut() {
            tbl.insert("version".into(), toml::Value::Integer(1));
            changed = true;
        }
    }
    if version < 2 {
        // v1 → v2：液态玻璃时代的设置项直接丢掉（现在是经典不透明外观）
        if let Some(settings) = doc.get_mut("settings").and_then(|v| v.as_table_mut()) {
            for dead in ["backdrop", "glass", "translucency"] {
                if settings.remove(dead).is_some() {
                    changed = true;
                }
            }
        }
    }
    if version < 3 {
        // v2 → v3：单私钥 key_path 迁成 private_keys 列表
        if let Some(list) = doc.get_mut("sessions").and_then(|v| v.as_array_mut()) {
            for item in list.iter_mut() {
                let Some(tbl) = item.as_table_mut() else { continue };
                let has_list = tbl.contains_key("private_keys");
                if !has_list {
                    let key = tbl
                        .get("key_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let arr: Vec<toml::Value> = if key.is_empty() {
                        Vec::new()
                    } else {
                        vec![toml::Value::String(key)]
                    };
                    tbl.insert("private_keys".into(), toml::Value::Array(arr));
                    changed = true;
                }
            }
        }
    }
    if version < 4 {
        // v3 → v4：终端预览演示页删掉了，内置那条空主机配置现在是真正的本机终端
        if let Some(list) = doc.get_mut("sessions").and_then(|v| v.as_array_mut()) {
            for item in list.iter_mut() {
                let Some(tbl) = item.as_table_mut() else { continue };
                let id = tbl.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                let name = tbl.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                if id == "s-welcome" && name.contains("终端预览") {
                    tbl.insert("name".into(), toml::Value::String("本机终端".into()));
                    if !tbl.contains_key("local_shell") {
                        tbl.insert("local_shell".into(), toml::Value::String(String::new()));
                    }
                    changed = true;
                }
            }
        }
    }
    if version < 5 {
        // v4 → v5：终端字号出厂值 14 → 22、状态栏默认改为关闭。
        // 只动「仍是旧出厂值」的配置，用户自己调过的不碰。
        if let Some(settings) = doc.get_mut("settings").and_then(|v| v.as_table_mut()) {
            // 字段名是 fonts（Settings::fonts）。写成 "font" 时这个分支永远不命中，
            // 上一版的字号迁移实际上完全没生效。
            if let Some(font) = settings.get_mut("fonts").and_then(|v| v.as_table_mut()) {
                if font.get("term_size").and_then(|v| v.as_float()) == Some(14.0) {
                    font.insert("term_size".into(), toml::Value::Float(22.0));
                    changed = true;
                }
            }
            if let Some(ui) = settings.get_mut("ui").and_then(|v| v.as_table_mut()) {
                if ui.get("status_bar").and_then(|v| v.as_bool()) == Some(true) {
                    ui.insert("status_bar".into(), toml::Value::Boolean(false));
                    changed = true;
                }
            }
        }
    }
    if changed {
        if let Some(tbl) = doc.as_table_mut() {
            tbl.insert("version".into(), toml::Value::Integer(CONFIG_VERSION as i64));
        }
    }
    changed
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 1,
            settings: Settings::default(),
            groups: Vec::new(),
            sessions: demo_sessions(),
            custom_themes: Vec::new(),
            secrets: BTreeMap::new(),
            hotkeys: BTreeMap::new(),
        }
    }
}

fn demo_sessions() -> Vec<Session> {
    vec![Session {
        disable_dynamic_title: false,
        ready_timeout_ms: 0,
        keepalive_interval_ms: 0,
        keepalive_count_max: 0,
        skip_banner: false,
        cwd: String::new(),
        remember_cwd: false,
        login_scripts: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        x11_forwarding: false,
        agent_forwarding: false,
        algorithms: AlgorithmPrefs::default(),
        warn_on_close: None,
        behavior_on_end: SessionEnd::default(),
        id: "s-welcome".into(),
        name: "本机终端".into(),
        host: String::new(),
        // 空 = 用设置里的默认本机 shell（装了就优先最新版 PowerShell）
        local_shell: String::new(),
        port: 22,
        user: String::new(),
        group: "示例".into(),
        color: 0x61afef,
        favorite: true,
        startup_command: String::new(),
        key_path: String::new(),
        private_keys: Vec::new(),
        auth: AuthMethod::default(),
        save_password: false,
        last_used: 0,
        layout: String::new(),
        reuse_session: true,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        icon: String::new(),
        weight: 0,
        is_template: false,
    }]
}

pub fn password_key(session_id: &str) -> String {
    format!("pwd:{session_id}")
}

pub fn passphrase_key(session_id: &str) -> String {
    format!("kpp:{session_id}")
}

impl AppConfig {
    /// 解析 TOML 并跑迁移链，是所有读取入口的唯一路径。
    pub fn parse_toml(text: &str) -> Result<AppConfig, String> {
        let mut value: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
        let changed = migrate(&mut value);
        let mut cfg: AppConfig = value.try_into().map_err(|e| e.to_string())?;
        if changed {
            cfg.version = CONFIG_VERSION;
        }
        Ok(cfg)
    }

    pub fn load() -> (AppConfig, Option<String>) {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match Self::parse_toml(&text) {
                Ok(cfg) => (cfg, None),
                Err(e) => (AppConfig::default(), Some(format!("配置文件解析失败，已使用默认设置：{e}"))),
            },
            Err(_) => (AppConfig::default(), None),
        }
    }

    /// 序列化成 TOML 原文（设置页的“原始配置文件”用）。
    pub fn to_toml_string(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// 用 TOML 原文整体替换当前配置；语法或类型错误返回可读信息。
    pub fn clone_from_toml(&mut self, text: &str) -> Result<(), String> {
        let mut value: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
        let _ = migrate(&mut value);
        let parsed: AppConfig = value.try_into().map_err(|e| e.to_string())?;
        let _unused: AppConfig = toml::from_str(text).map_err(|e| format!("{e}"))?;
        *self = parsed;
        Ok(())
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        match std::fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e.into())
            }
        }
    }

    pub fn set_secret(&mut self, key: &str, value: &str) -> anyhow::Result<()> {
        if value.is_empty() {
            self.secrets.remove(key);
            return Ok(());
        }
        let blob = crate::win::protect(value.as_bytes())?;
        self.secrets.insert(key.to_string(), base64_encode(&blob));
        Ok(())
    }

    pub fn secret(&self, key: &str) -> Option<String> {
        let raw = base64_decode(self.secrets.get(key)?).ok()?;
        crate::win::unprotect(&raw).ok().map(|v| String::from_utf8_lossy(&v).into_owned())
    }
}

pub fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn base64_decode(s: &str) -> anyhow::Result<Vec<u8>> {
    use base64::Engine;
    Ok(base64::engine::general_purpose::STANDARD.decode(s.as_bytes())?)
}
