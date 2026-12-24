//! 应用状态与逻辑（绘制在 ui.rs）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

/// 进程 main() 入口时刻（毫秒），用于统计启动耗时。
static APP_START: AtomicU64 = AtomicU64::new(0);

/// 在 main() 最开头调用。
pub fn mark_start() {
    APP_START.store(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        Ordering::Relaxed,
    );
}

pub fn since_start() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    now.saturating_sub(APP_START.load(Ordering::Relaxed))
}

pub fn mark(stage: &str) {
    log::info!("[启动] {stage}: 累计 {} ms", since_start());
}

use egui::{Color32, Context};

use crate::config::*;
use crate::fonts::FontEngine;
use crate::chrome::Icons;
use crate::chrome::Skin;
use crate::shells::ShellKind;
use crate::ssh::{self, AskKind, ConnState, HostKeyAnswer, SshEvent};
use crate::term::vt::TermEvent;
use crate::term::Term;
use crate::theme::{self, ChromeTuning, Palette, ThemeSpec};

pub struct Tab {
    pub id: usize,
    pub session: Session,
    pub preview: bool,
    pub term: Term,
    /// 手动改过的标签名（Tabby 的 customTitle）。
    pub custom_title: Option<String>,
    /// 固定标签：批量关闭时跳过（Tabby 的 pinned）。
    pub pinned: bool,
    /// 本标签是分屏组的宿主（Tabby 的 SplitTabComponent）；组内其余面板不占标签位。
    pub split: Option<SplitGroup>,
    /// 属于哪个分屏组（宿主标签 id）；Some 表示这是一个面板，标签栏里隐藏。
    pub in_group: Option<usize>,
    /// 这是一个起始页标签（Tabby 的 start-page，不是终端）。
    pub start_page: bool,
    /// 用户已经点掉「已断开」提示卡片，不再重复弹出。
    pub notice_ack: bool,
}

/// 拖出去的那个窗口与主窗口之间共享的状态：
/// 主窗口每帧把画面/标题推进来，子窗口把键入送回，两边靠它解耦。
pub struct DetachShare {
    pub title: std::sync::Mutex<String>,
    pub lines: std::sync::Mutex<Vec<String>>,
    pub size: std::sync::Mutex<[f32; 2]>,
    /// 子窗口键入的字节，等主窗口下一帧送进连接
    pub input: std::sync::Mutex<Vec<u8>>,
    /// 子窗口里点了“收回”
    pub recall: std::sync::Mutex<bool>,
    /// 用户直接关掉了子窗口标题栏的 ×（不是点“收回”）。
    /// 不接这个信号的话，标签会永久停在“已分离”状态：主窗口不画它，
    /// Ctrl-Tab / Alt-N 又把它跳过，等于凭空消失。
    pub closed: std::sync::Mutex<bool>,
    /// 主终端当前的按键模式，保证独立窗口编码一致
    pub modes: std::sync::Mutex<crate::term::input::KeyModes>,
}

impl DetachShare {
    pub fn new() -> std::sync::Arc<DetachShare> {
        std::sync::Arc::new(DetachShare {
            title: std::sync::Mutex::new(String::new()),
            lines: std::sync::Mutex::new(Vec::new()),
            size: std::sync::Mutex::new([900.0, 600.0]),
            input: std::sync::Mutex::new(Vec::new()),
            recall: std::sync::Mutex::new(false),
            closed: std::sync::Mutex::new(false),
            modes: std::sync::Mutex::new(crate::term::input::KeyModes::default()),
        })
    }
}

/// 一个标签内的分屏树（Tabby 的 SplitTabComponent.root）。
pub struct SplitGroup {
    pub root: crate::split::Container,
    /// 当前聚焦的面板（Tabby 的 focusedTab）。
    pub focused: usize,
    /// 被单独最大化的面板（Tabby 的 pane-maximize）。
    pub maximized: Option<usize>,
}

impl SplitGroup {
    /// 实际要绘制的面板矩形：最大化时只画那一个。
    pub fn visible_rects(&self, rect: egui::Rect, gap: f32) -> Vec<(usize, egui::Rect)> {
        match self.maximized {
            Some(m) if self.root.tabs().contains(&m) => vec![(m, rect)],
            _ => self.root.rects(rect, gap),
        }
    }

    /// 方向导航；最大化时无处可去。
    pub fn nearest(&self, from: usize, side: crate::split::Side, rect: egui::Rect, gap: f32) -> Option<usize> {
        if self.maximized.is_some() {
            return None;
        }
        self.root.nearest_in_direction(from, side, rect, gap)
    }
}

/// 标签菜单项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabAct {
    Rename,
    Duplicate,
    CloseOthers,
    CloseLeft,
    CloseRight,
    Disconnect,
    Reconnect,
    Pin,
    NoColor,
    Blue,
    Green,
    Orange,
    Purple,
    Red,
    Yellow,
    /// 分屏：拆右/拆下/拆左/拆上（Tabby 的 terminal:splitRight 等）
    SplitRight,
    SplitBottom,
    SplitLeft,
    SplitTop,
    /// 放大当前面板（Tabby 的 pane-maximize）
    MaximizePane,
    /// 所有面板等分（Tabby 的 equalize）
    EqualizePanes,
    /// 只关掉当前面板（Tabby 的 close-pane）
    ClosePane,
    /// 把当前布局存成配置文件（Tabby 的 app:save-layout）
    SaveLayout,
    /// 在新窗口打开该标签 / 收回（Tabby 的 tabDrag + hostWindow）
    DetachWindow,
}

pub enum Prompt {
    HostKey {
        host: String,
        port: u16,
        algo: String,
        fingerprint: String,
        line: String,
        changed: bool,
        respond: Option<Sender<HostKeyAnswer>>,
    },
    Ask {
        title: String,
        prompt: String,
        echo: bool,
        value: String,
        respond: Option<Sender<String>>,
    },
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Overlay {
    None,
    Settings,
    NewSession,
    EditSession,
    /// 配置文件选择器 / 快速连接（Tabby 的 SelectorModalComponent）。
    Selector,
    /// 分组编辑对话框（Tabby 的 editProfileGroupModal）。
    EditGroup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppCmd {
    NewTab,
    /// 切到第 N 个标签（Tabby: Alt-1..9、Alt-0 是第 10 个）。
    SwitchTab(usize),
    CloseTab,
    NextTab,
    PrevTab,
    ToggleSidebar,
    Settings,
    Search,
    /// 复制当前选区（Tabby 的 terminal:copy）。
    Copy,
    /// 粘贴剪贴板（Tabby 的 terminal:paste）。
    Paste,
    /// 全选终端内容（Tabby 的 terminal:selectAll）。
    SelectAll,
    FontBigger,
    FontSmaller,
    FontReset,
    Reconnect,
    QuickConnect,
    /// F11 / Alt-Enter：全屏（Tabby 的 fullscreen）。
    ToggleFullscreen,
    /// 命令选择器（Tabby 的 command-selector）。
    CommandPalette,
    /// 打开起始页（Tabby 的 start-page）。
    StartPage,
    /// 关闭当前面板（Tabby 的 close-pane）。
    ClosePane,
    /// 保存当前分屏布局（Tabby 的 app:save-layout）。
    SaveLayout,
    /// 分屏：拆右/拆下/拆左/拆上（Tabby 的 terminal:splitRight 等）。
    Split(crate::split::Side),
    /// 面板方向导航（Tabby 的 pane-nav-right 等）。
    PaneNav(crate::split::Side),
    /// Ctrl-Alt-[ / ]：按顺序前后切换面板（Tabby 的 pane-nav-previous / -next）。
    PaneStep(i32),
    /// Ctrl-Alt-1..9：直接聚焦第 N 个面板（Tabby 的 pane-nav-1..9）。
    PaneGoto(usize),
    /// Ctrl-Alt-Enter：放大/还原当前面板（Tabby 的 pane-maximize）。
    PaneMaximize,
    /// 调整面板占比（Tabby 的 pane-increase/decrease-vertical|horizontal）。
    PaneResize(crate::split::Resize),
}

impl AppCmd {
    /// 热键动作 id → 命令（设置页与运行时共用一份表）。
    pub fn from_hotkey_id(id: &str) -> Option<AppCmd> {
        use crate::split::{Resize, Side};
        let cmd = match id {
            "app:new-tab" => AppCmd::NewTab,
            "app:close-tab" => AppCmd::CloseTab,
            "app:next-tab" => AppCmd::NextTab,
            "app:previous-tab" => AppCmd::PrevTab,
            "app:toggle-sidebar" => AppCmd::ToggleSidebar,
            "app:preferences" => AppCmd::Settings,
            "app:search" => AppCmd::Search,
            "app:copy" => AppCmd::Copy,
            "app:paste" => AppCmd::Paste,
            "app:select-all" => AppCmd::SelectAll,
            "app:reconnect" => AppCmd::Reconnect,
            "app:quick-connect" => AppCmd::QuickConnect,
            "app:command-selector" => AppCmd::CommandPalette,
            "app:open-start-page" => AppCmd::StartPage,
            "app:fullscreen" => AppCmd::ToggleFullscreen,
            "app:increase-font" => AppCmd::FontBigger,
            "app:decrease-font" => AppCmd::FontSmaller,
            "app:reset-font" => AppCmd::FontReset,
            "app:split-right" => AppCmd::Split(Side::Right),
            "app:split-bottom" => AppCmd::Split(Side::Bottom),
            "app:split-left" => AppCmd::Split(Side::Left),
            "app:split-top" => AppCmd::Split(Side::Top),
            "app:pane-nav-right" => AppCmd::PaneNav(Side::Right),
            "app:pane-nav-left" => AppCmd::PaneNav(Side::Left),
            "app:pane-nav-up" => AppCmd::PaneNav(Side::Top),
            "app:pane-nav-down" => AppCmd::PaneNav(Side::Bottom),
            "app:pane-nav-previous" => AppCmd::PaneStep(-1),
            "app:pane-nav-next" => AppCmd::PaneStep(1),
            "app:pane-maximize" => AppCmd::PaneMaximize,
            "app:pane-increase-horizontal" => AppCmd::PaneResize(Resize::H),
            "app:pane-decrease-horizontal" => AppCmd::PaneResize(Resize::DH),
            "app:pane-increase-vertical" => AppCmd::PaneResize(Resize::V),
            "app:pane-decrease-vertical" => AppCmd::PaneResize(Resize::DV),
            "app:close-pane" => AppCmd::ClosePane,
            "app:save-layout" => AppCmd::SaveLayout,
            _ => {
                if let Some(n) = id.strip_prefix("app:tab-") {
                    return n.parse::<usize>().ok().map(|n| AppCmd::SwitchTab(n.saturating_sub(1)));
                }
                if let Some(n) = id.strip_prefix("app:pane-nav-") {
                    return n.parse::<usize>().ok().map(|n| AppCmd::PaneGoto(n - 1));
                }
                return None;
            }
        };
        Some(cmd)
    }
}

/// 选择器里的一条可执行项（Tabby 的 selector 条目）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectorKind {
    /// 打开第 N 个配置文件。
    Profile(usize),
    /// 打开分组内全部配置文件。
    OpenGroup(String),
    /// 用自由输入做快速连接。
    QuickConnect(String),
    ManageProfiles,
    ClearRecents,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorEntry {
    pub label: String,
    /// 第二行说明（Tabby 的 description：主机、端口、用户）。
    pub sub: String,
    /// 分组标题，用于像 Tabby 那样按组渲染。
    pub group: String,
    /// 排序权重，小的在前（Tabby：快速连接 0、普通配置 1、内置 2）。
    pub weight: u8,
    /// 退格时回填到输入框的等价写法（Tabby 的 freeInputEquivalent）。
    pub free_input: String,
    pub kind: SelectorKind,
}


/// shell 自己报上来的标题如果就是它的可执行文件路径，对用户毫无信息量
/// （PowerShell 启动时正是这么干的），本机终端标签遇到这种标题要忽略掉。
fn looks_like_self_path(title: &str) -> bool {
    let t = title.trim().to_ascii_lowercase();
    if !t.starts_with(|c: char| c.is_ascii_alphabetic()) || !t[1..].starts_with(':') {
        return false;
    }
    let last = t.rsplit(['\\', '/']).next().unwrap_or("");
    matches!(last, "pwsh.exe" | "powershell.exe" | "cmd.exe" | "bash.exe" | "conhost.exe")
}

/// 选择器第二行：user@host:port；没有主机的配置是本机终端，显示具体 shell。
fn selector_sub(s: &crate::config::Session) -> String {
    if s.host.is_empty() {
        return match ShellKind::from_id(&s.local_shell) {
            Some(k) => format!("本机 · {}", k.label()),
            None => "本机 · 默认 shell".to_string(),
        };
    }
    let who = if s.user.is_empty() { s.host.clone() } else { format!("{}@{}", s.user, s.host) };
    format!("{who}:{}", if s.port == 0 { 22 } else { s.port })
}

/// 选择器条目：最近使用 + 分组内的配置文件 + 组内全部打开 + 快速连接 + 管理入口。
///
/// 排序规则与 Tabby 一致：权重 → 分组 → 名称。
pub fn selector_entries(
    sessions: &[crate::config::Session],
    groups: &[crate::config::ProfileGroup],
    query: &str,
    show_recent: usize,
) -> Vec<SelectorEntry> {
    let q = query.trim().to_lowercase();
    let gname = |id: &str| -> String {
        groups.iter().find(|g| g.id == id).map(|g| g.name.clone()).unwrap_or_else(|| id.to_string())
    };
    let matches = |i: &usize| -> bool {
        // 模板只用于“以此新建”，不进选择器（Tabby 的 isTemplate）
        if sessions[*i].is_template {
            return false;
        }
        if q.is_empty() {
            return true;
        }
        let s = &sessions[*i];
        s.name.to_lowercase().contains(&q)
            || s.host.to_lowercase().contains(&q)
            || s.user.to_lowercase().contains(&q)
            || gname(&s.group).to_lowercase().contains(&q)
    };
    let mut idx: Vec<usize> = (0..sessions.len()).filter(matches).collect();
    // Tabby 的选择器先按 weight 大的在前，再按 分组名 / 名称
    idx.sort_by_key(|i| (
        -sessions[*i].weight,
        gname(&sessions[*i].group).to_lowercase(),
        sessions[*i].name.to_lowercase(),
    ));

    let mut out: Vec<SelectorEntry> = Vec::new();

    // 最近使用（Tabby: showRecentProfiles，默认 3 条；有过滤条件时不显示）
    if q.is_empty() && show_recent > 0 {
        let mut recent: Vec<usize> = idx.iter().copied().filter(|i| sessions[*i].last_used > 0).collect();
        recent.sort_by_key(|i| std::cmp::Reverse(sessions[*i].last_used));
        recent.truncate(show_recent);
        for i in recent {
            let s = &sessions[i];
            out.push(SelectorEntry {
                label: s.display(),
                sub: selector_sub(s),
                group: "最近使用".into(),
                weight: 0,
                free_input: format!("{}@{}:{}", s.user, s.host, s.port),
                kind: SelectorKind::Profile(i),
            });
        }
        if !out.is_empty() {
            out.push(SelectorEntry {
                label: "清除最近使用".into(),
                sub: String::new(),
                group: "最近使用".into(),
                weight: 0,
                free_input: String::new(),
                kind: SelectorKind::ClearRecents,
            });
        }
    }

    for i in &idx {
        let s = &sessions[*i];
        out.push(SelectorEntry {
            label: s.display(),
            sub: selector_sub(s),
            group: if s.group.is_empty() { "配置文件".into() } else { gname(&s.group) },
            weight: 1,
            free_input: format!("{}@{}:{}", s.user, s.host, s.port),
            kind: SelectorKind::Profile(*i),
        });
    }

    // 组内全部打开（Tabby：成员多于 1 的分组给一条 “Open all in group”）
    let mut gids: Vec<String> = groups.iter().map(|g| g.id.clone()).collect();
    gids.sort();
    for gid in gids {
        let n = sessions.iter().filter(|s| s.group == gid).count();
        if n > 1 && (q.is_empty() || gname(&gid).to_lowercase().contains(&q)) {
            out.push(SelectorEntry {
                label: format!("打开“{}”全部", gname(&gid)),
                sub: format!("{n} 个配置文件"),
                group: gname(&gid),
                weight: 1,
                free_input: String::new(),
                kind: SelectorKind::OpenGroup(gid),
            });
        }
    }

    // 快速连接：过滤词就是目标
    out.push(SelectorEntry {
        label: if q.is_empty() { "连接到地址…".into() } else { format!("连接到 {query}") },
        sub: "支持 ssh user@host -p 2222".into(),
        group: "快速连接".into(),
        weight: if q.is_empty() { 2 } else { 0 },
        free_input: query.to_string(),
        kind: SelectorKind::QuickConnect(query.trim().to_string()),
    });
    out.push(SelectorEntry {
        label: "管理配置文件".into(),
        sub: "新建 / 编辑 / 分组".into(),
        group: "快速连接".into(),
        weight: 3,
        free_input: String::new(),
        kind: SelectorKind::ManageProfiles,
    });

    // 权重 → 分组 → 插入顺序：分组内已经按名字排好，最近使用保持按时间倒序
    let mut indexed: Vec<(u8, String, usize, SelectorEntry)> =
        out.drain(..).enumerate().map(|(i, e)| (e.weight, e.group.clone(), i, e)).collect();
    indexed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
    indexed.into_iter().map(|(_, _, _, e)| e).collect()
}

/// 全局快捷键。终端区域遇到这些组合时不会写回远端。
///
/// 必须查**当前生效的**热键表（用户可改绑、可解绑），不能查默认表：
/// 查默认表会让解绑后的 Ctrl-Shift-R 仍被吞掉（哪都不去），
/// 又让改绑到 Ctrl-T 的命令执行的同时把 0x14 一起发给远端。
pub fn app_shortcut_in(
    map: &std::collections::BTreeMap<String, Vec<String>>,
    key: egui::Key,
    m: &egui::Modifiers,
) -> Option<AppCmd> {
    let ks = crate::hotkeys::keystroke(m, key);
    if ks.ends_with('?') {
        return None;
    }
    let id = crate::hotkeys::matching(map, std::slice::from_ref(&ks))?;
    AppCmd::from_hotkey_id(&id)
}


pub struct GlassSshApp {
    pub cfg: AppConfig,
    pub load_error: Option<String>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub fonts: FontEngine,
    pub skin: Skin,
    /// 原生窗口句柄，用于同步标题栏配色。
    pub hwnd: Option<isize>,
    /// 上一次写到系统标题栏的文本，避免每帧重复发送命令。
    pub last_title: String,
    /// 下一帧需要把焦点交给侧栏搜索框。
    pub focus_session_search: bool,
    /// 终端搜索栏刚被打开、需要抢一次键盘焦点的面板序号。
    pub focus_term_search: Option<usize>,
    /// 标签栏右侧图标与终端搜索栏内按钮的实际矩形：交互测试用它们定位，
    /// 不再写死像素（写死过一次，改一次布局就整片失效）。
    pub icon_rects: Vec<(String, egui::Rect)>,
    /// 会话表单的「高级选项」是否展开。默认收起：绝大多数人只填主机、端口、用户名、密码。
    pub form_advanced: bool,
    /// 主题/字体在本帧内变过：本帧结束时行缓存要用新样式重建一次。
    pub pending_invalidate: bool,
    pub overlay: Overlay,
    pub settings_page: usize,
    pub prompt: Option<Prompt>,
    /// 后到的确认框在这里排队，避免直接顶掉正在显示的那个。
    pub prompt_queue: Vec<Prompt>,
    /// 每次打开会话表单自增，用来把表单的滚动位置复位到顶部。
    pub form_epoch: u64,
    /// 端口输入框的文本草稿。直接绑 u16 的话「删空准备打新端口」会被立刻回填，
    /// 所以留一份草稿，换会话（editing.id 变了）时自动重置。
    pub port_draft: String,
    pub port_draft_for: String,
    /// 会话表单面板矩形，供溢出审计用。
    /// （之前只审计「面板在不在屏幕内」，字段横向撑出面板两次都没人发现。）
    pub session_panel_rect: Option<egui::Rect>,
    pub sidebar_query: String,
    /// 折叠的分组 id（Tabby 的 profileTree 折叠状态）。
    pub collapsed_groups: std::collections::BTreeSet<String>,
    /// 选择器输入框内容与当前高亮项。
    pub selector_query: String,
    pub selector_selected: usize,
    /// 打开中的标签菜单对应的标签下标（Tabby 的 tab options 菜单）。
    pub tab_menu: Option<usize>,
    pub tab_menu_anchor: Option<egui::Rect>,
    /// 菜单刚被打开，还剩几帧要忽略“点外面关闭”（按下与松开各一帧）。
    pub tab_menu_fresh: u8,
    /// 设置页“原始配置文件”里的文本与最近一次解析错误。
    pub config_text: String,
    pub config_error: Option<String>,
    /// 等待用户确认的多行粘贴：(标签下标, 文本)。
    pub paste_confirm: Option<(usize, String)>,
    /// 等待用户确认关闭的标签（Tabby 的 warnOnClose）。
    pub close_confirm: Option<usize>,
    /// 已发出的系统通知（Tabby 的 desktopNotifications）；测试里靠它断言。
    pub notifications: Vec<(String, String)>,
    /// 最近一次 Ctrl+点击要打开的链接（测试里只记录，不真开浏览器）。
    pub opened_link: Option<String>,
    /// 端口转发的编辑草稿（OpenSSH 风格字符串）。
    pub fwd_specs: Vec<String>,
    /// 正在重命名的标签下标。
    pub renaming: Option<usize>,
    pub rename_draft: String,
    /// 上次读到的配置文件修改时间（热重载用）。
    pub config_mtime: Option<std::time::SystemTime>,
    /// 全屏中且 tabsInFullscreen=false 时标签栏被隐藏（本帧记录，测试据此断言）。
    pub tab_bar_hidden: bool,
    /// 测试注入的窗口全屏状态；None 表示按真实 viewport 判断。
    pub fullscreen_hint: Option<bool>,
    /// 上一帧各标签矩形的下标（测试据此发起拖拽，不猜像素）。
    pub tab_rects: Vec<(usize, egui::Rect)>,
    /// 已拖出去独立成窗的标签 id（Tabby：标签离开原窗口的标签栏）。
    pub detached: Vec<usize>,
    pub detach_shares: Vec<(usize, std::sync::Arc<DetachShare>)>,
    /// 起始页里的快速连接输入。
    pub start_quick: String,
    /// 标签条与其左上角汉堡按钮的矩形（居中回归用）。
    pub tab_bar_rect: Option<egui::Rect>,
    /// 测试/审计缝：各主面板当帧的实际矩形
    pub sidebar_rect: Option<egui::Rect>,
    pub status_rect: Option<egui::Rect>,
    pub center_rect: Option<egui::Rect>,
    /// 测试/审计缝：分组对话框面板矩形
    pub group_panel_rect: Option<egui::Rect>,
    /// 测试/审计缝：选择器弹窗面板矩形
    pub selector_panel_rect: Option<egui::Rect>,
    /// 测试/审计缝：设置窗口面板矩形
    pub settings_panel_rect: Option<egui::Rect>,
    pub hamburger_rect: Option<egui::Rect>,
    /// 标签“…”菜单面板与其中每一行的矩形（溢出回归用）。
    pub menu_rect: Option<egui::Rect>,
    pub menu_item_rects: Vec<(String, egui::Rect)>,
    /// 图标浏览器里每个格子的矩形（溢出回归用）。
    pub icon_cell_rects: Vec<egui::Rect>,
    /// 测试/审计缝：新建会话表单里每个输入框的矩形（按 key 命名）
    pub form_fields: Vec<(String, egui::Rect)>,
    /// 测试/审计缝：表单内部的按钮（添加私钥/删除转发…）
    pub form_action_rects: Vec<(String, egui::Rect)>,
    /// 测试/审计缝：表单滚动区当前可见视口（不含底部按钮条）
    pub form_viewport: Option<egui::Rect>,
    /// 测试/审计缝：新建会话表单整个面板矩形，用于断言控件没有画到框外
    pub form_panel: Option<egui::Rect>,
    /// 测试/审计缝：表单底部按钮条（取消/删除/保存/保存并连接）
    pub form_btn_rects: Vec<(String, egui::Rect)>,
    /// 侧栏底部快速连接区各控件的位置（布局对齐回归用）。
    pub foot_rects: Vec<(String, egui::Rect)>,
    /// 测试/审计缝：侧栏搜索框当帧矩形
    pub search_rect: Option<egui::Rect>,
    /// 测试/审计缝：侧栏底部每一行的顶边（判断有没有排成两行/溢出）
    pub foot_row_tops: Vec<(String, f32)>,
    /// 起始页上各命令按钮的位置（测试按它点，不猜像素）。
    pub start_buttons: Vec<(String, egui::Rect)>,
    /// 探测到的本机 shell 缓存（探测要读注册表 + 翻目录，不能每帧来一遍）。
    pub local_shells: Vec<crate::shells::LocalShell>,
    /// 侧栏「本机终端」各行的命中矩形（与 start_buttons 同一套路，供点击与测试定位）。
    pub local_row_rects: Vec<(String, egui::Rect)>,
    pub quick: String,
    pub editing: Session,
    pub edit_target: Option<usize>,
    /// 最近三条提示。单槽会让「密码被拒」被随后的「已删除会话」直接顶掉，用户看不到真正失败的原因。
    pub status: Vec<(String, f64)>,
    pub maximized: bool,
    pub dirty: bool,
    pub last_save: f64,
    pub theme_draft: ThemeSpec,
    pub next_tab_id: usize,
    pub started: Instant,
    pub editing_password: String,
    pub editing_passphrase: String,
    /// 表单里“显示密码”开关（每次打开对话框重置为关）
    pub show_editing_password: bool,
    pub status_at: f64,
    pub theme_filter: String,
    pub theme_io: String,
    pub screen: egui::Rect,
    /// 上一帧各分屏面板的实际矩形（测试用，避免猜坐标）。
    pub pane_rects: Vec<(usize, egui::Rect)>,
    /// 生效中的热键（用户配置覆盖默认值）。
    pub hotkeys: std::collections::BTreeMap<String, Vec<String>>,
    /// 最近的按键序列（Tabby 的 lastKeystrokes，用于多键序列）。
    pub key_history: Vec<(String, f64)>,
    /// 设置页里正在录入热键的 (动作 id, 绑定序号)。
    pub hotkey_capture: Option<(String, Option<usize>)>,
    /// 命令选择器（Tabby 的 command-selector）。
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    /// 「把布局存为配置文件」的命名输入框。
    pub layout_naming: bool,
    /// 分组编辑草稿与目标 id（None = 新建）。
    pub group_draft: ProfileGroup,
    pub group_target: Option<String>,
    pub layout_draft: String,
    pub sized: bool,
    pub first_frame_logged: bool,
}

/// 独立窗口像素尺寸 → 终端行列（和主终端用同一份度量与内边距）。
pub fn grid_size_for(w: f32, h: f32, advance: f32, cell_h: f32, chrome_h: f32) -> (usize, usize) {
    let cols = (((w - 16.0) / advance.max(1.0)).floor() as usize).max(2);
    let rows = (((h - chrome_h) / cell_h.max(1.0)).floor() as usize).max(2);
    (cols, rows)
}

impl GlassSshApp {
    pub fn new(ctx: &Context, _storage: Option<&dyn eframe::Storage>) -> GlassSshApp {
        let t0 = std::time::Instant::now();
        let (cfg, load_error) = AppConfig::load();
        log::info!("[启动] 读配置 {} ms", t0.elapsed().as_millis());
        Self::with_config(ctx, cfg, load_error)
    }

    /// 用给定配置构造应用（测试可注入默认配置，不读磁盘也不写磁盘）。
    pub fn with_config(ctx: &Context, cfg: AppConfig, load_error: Option<String>) -> GlassSshApp {
        let t1 = std::time::Instant::now();
        let fonts = FontEngine::new();
        log::info!("[启动] 扫描系统字体 {} ms，{} 个家族", t1.elapsed().as_millis(), fonts.catalog.families.len());
        // 图标可用性判断与实际注册的字体共用同一份判断，避免两边不一致
        let icons = Icons::detect(fonts.catalog.has_icon_font());
        let tuning = tuning_of(&cfg.settings.chrome);
        let spec = pick_spec(&cfg, &cfg.settings.theme);
        let pal = Palette::from_spec(&spec, cfg.settings.appearance.override_dark(), tuning.style);
        let skin = Skin::new(pal, tuning, icons);

        let app0_hotkeys_placeholder = cfg.hotkeys.clone();
        let mut app = GlassSshApp {
            load_error,
            cfg,
            tabs: Vec::new(),
            active: 0,
            fonts,
            skin,
            hwnd: None,
            last_title: String::new(),
            focus_session_search: false,
            focus_term_search: None,
            icon_rects: Vec::new(),
            form_advanced: false,
            pending_invalidate: false,
            overlay: Overlay::None,
            settings_page: 0,
            prompt: None,
            prompt_queue: Vec::new(),
            form_epoch: 0,
            session_panel_rect: None,
            port_draft: String::new(),
            port_draft_for: String::new(),
            sidebar_query: String::new(),
            collapsed_groups: Default::default(),
            selector_query: String::new(),
            selector_selected: 0,
            tab_menu: None,
            tab_menu_anchor: None,
            tab_menu_fresh: 0,
            config_text: String::new(),
            config_error: None,
            paste_confirm: None,
            close_confirm: None,
            notifications: Vec::new(),
            opened_link: None,
            fwd_specs: Vec::new(),
            renaming: None,
            rename_draft: String::new(),
            config_mtime: std::fs::metadata(crate::config::config_path()).ok().and_then(|m| m.modified().ok()),
            tab_bar_hidden: false,
            fullscreen_hint: None,
            tab_rects: Vec::new(),
            detached: Vec::new(),
            detach_shares: Vec::new(),
            start_quick: String::new(),
            tab_bar_rect: None,
            sidebar_rect: None,
            status_rect: None,
            center_rect: None,
            group_panel_rect: None,
            selector_panel_rect: None,
            settings_panel_rect: None,
            hamburger_rect: None,
            menu_rect: None,
            menu_item_rects: Vec::new(),
            icon_cell_rects: Vec::new(),
            form_fields: Vec::new(),
            form_action_rects: Vec::new(),
            form_viewport: None,
            form_panel: None,
            form_btn_rects: Vec::new(),
            foot_rects: Vec::new(),
            search_rect: None,
            foot_row_tops: Vec::new(),
            start_buttons: Vec::new(),
            local_shells: crate::shells::detect(),
            local_row_rects: Vec::new(),
            quick: String::new(),
            editing: Session::default(),
            edit_target: None,
            status: Vec::new(),
            maximized: false,
            dirty: false,
            last_save: 0.0,
            theme_draft: spec,
            next_tab_id: 1,
            started: Instant::now(),
            editing_password: String::new(),
            editing_passphrase: String::new(),
            show_editing_password: false,
            status_at: 0.0,
            theme_filter: String::new(),
            theme_io: String::new(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0)),
            pane_rects: Vec::new(),
            hotkeys: crate::hotkeys::effective(&app0_hotkeys_placeholder),
            key_history: Vec::new(),
            hotkey_capture: None,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            layout_naming: false,
            group_draft: ProfileGroup::default(),
            group_target: None,
            layout_draft: String::new(),
            sized: false,
            first_frame_logged: false,
        };
        let t2 = std::time::Instant::now();
        app.fonts.apply(ctx, &app.cfg.settings.fonts);
        log::info!("[启动] 安装字体 {} ms", t2.elapsed().as_millis());
        app.apply_startup_page();
        if let Some(e) = app.load_error.take() {
            app.toast(e);
        }
        app
    }

    // ---------------------------------------------------------- 主题

    pub fn refresh_theme(&mut self, ctx: &Context) {
        let tuning = tuning_of(&self.cfg.settings.chrome);
        let spec = pick_spec(&self.cfg, &self.cfg.settings.theme);
        let force = self.cfg.settings.appearance.override_dark();
        let pal = Palette::from_spec(&spec, force, tuning.style);
        self.skin = Skin::new(pal, tuning, self.skin.icons);
        self.tuning_apply(ctx);
        for t in &mut self.tabs {
            t.term.invalidate();
        }
        self.pending_invalidate = true;
        self.theme_draft = spec;
        self.apply_caption_theme();
    }

    /// 原生标题栏跟随配色。
    pub fn apply_caption_theme(&mut self) {
        if let Some(hwnd) = self.hwnd {
            let (bg, fg) = self.skin.pal.caption_colors();
            crate::win::set_caption_theme(hwnd, self.skin.pal.dark, bg, fg);
        }
    }

    /// 切换深/浅色模式：优先换到同组里的对应主题，没有对应主题时只改界面明暗。
    pub fn set_appearance(&mut self, ctx: &Context, mode: AppearanceMode) {
        self.cfg.settings.appearance = mode;
        self.mark_dirty();
        let want_dark = match mode {
            AppearanceMode::Auto => None,
            AppearanceMode::Dark => Some(true),
            AppearanceMode::Light => Some(false),
        };
        if let Some(dark) = want_dark {
            let specs = self.theme_list();
            let cur = self.cfg.settings.theme.clone();
            let current = specs.iter().find(|s| s.id == cur).cloned().unwrap_or_else(|| specs[0].clone());
            if current.dark != dark {
                if let Some(pair) = theme::counterpart(&specs, &current, dark) {
                    self.cfg.settings.theme = pair.id;
                }
            }
        }
        self.refresh_theme(ctx);
    }

    pub fn tuning_apply(&mut self, ctx: &Context) {
        let t = self.skin.t;
        let pal = self.skin.pal.clone();
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            ctx.style_mut_of(theme, |style| pal.apply(style, t));
        }
        ctx.set_theme(if pal.dark { egui::Theme::Dark } else { egui::Theme::Light });
        // 应用背景特效设置
    }

    // ---------------------------------------------------------- 标签页

    /// 启动页设置生效：起始页 / 直接连某个目标 / 本机终端（Tabby 的 start-page）。
    pub fn apply_startup_page(&mut self) {
        // Tabby 的 profile 自动连接：指定了启动配置文件就先连它。
        // 找不到了（会话被删）就退回默认行为，不能因为一条陈旧配置卡在空白窗口。
        let want = self.cfg.settings.ui.startup_session.clone();
        if !want.is_empty() {
            if let Some(i) = self.cfg.sessions.iter().position(|s| s.id == want) {
                self.open_session(i);
                return;
            }
            log::warn!("[启动] startup_session={want} 对应的配置文件已不存在，回退默认启动行为");
        }
        if self.cfg.settings.ui.start_page {
            self.open_start_page();
            return;
        }
        self.open_default_local();
    }

    /// 起始页标签（Tabby 的 StartPageComponent：logo + 命令按钮 + 快速连接）。
    pub fn open_start_page(&mut self) {
        let term = Term::new(100, 30, &self.cfg.settings.terminal);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            session: Session { name: "起始页".into(), host: String::new(), ..Default::default() },
            preview: true,
            term,
            custom_title: None,
            pinned: false,
            split: None,
            in_group: None,
            start_page: true,
            notice_ack: false,
        });
        self.active = self.tabs.len() - 1;
    }

    /// 起始页被真正的会话顶掉时关掉它（Tabby 的 start-page 只在没有其它标签时占位）。
    pub fn drop_start_page(&mut self) {
        if let Some(i) = self.tabs.iter().position(|t| t.start_page) {
            self.tabs.remove(i);
            if !self.tabs.is_empty() {
                self.active = self.active.min(self.tabs.len() - 1);
            }
        }
    }

    /// 当前是否有浮层盖在主界面之上（设置、表单、确认框、菜单、调色板）。
    /// 终端要据此放弃滚轮处理：egui 的 smooth_scroll_delta 是全局的，
    /// 不挡的话打开设置滚一下，背后的终端也跟着翻历史。
    pub fn modal_up(&self) -> bool {
        self.overlay != Overlay::None
            || self.prompt.is_some()
            || !self.prompt_queue.is_empty()
            || self.tab_menu.is_some()
            || self.renaming.is_some()
            || self.paste_confirm.is_some()
            || self.close_confirm.is_some()
            || self.layout_naming
            || self.palette_open
    }

    pub fn is_start_page(&self, idx: usize) -> bool {
        self.tabs.get(idx).map(|t| t.start_page).unwrap_or(false)
    }

    /// 关闭起始页标签，没有其它标签时补一个本机终端（避免空窗口）。
    pub fn close_start_page(&mut self, ctx: &Context) {
        let a = self.active;
        if self.is_start_page(a) {
            self.tabs.remove(a);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
            if self.tabs.is_empty() {
                self.open_default_local();
            }
            let _ = ctx;
        }
    }

    /// 设置里指定的默认本机 shell；没配或那个没装就自动挑一个。
    pub fn default_shell_kind(&self) -> ShellKind {
        let want = ShellKind::from_id(&self.cfg.settings.local.default_shell);
        if let Some(k) = want {
            if self.local_shells.iter().any(|s| s.kind == k) {
                return k;
            }
        }
        // detect() 已按「最新版 PowerShell → 系统 PowerShell → cmd → Git Bash」排好
        self.local_shells
            .first()
            .map(|s| s.kind)
            .unwrap_or_else(crate::shells::default_kind)
    }

    /// 重新探测可用 shell（启动时一次，设置页里还能手动再来一遍）。
    pub fn refresh_local_shells(&mut self) {
        self.local_shells = crate::shells::detect();
    }

    /// 取某个 shell 的启动信息；缓存里找不到就重探一次（刚装完的情况）。
    fn cached_shell(&mut self, kind: ShellKind) -> Option<crate::shells::LocalShell> {
        if let Some(s) = self.local_shells.iter().find(|s| s.kind == kind) {
            return Some(s.clone());
        }
        self.refresh_local_shells();
        self.local_shells.iter().find(|s| s.kind == kind).cloned()
    }

    pub fn open_default_local(&mut self) {
        // 无头测试里不真的起进程：几百个用例各起一个 PowerShell 会把机器拖垮，
        // 而它们要的只是一个普通标签。真实 ConPTY 路径由 FASTERSSH_TEST_PTY=1 打开，
        // 见 tests_local.rs 里那几个会真的跑命令的用例。
        #[cfg(test)]
        if std::env::var_os("FASTERSSH_TEST_PTY").is_none() {
            self.open_blank("本机终端");
            return;
        }
        let kind = self.default_shell_kind();
        self.open_local(kind);
    }

    /// 测试用的空白标签：不启动进程，只用来构造多标签场景。
    #[cfg(test)]
    pub fn open_blank(&mut self, name: &str) {
        let mut term = Term::new(100, 30, &self.cfg.settings.terminal);
        term.want_focus = true;
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            session: Session { name: name.to_string(), host: String::new(), ..Default::default() },
            preview: true,
            term,
            custom_title: None,
            pinned: false,
            split: None,
            in_group: None,
            start_page: false,
            notice_ack: false,
        });
        self.active = self.tabs.len() - 1;
    }

    /// 本机终端标签：起一个真实的 ConPTY shell。
    pub fn open_local(&mut self, kind: ShellKind) {
        let mut session = Session {
            name: kind.label().to_string(),
            host: String::new(),
            local_shell: kind.id().to_string(),
            ..Default::default()
        };
        // 起始目录取全局设置；没设就用用户主目录
        let cwd = self.cfg.settings.local.cwd.trim().to_string();
        if !cwd.is_empty() {
            session.cwd = cwd;
        }
        let mut term = Term::new(100, 30, &self.cfg.settings.terminal);
        term.want_focus = true;
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            session,
            preview: false,
            term,
            custom_title: None,
            pinned: false,
            split: None,
            in_group: None,
            start_page: false,
            notice_ack: false,
        });
        let idx = self.tabs.len() - 1;
        self.active = idx;
        let s = self.tabs[idx].session.clone();
        self.connect_local(idx, &s);
    }

    /// 按配置文件开本机终端（空主机的配置文件走这条）。
    pub fn open_local_for(&mut self, session: &Session) {
        let kind = match ShellKind::from_id(&session.local_shell) {
            Some(k) if self.local_shells.iter().any(|s| s.kind == k) => k,
            _ => self.default_shell_kind(),
        };
        let mut s = session.clone();
        s.local_shell = kind.id().to_string();
        // 配置文件没写起始目录时回落到「设置 → 本机终端」里的全局目录，
        // 之前全局 cwd 只在 open_local 里生效，从配置文件打开就被静默忽略。
        if s.cwd.trim().is_empty() {
            s.cwd = self.cfg.settings.local.cwd.trim().to_string();
        }
        if s.name.is_empty() {
            s.name = kind.label().to_string();
        }
        let mut term = Term::new(100, 30, &self.cfg.settings.terminal);
        term.want_focus = true;
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            session: s.clone(),
            preview: false,
            term,
            custom_title: None,
            pinned: false,
            split: None,
            in_group: None,
            start_page: false,
            notice_ack: false,
        });
        let idx = self.tabs.len() - 1;
        self.active = idx;
        self.connect_local(idx, &s);
    }

    /// 起 ConPTY 并挂到指定标签上；失败就把原因写在终端画面里，不弹空标签。
    fn connect_local(&mut self, tab: usize, session: &Session) {
        if tab >= self.tabs.len() {
            return;
        }
        let kind = match ShellKind::from_id(&session.local_shell) {
            Some(k) if self.local_shells.iter().any(|s| s.kind == k) => k,
            _ => self.default_shell_kind(),
        };
        let shell = self.cached_shell(kind);
        let t = &mut self.tabs[tab];
        let Some(shell) = shell else {
            let msg = format!("没有检测到 {}，可能未安装或不在标准安装目录", kind.label());
            t.term.reset();
            t.term.state = ConnState::Failed(msg.clone());
            t.term.error = Some(msg.clone());
            t.term.vt.feed(format!("\r\n\u{1b}[31m{msg}\u{1b}[0m\r\n").as_bytes());
            return;
        };
        let (cols, rows) = (t.term.cols() as u32, t.term.rows() as u32);
        let cwd = {
            let raw = session.cwd.trim();
            if raw.is_empty() {
                None
            } else {
                Some(PathBuf::from(raw))
            }
        };
        match crate::local::spawn(&shell, cols, rows, cwd) {
            Ok((control, rx)) => {
                t.term.reset();
                t.term.attach(control, rx);
                t.term.login_scripts = Vec::new();
                t.term.scripts_fired = Vec::new();
                // cmd.exe 不认 Ctrl+L（那是 readline/PSReadLine 的绑定），
                // 右键菜单的「清屏」对它必须发 cls + 回车；其余 shell 用 Ctrl+L。
                t.term.clear_sequence =
                    Some(if kind == ShellKind::Cmd { b"cls\r".to_vec() } else { vec![0x0c] });
                t.session = session.clone();
                t.session.local_shell = kind.id().to_string();
                t.preview = false;
            }
            Err(e) => {
                t.term.reset();
                t.term.state = ConnState::Failed(e.clone());
                t.term.error = Some(e.clone());
                t.term.vt.feed(format!("\r\n\u{1b}[31m无法启动 {}\u{1b}[0m\r\n{e}\r\n", shell.label()).as_bytes());
            }
        }
    }

    pub fn open_session(&mut self, index: usize) {
        let Some(session) = self.effective_session(index) else { return };
        let layout = session.layout.clone();
        if session.host.is_empty() {
            // 没有主机 = 本机终端；带布局的配置文件仍要按布局铺开
            self.open_local_for(&session);
            if !layout.is_empty() {
                let idx = self.active;
                self.apply_layout_at(idx, &layout);
            }
            return;
        }
        let mut term = Term::new(100, 30, &self.cfg.settings.terminal);
        term.want_focus = true;
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            session: session.clone(),
            preview: false,
            term,
            custom_title: None,
            pinned: false,
            split: None,
            in_group: None,
            start_page: false,
            notice_ack: false,
        });
        let idx = self.tabs.len() - 1;
        self.active = idx;
        let layout = session.layout.clone();
        self.connect(idx, session);
        if let Some(s) = self.cfg.sessions.get_mut(index) {
            s.last_used = now_secs();
            self.mark_dirty();
        }
        // Tabby 的 splitLayoutProfiles：配置里存了布局就照着铺开
        if !layout.is_empty() {
            self.apply_layout_at(idx, &layout);
        }
    }

    pub fn open_quick(&mut self, input: &str) -> bool {
        let Some(mut s) = Session::parse_quick(input, self.cfg.settings.ssh.default_port, &self.cfg.settings.ssh.default_user) else {
            return false;
        };
        if self.cfg.sessions.iter().any(|x| x.host == s.host && x.port == s.port && x.user == s.user) {
            // 已存在，直接复用
            let i = self.cfg.sessions.iter().position(|x| x.host == s.host && x.port == s.port && x.user == s.user).unwrap();
            self.open_session(i);
            return true;
        }
        s.name = s.target();
        self.cfg.sessions.push(s.clone());
        let i = self.cfg.sessions.len() - 1;
        self.mark_dirty();
        self.open_session(i);
        true
    }

    // ---------------------------------------------------------- 热键（Tabby 的 hotkeys 段）

    /// 用户配置 + 默认值 → 生效表。
    pub fn refresh_hotkeys(&mut self) {
        self.hotkeys = crate::hotkeys::effective(&self.cfg.hotkeys);
    }

    /// 录入 / 修改某条绑定（slot=None 追加一条）。
    pub fn set_hotkey(&mut self, id: &str, slot: Option<usize>, keystrokes: String) {
        let list = self
            .cfg
            .hotkeys
            .entry(id.to_string())
            .or_insert_with(|| crate::hotkeys::bindings_of(&crate::hotkeys::defaults_map(), id));
        match slot {
            Some(i) if i < list.len() => list[i] = keystrokes,
            _ => list.push(keystrokes),
        }
        self.refresh_hotkeys();
        self.key_history.clear();
        self.mark_dirty();
    }

    /// 删掉一条绑定；全删完等于显式解绑（Tabby 里空列表就是不响应）。
    pub fn remove_hotkey(&mut self, id: &str, slot: usize) {
        let defaults = crate::hotkeys::bindings_of(&crate::hotkeys::defaults_map(), id);
        let list = self.cfg.hotkeys.entry(id.to_string()).or_insert(defaults);
        if slot < list.len() {
            list.remove(slot);
        }
        self.refresh_hotkeys();
        self.mark_dirty();
    }

    /// 单个动作恢复默认。
    pub fn reset_hotkey(&mut self, id: &str) {
        self.cfg.hotkeys.remove(id);
        self.refresh_hotkeys();
        self.mark_dirty();
    }

    /// 全部恢复默认。
    pub fn reset_all_hotkeys(&mut self) {
        self.cfg.hotkeys.clear();
        self.refresh_hotkeys();
        self.key_history.clear();
        self.mark_dirty();
    }

    /// 按键 → 命令：支持多键序列；录入模式下把按下的组合写回配置。
    pub fn hotkey_cmd(&mut self, key: egui::Key, m: &egui::Modifiers, now: f64) -> Option<AppCmd> {
        let ks = crate::hotkeys::keystroke(m, key);
        if ks.ends_with('?') {
            return None;
        }
        if let Some((id, slot)) = self.hotkey_capture.take() {
            self.set_hotkey(&id, slot, ks);
            return None;
        }
        // 1.5 秒前的按键不再算作序列的一部分（Tabby 的按键超时）
        self.key_history.retain(|(_, t)| now - t <= 1.5);
        self.key_history.push((ks.clone(), now));
        if self.key_history.len() > 4 {
            self.key_history.remove(0);
        }
        let hist: Vec<String> = self.key_history.iter().map(|(k, _)| k.clone()).collect();
        let id = crate::hotkeys::matching(&self.hotkeys, &hist)?;
        self.key_history.clear();
        AppCmd::from_hotkey_id(&id)
    }

    /// 命令选择器（Tabby 的 command-selector）里的候选项。
    pub fn palette_entries(&self, query: &str) -> Vec<(String, String)> {
        let q = query.trim().to_lowercase();
        crate::hotkeys::DEFAULTS
            .iter()
            .filter(|(id, label, _)| {
                q.is_empty() || label.to_lowercase().contains(&q) || id.to_lowercase().contains(&q)
            })
            .map(|(id, label, _)| ((*id).to_string(), (*label).to_string()))
            .collect()
    }

    /// 直接执行一个热键动作（命令选择器用）。
    pub fn run_hotkey(&mut self, ctx: &Context, id: &str) -> bool {
        let Some(cmd) = AppCmd::from_hotkey_id(id) else { return false };
        self.dispatch_cmd(ctx, cmd);
        true
    }

    // ---------------------------------------------------------- 分屏（Tabby 的 SplitTabComponent）

    // ------------------------------------------------- 拖出成窗（Tabby 的 tabDrag.service）

    pub fn is_detached(&self, tab_id: usize) -> bool {
        self.detached.contains(&tab_id)
    }

    pub fn detach_share(&self, tab_id: usize) -> Option<std::sync::Arc<DetachShare>> {
        self.detach_shares.iter().find(|(i, _)| *i == tab_id).map(|(_, sh)| sh.clone())
    }

    /// 把标签拖到独立窗口；起始页与分屏面板不参与。
    pub fn detach_tab(&mut self, idx: usize) -> bool {
        let Some(t) = self.tabs.get(idx) else { return false };
        if t.start_page || t.in_group.is_some() || self.is_detached(t.id) {
            return false;
        }
        let id = t.id;
        let share = DetachShare::new();
        *share.title.lock().unwrap() = self.tab_title(idx);
        self.detached.push(id);
        self.detach_shares.push((id, share));
        // 焦点交给组里剩下的可见标签
        if let Some(next) = self.visible_tabs().first().copied() {
            self.active = next.min(self.tabs.len().saturating_sub(1));
            if let Some(t) = self.tabs.get_mut(next) {
                t.term.want_focus = true;
            }
        }
        self.pending_invalidate = true;
        true
    }

    /// 收回独立窗口，标签回到标签栏。
    pub fn recall_tab(&mut self, tab_id: usize) -> bool {
        let before = self.detached.len();
        self.detached.retain(|i| *i != tab_id);
        self.detach_shares.retain(|(i, _)| *i != tab_id);
        if self.detached.len() != before {
            if let Some(idx) = self.tab_index(tab_id) {
                self.active = idx;
                self.tabs[idx].term.want_focus = true;
            }
            self.pending_invalidate = true;
            true
        } else {
            false
        }
    }

    /// 按 tab id 找标签下标。
    pub fn tab_index(&self, id: usize) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// 该标签所属分屏宿主的下标；不在组里返回 None。
    pub fn pane_host_index(&self, tab_idx: usize) -> Option<usize> {
        let t = self.tabs.get(tab_idx)?;
        let host = if t.split.is_some() { t.id } else { t.in_group? };
        self.tab_index(host)
    }

    /// 标签栏可见项：面板不单独占位（一个分屏标签 = 一组面板）。
    pub fn visible_tabs(&self) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.in_group.is_none() && !self.detached.contains(&t.id))
            .map(|(i, _)| i)
            .collect()
    }

    /// 组内面板的 tab id（按布局叶子顺序）。
    pub fn panes(&self, tab_idx: usize) -> Vec<usize> {
        match self.pane_host_index(tab_idx).and_then(|h| self.tabs.get(h)) {
            Some(t) => t.split.as_ref().map(|g| g.root.tabs()).unwrap_or_default(),
            None => Vec::new(),
        }
    }

    /// 聚焦某个面板：同步 self.active 和键盘焦点。
    pub fn focus_pane(&mut self, pane_id: usize) -> bool {
        let Some(idx) = self.tab_index(pane_id) else { return false };
        if let Some(h) = self.pane_host_index(idx) {
            if let Some(g) = self.tabs[h].split.as_mut() {
                g.focused = pane_id;
            }
        }
        self.active = idx;
        self.tabs[idx].term.want_focus = true;
        true
    }

    /// 把当前面板按方向再拆一刀（Tabby 的 terminal:splitRight / splitBottom / splitLeft / splitTop）。
    pub fn split_pane(&mut self, side: crate::split::Side) -> Option<usize> {
        let cur = self.active;
        let host = self.pane_host_index(cur).unwrap_or(cur);
        let host_id = self.tabs[host].id;
        let pane = self.tabs[cur].id;
        if self.tabs[host].split.is_none() {
            self.tabs[host].split = Some(SplitGroup {
                root: crate::split::Container::single(host_id),
                focused: host_id,
                maximized: None,
            });
        }
        let session = self.tabs[cur].session.clone();
        let preview = self.tabs[cur].preview;
        let mut term = Term::new(100, 30, &self.cfg.settings.terminal);
        term.want_focus = true;
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            session: session.clone(),
            preview,
            term,
            custom_title: None,
            pinned: false,
            split: None,
            in_group: Some(host_id),
            start_page: false,
            notice_ack: false,
        });
        let new_idx = self.tabs.len() - 1;
        if !preview && session.host.is_empty() {
            // 本机终端的面板再起一个 shell；起始页一类的占位标签不启动进程
            self.connect_local(new_idx, &session);
        } else if !preview {
            self.connect(new_idx, session.clone());
        }
        let ok = self.tabs[host]
            .split
            .as_mut()
            .map(|g| g.root.insert(crate::split::Item::Leaf(id), Some(pane), side))
            .unwrap_or(false);
        if !ok {
            self.tabs.remove(new_idx);
            self.tabs[host].split = None;
            return None;
        }
        self.focus_pane(id);
        Some(new_idx)
    }

    /// Ctrl-Alt-方向：把焦点移到该方向上最近的面板（Tabby 的 navigate）。
    pub fn pane_nav(&mut self, side: crate::split::Side) -> bool {
        let Some(h) = self.pane_host_index(self.active) else { return false };
        let from = self.tabs[self.active].id;
        let gap = crate::split::SPANNER;
        let target = self.tabs[h].split.as_ref().and_then(|g| g.nearest(from, side, crate::split::unit_rect(), gap));
        match target {
            Some(t) if t != from => self.focus_pane(t),
            _ => false,
        }
    }

    /// Ctrl-Alt-[/]：按布局顺序前后切换（Tabby 的 navigateLinear）。
    pub fn pane_nav_linear(&mut self, delta: i32) -> bool {
        let Some(h) = self.pane_host_index(self.active) else { return false };
        let all = self.tabs[h].split.as_ref().map(|g| g.root.tabs()).unwrap_or_default();
        let Some(pos) = all.iter().position(|t| *t == self.tabs[self.active].id) else { return false };
        let n = all.len() as i32;
        let target = all[((pos as i32 + delta).rem_euclid(n)) as usize];
        self.focus_pane(target)
    }

    /// Ctrl-Alt-1..9：直接聚焦第 n 个面板（Tabby 的 navigateSpecific）。
    pub fn pane_nav_index(&mut self, idx: usize) -> bool {
        let Some(h) = self.pane_host_index(self.active) else { return false };
        let all = self.tabs[h].split.as_ref().map(|g| g.root.tabs()).unwrap_or_default();
        match all.get(idx) {
            Some(t) => self.focus_pane(*t),
            None => false,
        }
    }

    /// Ctrl-Alt-Enter：放大/还原当前面板（Tabby 的 pane-maximize）。
    pub fn toggle_pane_maximize(&mut self) -> bool {
        let Some(h) = self.pane_host_index(self.active) else { return false };
        let cur = self.tabs[self.active].id;
        let g = match self.tabs[h].split.as_mut() {
            Some(g) => g,
            None => return false,
        };
        g.maximized = if g.maximized == Some(cur) { None } else { Some(cur) };
        true
    }

    /// 所有面板等分（Tabby 的 equalize）。
    pub fn equalize_panes(&mut self) -> bool {
        let Some(h) = self.pane_host_index(self.active) else { return false };
        let g = match self.tabs[h].split.as_mut() {
            Some(g) => g,
            None => return false,
        };
        g.root.normalize();
        g.root.equalize();
        true
    }

    /// 按 paneResizeStep 调整当前面板占比（Tabby 的 resizePane）。
    pub fn resize_pane(&mut self, dir: crate::split::Resize) -> bool {
        let step = self.cfg.settings.terminal.pane_resize_step;
        let Some(h) = self.pane_host_index(self.active) else { return false };
        let cur = self.tabs[self.active].id;
        self.tabs[h].split.as_mut().map(|g| g.root.resize(cur, dir, step)).unwrap_or(false)
    }

    /// 分隔条鼠标拖动：`delta` 是沿容器方向的**比例**位移（拖动像素 / 容器长度），
    /// 直接加到该面板的占比上；`collect_rects` 按总和归一化，不需要额外 normalize。
    pub fn resize_pane_drag(&mut self, tab_idx: usize, dir: crate::split::Resize, delta: f32) -> bool {
        let Some(h) = self.pane_host_index(tab_idx) else { return false };
        let cur = self.tabs[tab_idx].id;
        let ok = self.tabs[h].split.as_mut().map(|g| g.root.resize(cur, dir, delta)).unwrap_or(false);
        if ok {
            self.pending_invalidate = true;
        }
        ok
    }

    /// 把当前分屏布局存成一个配置文件（Tabby 的 app:save-layout / splitLayoutProfiles）。
    pub fn save_layout_as_profile(&mut self, name: &str) -> bool {
        let Some(h) = self.pane_host_index(self.active) else { return false };
        let (shape, base) = match self.tabs[h].split.as_ref() {
            Some(g) if g.root.count() > 1 => (g.root.encode(), self.tabs[h].session.clone()),
            _ => return false,
        };
        let mut s = base;
        s.id = format!("s{:x}", now_secs() << 16 | (self.cfg.sessions.len() as u64 + 3));
        s.name = if name.trim().is_empty() { "分屏布局".into() } else { name.trim().to_string() };
        s.layout = shape;
        s.favorite = true;
        self.cfg.sessions.push(s);
        self.mark_dirty();
        true
    }

    /// 按布局形状把某个标签铺成多个面板。
    pub fn apply_layout_at(&mut self, tab_idx: usize, shape: &str) -> usize {
        let Some(node) = crate::split::Container::decode(shape) else { return 0 };
        let want = node.count();
        if want < 2 {
            return 0;
        }
        let host_id = self.tabs[tab_idx].id;
        let mut ids = vec![host_id];
        let mut made = 0usize;
        while ids.len() < want {
            self.active = match self.tab_index(*ids.last().unwrap()) {
                Some(i) => i,
                None => break,
            };
            if self.split_pane(crate::split::Side::Right).is_none() {
                break;
            }
            ids = self.panes(tab_idx);
            made += 1;
            if ids.len() < 2 {
                break;
            }
        }
        // 用存下来的形状覆盖结构，比例按叶子顺序重排
        if made > 0 {
            let tabs = self.panes(tab_idx);
            if let Some(node) = crate::split::Container::with_tabs(&node, &tabs) {
                if let Some(h) = self.tab_index(host_id) {
                    if let Some(g) = self.tabs[h].split.as_mut() {
                        g.root = node;
                        g.root.normalize();
                    }
                }
            }
            self.active = self.tab_index(host_id).unwrap_or(tab_idx);
        }
        made
    }

    /// 由配置文件拼出连接参数（跳板和主连接共用）。
    fn build_params(&self, session: &Session, cols: usize, rows: usize) -> ssh::ConnectParams {
        let password = if session.save_password { self.cfg.secret(&password_key(&session.id)) } else { None };
        let key_pass = if session.save_password { self.cfg.secret(&passphrase_key(&session.id)) } else { None };
        let user = if session.user.is_empty() {
            std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "root".into())
        } else {
            session.user.clone()
        };
        ssh::ConnectParams {
            host: session.host.clone(),
            port: if session.port == 0 { self.cfg.settings.ssh.default_port } else { session.port },
            user,
            password,
            private_keys: session.key_list().into_iter().map(std::path::PathBuf::from).collect(),
            auth: session.auth,
            key_passphrase: key_pass,
            command: (!session.startup_command.is_empty()).then(|| session.startup_command.clone()),
            cols: cols as u32,
            rows: rows as u32,
            settings: self.cfg.settings.ssh.clone(),
            algorithms: session.algorithms.clone(),
            proxy_command: session.proxy_command.clone(),
            jump_host: session.jump_host.clone(),
            forwarded_ports: session.forwarded_ports.clone(),
            x11: session.x11_forwarding,
        reuse_session: session.reuse_session,
        socks_proxy_host: session.socks_proxy_host.clone(),
        socks_proxy_port: session.socks_proxy_port,
        http_proxy_host: session.http_proxy_host.clone(),
        http_proxy_port: session.http_proxy_port,
            agent: session.agent_forwarding,
            x11_display: self.cfg.settings.ssh.x11_display.clone(),
            agent_path: self.cfg.settings.ssh.agent_path.clone(),
            skip_banner: session.skip_banner,
            startup_bytes: crate::config::startup_input(&session),
            timing: crate::config::effective_timing(session, &self.cfg.settings.ssh),
            interactive: true,
            jump: None,
            remote: Default::default(),
        }
    }

    pub fn connect(&mut self, tab: usize, session: Session) {
        if tab >= self.tabs.len() {
            return;
        }
        let (cols, rows) = (self.tabs[tab].term.cols(), self.tabs[tab].term.rows());
        let (tx, rx) = ssh::EventReceiver::new();
        let mut params = self.build_params(&session, cols, rows);
        // 跳板：Tabby 存 profile id，也允许直接写 user@host:port
        if let Some(j) = crate::config::resolve_jump(
            &session.jump_host,
            &self.cfg.sessions,
            self.cfg.settings.ssh.default_port,
            &self.cfg.settings.ssh.default_user,
        ) {
            let mut jp = self.build_params(&j, cols, rows);
            jp.jump = None;
            params.jump = Some(Box::new(jp));
        }
        let control = ssh::spawn(params, tx);
        let t = &mut self.tabs[tab];
        t.term.reset();
        t.term.attach(control, rx);
        t.term.login_scripts = session.login_scripts.clone();
        t.term.scripts_fired = vec![false; session.login_scripts.len()];
        t.session = session;
        t.session.last_used = now_secs();
        t.preview = false;
        self.mark_dirty();
    }

    /// 会话断开后的行为（Tabby 的 onSessionDestroyed + behaviorOnSessionEnd）。
    pub fn handle_session_end(&mut self, ctx: &Context, tab: usize, exit: Option<u32>) {
        if tab >= self.tabs.len() {
            return;
        }
        let behavior = self.tabs[tab].session.behavior_on_end;
        match crate::config::session_end_action(behavior, exit) {
            crate::config::SessionEndAction::CloseTab => self.close_tab(ctx, tab),
            crate::config::SessionEndAction::ReconnectNow => self.reconnect_tab(tab),
            crate::config::SessionEndAction::OfferReconnect => {
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.term.reconnect_offer = true;
                    t.term.vt.feed("\r\n\u{1b}[33m连接已断开，按任意键重新连接\u{1b}[0m\r\n".as_bytes());
                }
            }
        }
    }

    /// 用同一份配置重新连接这个标签。
    pub fn reconnect_tab(&mut self, tab: usize) {
        let Some(sess) = self.tabs.get(tab).map(|t| t.session.clone()) else { return };
        if sess.host.is_empty() {
            return;
        }
        self.connect(tab, sess);
    }

    fn close_indices(&mut self, ctx: &Context, mut idxs: Vec<usize>) {
        idxs.sort_unstable();
        idxs.dedup();
        for i in idxs.into_iter().rev() {
            self.close_tab(ctx, i);
        }
    }

    /// 标签“…”菜单里的动作（Tabby 的 tab context menu）。
    pub fn tab_action(&mut self, ctx: &Context, act: TabAct) {
        let Some(i) = self.tab_menu else { return };
        if i >= self.tabs.len() {
            self.tab_menu = None;
            return;
        }
        self.tab_menu = None;
        match act {
            TabAct::Rename => {
                self.renaming = Some(i);
                self.rename_draft = self.tab_title(i);
            }
            TabAct::Duplicate => {
                let s = self.tabs[i].session.clone();
                if self.tabs[i].start_page {
                    self.open_start_page();
                } else if s.host.is_empty() {
                    self.open_local_for(&s);
                } else if let Some(idx) = self.cfg.sessions.iter().position(|x| x.id == s.id) {
                    self.open_session(idx);
                }
            }
            TabAct::CloseOthers => {
                let keep = self.tabs[i].id;
                // Tabby：固定标签不被批量关闭
                let idxs: Vec<usize> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.id != keep && !t.pinned)
                    .map(|(k, _)| k)
                    .collect();
                self.close_indices(ctx, idxs);
            }
            TabAct::CloseLeft => {
                let idxs: Vec<usize> = (0..i).filter(|k| !self.tabs[*k].pinned).collect();
                self.close_indices(ctx, idxs);
            }
            TabAct::CloseRight => {
                let idxs: Vec<usize> = ((i + 1)..self.tabs.len()).filter(|k| !self.tabs[*k].pinned).collect();
                self.close_indices(ctx, idxs);
            }
            TabAct::Disconnect => self.disconnect(i),
            TabAct::SplitRight | TabAct::SplitBottom | TabAct::SplitLeft | TabAct::SplitTop => {
                self.active = i;
                let side = match act {
                    TabAct::SplitRight => crate::split::Side::Right,
                    TabAct::SplitBottom => crate::split::Side::Bottom,
                    TabAct::SplitLeft => crate::split::Side::Left,
                    _ => crate::split::Side::Top,
                };
                self.split_pane(side);
            }
            TabAct::MaximizePane => {
                self.active = i;
                self.toggle_pane_maximize();
            }
            TabAct::EqualizePanes => {
                self.active = i;
                self.equalize_panes();
            }
            TabAct::ClosePane => {
                // 组内只剩一个面板时等同于关闭标签（Tabby 的 close-pane 会退化成普通标签）
                self.close_tab(ctx, i);
            }
            TabAct::SaveLayout => {
                self.active = i;
                self.layout_naming = true;
                self.layout_draft = String::new();
            }
            TabAct::DetachWindow => {
                let id = self.tabs[i].id;
                if self.is_detached(id) {
                    self.recall_tab(id);
                } else if !self.detach_tab(i) {
                    self.toast("起始页与分屏面板不能单独拖出成窗");
                }
            }
            TabAct::Pin => self.toggle_pin(i),
            TabAct::Reconnect => self.reconnect_tab(i),
            TabAct::NoColor => self.set_tab_color(i, 0),
            TabAct::Blue => self.set_tab_color(i, 0x0275_d8),
            TabAct::Green => self.set_tab_color(i, 0x5cb8_5c),
            TabAct::Orange => self.set_tab_color(i, 0xf0ad_4e),
            TabAct::Purple => self.set_tab_color(i, 0x8e44_ad),
            TabAct::Red => self.set_tab_color(i, 0xd953_4f),
            TabAct::Yellow => self.set_tab_color(i, 0xf7b7_31),
        }
    }

    fn set_tab_color(&mut self, i: usize, c: u32) {
        let id = self.tabs[i].session.id.clone();
        self.tabs[i].session.color = c;
        if let Some(s) = self.cfg.sessions.iter_mut().find(|x| x.id == id) {
            s.color = c;
        }
        self.mark_dirty();
    }

    /// 关闭标签。关掉最后一个时按 Tabby 的 `lastTabClosesWindow` 决定关窗口还是开预览。
    pub fn close_tab(&mut self, ctx: &Context, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let id = self.tabs[idx].id;
        self.detached.retain(|i| *i != id);
        self.detach_shares.retain(|(i, _)| *i != id);
        if self.tabs[idx].split.is_some() {
            // 关掉分屏标签 = 关掉整组（Tabby 的一个分屏标签就是一组面板）
            let members: Vec<usize> = self.tabs.iter().filter(|t| t.in_group == Some(id)).map(|t| t.id).collect();
            self.tabs.retain(|t| t.id != id && !members.contains(&t.id));
        } else if let Some(host) = self.tabs[idx].in_group {
            // 只关掉这一个面板：从布局树里摘掉，再决定下一个焦点（Tabby 的 removeTab + focusAnyIn）
            let (fallback, left) = match self.tab_index(host).and_then(|h| self.tabs[h].split.as_mut()) {
                Some(g) => {
                    let fb = g.root.remove(id);
                    if g.maximized == Some(id) {
                        g.maximized = None;
                    }
                    if g.focused == id {
                        g.focused = fb.unwrap_or(host);
                    }
                    (fb, g.root.count())
                }
                None => (None, 0),
            };
            self.tabs.retain(|t| t.id != id);
            if left <= 1 {
                // 只剩一个面板：整组退回普通标签
                if let Some(h) = self.tab_index(host) {
                    let only = self.tabs[h].split.take().map(|g| g.root.tabs()).unwrap_or_default();
                    self.tabs[h].in_group = None;
                    if let Some(o) = only.first() {
                        if let Some(i) = self.tab_index(*o) {
                            self.tabs[i].in_group = None;
                        }
                    }
                }
            } else if let Some(f) = fallback.or_else(|| self.panes(idx.min(self.tabs.len().saturating_sub(1))).into_iter().next()) {
                if self.tab_index(f).is_some() {
                    self.focus_pane(f);
                }
            }
        } else {
            self.tabs.remove(idx);
        }
        if self.tabs.is_empty() {
            if self.cfg.settings.ui.last_tab_closes_window {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.open_default_local();
        }
        // 关掉当前标签之前的那个标签时，后面的会整体左移一位：只 clamp 不 decrement
        // 会让焦点跳到错误的标签（[A,B,C] 选中 B 关掉 A，焦点跑到 C 而不是 B）。
        if idx < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        // 被删掉的控件带着键盘焦点一起消失，不重新指一次的话关完标签就敲不动键了。
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.term.want_focus = true;
        }
        self.pending_invalidate = true;
    }

    /// 下一个 / 上一个标签；`cycleTabs=false` 时到头不绕回（Tabby 同名设置）。
    pub fn cycle_tab(&mut self, dir: i32) {
        let vis = self.visible_tabs();
        let n = vis.len() as i32;
        if n == 0 {
            return;
        }
        // 分屏组按一个标签计，循环时在可见项之间跳
        let cur = self.pane_host_index(self.active).unwrap_or(self.active);
        let pos = vis.iter().position(|i| *i == cur).unwrap_or(0) as i32;
        let raw = pos + dir;
        let pick = if self.cfg.settings.ui.cycle_tabs {
            ((raw % n) + n) % n
        } else {
            raw.clamp(0, n - 1)
        } as usize;
        let next = vis[pick];
        if self.tabs[next].split.is_some() {
            let host_id = self.tabs[next].id;
            let focused = self.tabs[next].split.as_ref().map(|g| g.focused).unwrap_or(host_id);
            if let Some(f) = self.tab_index(focused) {
                self.active = f;
                self.tabs[f].term.want_focus = true;
                self.pending_invalidate = true;
                return;
            }
        }
        self.active = next;
        if let Some(t) = self.tabs.get_mut(next) {
            t.term.want_focus = true;
        }
        self.pending_invalidate = true;
    }

    /// 固定 / 取消固定。
    pub fn toggle_pin(&mut self, idx: usize) {
        if let Some(t) = self.tabs.get_mut(idx) {
            t.pinned = !t.pinned;
        }
    }

    /// 把标签从 from 挪到 to（Tabby 的标签拖拽重排）。
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if let Some(id) = active_id {
            if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                self.active = i;
            }
        }
        self.pending_invalidate = true;
    }

    /// 关闭标签的入口：已连接且开启 warnOnClose 时先要用户确认（Tabby 行为）。
    pub fn request_close_tab(&mut self, ctx: &Context, idx: usize) {
        let Some(t) = self.tabs.get(idx) else { return };
        let connected = !t.preview && t.term.connected();
        let warn = crate::config::should_warn_on_close(&t.session, self.cfg.settings.ssh.warn_on_close);
        if connected && warn {
            self.close_confirm = Some(idx);
            return;
        }
        self.close_tab(ctx, idx);
    }

    pub fn disconnect(&mut self, idx: usize) {
        if let Some(t) = self.tabs.get_mut(idx) {
            t.term.control = None;
            t.term.events = None;
            t.term.state = ConnState::Closed;
        }
    }

    pub fn reconnect(&mut self) {
        let a = self.active;
        if a >= self.tabs.len() {
            return;
        }
        let s = self.tabs[a].session.clone();
        if s.host.is_empty() {
            self.connect_local(a, &s);
            return;
        }
        self.connect(a, s);
    }

    pub fn tab_title(&self, idx: usize) -> String {
        let Some(t) = self.tabs.get(idx) else { return String::new() };
        // Tabby：customTitle || 动态标题 || 配置文件名
        if let Some(c) = &t.custom_title {
            if !c.is_empty() {
                return c.clone();
            }
        }
        if !t.session.disable_dynamic_title && !t.term.vt.grid.title.is_empty() {
            // PowerShell 启动时会把窗口标题设成自己的 exe 路径，标签上显示
            // 「C:\Program Fil…」既没信息又难看；本机终端遇到这种标题就用 shell 名。
            if !(t.session.host.is_empty() && looks_like_self_path(&t.term.vt.grid.title)) {
                return t.term.vt.grid.title.clone();
            }
        }
        t.session.display()
    }

    pub fn tab_dot(&self, idx: usize) -> Color32 {
        let pal = &self.skin.pal;
        let Some(t) = self.tabs.get(idx) else { return pal.text_faint };
        if t.preview {
            return pal.accent;
        }
        match &t.term.state {
            ConnState::Connected => pal.ok,
            ConnState::Failed(_) => pal.err,
            ConnState::Closed => pal.text_faint,
            _ => pal.warn,
        }
    }

    // ------------------------------------------------------- 数据轮询

    /// 返回是否需要继续重绘。
    pub fn poll(&mut self, ctx: &Context, now: f64) -> bool {
        // 先记下来，后面再处理（避免在遍历中改集合）
        let mut repaint = false;
        let mut notices = Vec::new();
        let mut ended: Vec<(usize, Option<u32>)> = Vec::new();
        for i in 0..self.tabs.len() {
            let out = self.tabs[i].term.poll(now, 1 << 20);
            if let Some(exit) = out.closed {
                ended.push((i, exit));
            }
            if out.more || out.bytes > 0 {
                repaint = true;
            }
            for ev in out.prompts {
                match ev {
                    SshEvent::HostKey { host, port, algo, fingerprint, line, changed, respond } => {
                        self.push_prompt(Prompt::HostKey { host, port, algo, fingerprint, line, changed, respond: Some(respond) });
                        repaint = true;
                    }
                    SshEvent::AuthRejected => {
                        // 对齐 Tabby：口令被服务器拒绝后删掉本机保存的那份。
                        let id = self.tabs[i].session.id.clone();
                        if self.cfg.secrets.remove(&password_key(&id)).is_some() {
                            self.mark_dirty();
                            self.toast("保存的密码被服务器拒绝，已删除");
                        }
                    }
                    SshEvent::PasswordOk(pw) => {
                        let id = self.tabs[i].session.id.clone();
                        if self.tabs[i].session.save_password {
                            let _ = self.cfg.set_secret(&password_key(&id), &pw);
                            self.mark_dirty();
                            self.toast("已按会话设置保存该密码");
                        }
                    }
                    SshEvent::Ask { kind, prompt, echo, respond } => {
                        let title = match kind {
                            AskKind::Username => "用户名",
                            AskKind::Password => "密码认证",
                            AskKind::KeyPassphrase => "私钥口令",
                            AskKind::KeyboardInteractive => "服务器要求补充信息",
                        };
                        self.push_prompt(Prompt::Ask {
                            title: title.into(),
                            prompt,
                            echo,
                            value: String::new(),
                            respond: Some(respond),
                        });
                        self.overlay = Overlay::None;
                        repaint = true;
                    }
                    _ => {}
                }
            }
            notices.extend(out.notices.into_iter().map(|n| (i, n)));
        }
        // Tabby 的 rememberCwd：远端 OSC 7 上报的目录写回配置文件
        for i in 0..self.tabs.len() {
            let dir = self.tabs[i].term.vt.grid.working_dir.clone();
            if dir.is_empty() || !self.tabs[i].session.remember_cwd {
                continue;
            }
            let id = self.tabs[i].session.id.clone();
            if let Some(s) = self.cfg.sessions.iter_mut().find(|x| x.id == id) {
                if s.cwd != dir {
                    s.cwd = dir;
                    self.dirty = true;
                }
            }
        }
        for (i, exit) in ended {
            self.handle_session_end(ctx, i, exit);
            repaint = true;
        }
        for (i, n) in notices {
            match n {
                TermEvent::Notice(text) => {
                    self.toast(text);
                    repaint = true;
                }
                TermEvent::Title(t) => {
                    if let Some(tab) = self.tabs.get_mut(i) {
                        // 本机 shell 会把标题设成自己的 exe 路径，这种标题不该顶掉配置文件名
                        if !(tab.session.host.is_empty() && looks_like_self_path(&t)) {
                            tab.session.name = t;
                        }
                    }
                }
                TermEvent::Bell => {
                    self.tabs[i].term.bell_flash = now;
                    if self.cfg.settings.terminal.bell_flash_frame {
                        crate::win::flash_window(self.hwnd);
                    }
                    if self.cfg.settings.terminal.bell == BellMode::Audible {
                        crate::win::bell();
                    }
                    let name = self.tabs[i].session.display();
                    self.notify_background(i, "FasterSSH", &format!("{name} 响铃"));
                    repaint = true;
                }
                TermEvent::Clipboard(text) => {
                    ctx.copy_text(text);
                    self.toast("远端程序写入了剪贴板（OSC 52）");
                }
            }
        }
        if self.prompt.is_none() && !self.prompt_queue.is_empty() {
            self.prompt = Some(self.prompt_queue.remove(0));
            repaint = true;
        }
        repaint
    }

    /// 显示位只有一格：正在显示时后到的确认框进队列，而不是把当前这个连同它的
    /// respond 通道一起丢掉（通道一断，SSH 线程就把那次询问判成「拒绝」并断开）。
    pub fn push_prompt(&mut self, p: Prompt) {
        if self.prompt.is_none() {
            self.prompt = Some(p);
        } else {
            self.prompt_queue.push(p);
        }
    }

    // ------------------------------------------------------- 会话编辑

    pub fn tab_of_session(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| !t.preview && t.session.id == id)
    }

    pub fn selected_session_index(&self) -> Option<usize> {
        let a = self.tabs.get(self.active)?;
        if a.preview {
            return None;
        }
        self.cfg.sessions.iter().position(|s| s.id == a.session.id)
    }

    /// 高级选项里已经填了多少项——收起时在按钮上标出来，免得用户以为这些设置不存在，
    /// 或者编辑一条老配置时被默认收起的区块骗到。
    pub(crate) fn advanced_fields_in_use(&self) -> usize {
        let e = &self.editing;
        let has = |x: &str| if x.trim().is_empty() { 0 } else { 1 };
        let mut n = 0usize;
        n += has(&e.group);
        n += has(&e.jump_host);
        n += has(&e.proxy_command);
        n += has(&e.socks_proxy_host);
        n += has(&e.http_proxy_host);
        n += has(&e.cwd);
        n += has(&e.startup_command);
        n += has(&e.icon);
        n += e.private_keys.iter().filter(|k| !k.trim().is_empty()).count();
        n += self.fwd_specs.iter().filter(|f| !f.trim().is_empty()).count();
        n += e.login_scripts.len();
        n += e.algorithms.list(0).len()
            + e.algorithms.list(1).len()
            + e.algorithms.list(2).len()
            + e.algorithms.list(3).len()
            + e.algorithms.list(4).len();
        n += if e.weight != 0 { 1 } else { 0 };
        n += if e.is_template { 1 } else { 0 };
        n += if e.color != 0 { 1 } else { 0 };
        n += if e.x11_forwarding || e.agent_forwarding || !e.reuse_session { 1 } else { 0 };
        n += if e.remember_cwd || e.skip_banner || e.disable_dynamic_title { 1 } else { 0 };
        n += if e.warn_on_close.is_some() { 1 } else { 0 };
        n += if e.ready_timeout_ms > 0 || e.keepalive_interval_ms > 0 || e.keepalive_count_max > 0 { 1 } else { 0 };
        n
    }

    pub fn save_editing(&mut self, connect_now: bool) {
        let mut s = self.editing.clone();
        // 保存时才创建分组（输入过程中不建，避免每敲一个字就出一个空分组）
        if !s.group.trim().is_empty() {
            s.group = crate::config::ensure_group(&mut self.cfg.groups, &s.group);
            self.editing.group = s.group.clone();
        }
        // 旧字段保持与列表一致，避免两处真值
        s.private_keys.retain(|k| !k.trim().is_empty());
        s.key_path = s.private_keys.first().cloned().unwrap_or_default();
        if s.name.trim().is_empty() {
            s.name = s.target();
        }
        let idx = match self.edit_target {
            Some(i) => {
                s.id = self.cfg.sessions[i].id.clone();
                self.cfg.sessions[i] = s.clone();
                i
            }
            None => {
                self.cfg.sessions.push(s.clone());
                self.cfg.sessions.len() - 1
            }
        };
        if s.save_password {
            let _ = self.cfg.set_secret(&password_key(&s.id), &self.editing_password);
            let _ = self.cfg.set_secret(&passphrase_key(&s.id), &self.editing_passphrase);
        } else {
            self.cfg.secrets.remove(&password_key(&s.id));
            self.cfg.secrets.remove(&passphrase_key(&s.id));
        }
        self.mark_dirty();
        self.overlay = Overlay::None;
        if connect_now {
            self.open_session(idx);
        }
    }

    pub fn delete_session(&mut self, idx: usize) {
        if idx < self.cfg.sessions.len() {
            let id = self.cfg.sessions[idx].id.clone();
            self.cfg.sessions.remove(idx);
            self.cfg.secrets.remove(&password_key(&id));
            self.cfg.secrets.remove(&passphrase_key(&id));
            self.mark_dirty();
            self.toast("已删除会话");
        }
    }

    // ------------------------------------------------------- 搜索

    /// 从终端设置里取搜索选项（Tabby 的 terminal.searchOptions）。
    pub fn search_options(ts: &crate::config::TerminalSettings) -> crate::term::search::SearchOptions {
        crate::term::search::SearchOptions {
            regex: ts.search_regex,
            whole_word: ts.search_whole_word,
            case_sensitive: ts.search_case_sensitive,
        }
    }

    pub fn run_search(&mut self, tab: usize) {
        let opts = Self::search_options(&self.cfg.settings.terminal);
        let (query, limit) = match self.tabs.get(tab) {
            Some(t) => (t.term.search.query.clone(), t.term.vt.grid.max_scrollback + t.term.rows()),
            None => return,
        };
        let invalid = !crate::term::search::query_is_valid(&query, &opts);
        let lines = self.tabs[tab].term.vt.grid.text_lines(limit);
        let matches = crate::term::search::find_matches(&lines, &query, &opts);
        {
            let Some(t) = self.tabs.get_mut(tab) else { return };
            t.term.search.matches = matches;
            t.term.search.current = 0;
            t.term.search.invalid = invalid;
        }
        if !query.is_empty() {
            self.jump_match(tab, 0);
        }
    }

    pub fn jump_match(&mut self, tab: usize, dir: i32) {
        let Some(t) = self.tabs.get_mut(tab) else { return };
        if t.term.search.matches.is_empty() {
            return;
        }
        let n = t.term.search.matches.len() as i32;
        let cur = t.term.search.current as i32;
        let next = (((cur + dir) % n) + n) % n;
        t.term.search.current = next as usize;
        let (row, _, _) = t.term.search.matches[next as usize];
        // 让命中行进入视野
        if row < 0 {
            let offset = (-row) as usize + 1;
            t.term.vt.grid.scroll_to(offset.min(t.term.vt.grid.max_scroll()));
        } else {
            t.term.vt.grid.scroll_to(0);
        }
        t.term.row_cache.clear();
    }

    // ------------------------------------------------------- 杂项

    /// 字号等字体设置变化后重装字体（真实帧、Ctrl +/-/0 与设置页共用）。
    pub fn refresh_fonts_ctx(&mut self, ctx: &egui::Context) {
        self.sync_fonts(ctx);
        self.pending_invalidate = true;
    }

    /// 每帧对齐字体设置与终端度量；真实帧和无头测试共用，避免测试绕过这条链路。
    pub fn sync_fonts(&mut self, ctx: &egui::Context) -> bool {
        let rebuilt = self.fonts.apply(ctx, &self.cfg.settings.fonts);
        let remeasured = self.fonts.refresh(ctx, &self.cfg.settings.fonts);
        if rebuilt || remeasured {
            for t in &mut self.tabs {
                t.term.invalidate();
            }
        }
        rebuilt || remeasured
    }

    /// 一帧里在绘制之前必须做的事：字体同步、SSH 事件轮询、状态栏超时。
    /// 真实帧由 `App::ui` 调用，无头测试调用同一个函数，两边行为才一致。
    /// 外部改了配置文件就重新载入（Tabby 的配置热重载）。
    /// 自己还有未保存改动时不覆盖，避免丢东西。
    pub fn maybe_reload(&mut self, ctx: &Context) -> bool {
        if cfg!(test) || self.dirty {
            return false;
        }
        let path = crate::config::config_path();
        let Ok(meta) = std::fs::metadata(&path) else { return false };
        let mtime = meta.modified().ok();
        if self.config_mtime == mtime || mtime.is_none() {
            return false;
        }
        // 自己刚写的那一份不算外部改动
        if let Some(m) = mtime {
            let mine = *LAST_SELF_SAVE.lock().unwrap_or_else(|e| e.into_inner());
            if mine == Some(m) {
                self.config_mtime = mtime;
                return false;
            }
        }
        self.config_mtime = mtime;
        let Ok(text) = std::fs::read_to_string(&path) else { return false };
        // 兜底：后台线程写盘与登记 mtime 之间有竞态窗口，内容一致就一定是我们自己写的。
        if text.trim() == self.cfg.to_toml_string().trim() {
            return false;
        }
        match AppConfig::parse_toml(&text) {
            Ok(cfg) => {
                self.cfg = cfg;
                self.refresh_theme(ctx);
                self.sync_fonts(ctx);
                for t in &mut self.tabs {
                    t.term.invalidate();
                }
                self.pending_invalidate = true;
                self.toast("配置文件已重新载入");
                true
            }
            Err(e) => {
                self.toast(format!("配置文件改动无效：{e}"));
                false
            }
        }
    }

    /// 后台标签有动静时发系统通知（Tabby 的 desktopNotifications）。
    pub fn notify_background(&mut self, tab: usize, title: &str, body: &str) {
        if !self.cfg.settings.terminal.desktop_notifications {
            return;
        }
        if tab == self.active {
            return;
        }
        self.notifications.push((title.to_string(), body.to_string()));
        crate::win::notify(title, body);
    }

    pub fn pre_frame(&mut self, ctx: &egui::Context, now: f64) {
        self.sync_fonts(ctx);
        if self.poll(ctx, now) {
            ctx.request_repaint();
        }
        self.maybe_reload(ctx);
        self.status_timeout(now);
    }

    /// 侧栏配置树的行（Tabby 的 profileTree 数据）。
    pub fn tree_rows(&self) -> Vec<crate::config::TreeRow> {
        crate::config::profile_tree(&self.cfg.sessions, &self.cfg.groups, &self.sidebar_query, &self.collapsed_groups)
    }

    // ------------------------------------------------- 分组编辑（Tabby 的 editProfileGroupModal）

    /// 打开“编辑分组”表单：id=None 表示新建（Tabby 用 id='new' + 默认文件夹图标）。
    pub fn begin_edit_group(&mut self, id: Option<&str>) {
        self.group_draft = match id {
            Some(i) => self.cfg.groups.iter().find(|g| g.id == i).cloned().unwrap_or_default(),
            None => ProfileGroup {
                id: String::new(),
                name: String::new(),
                icon: "folder".into(),
                ..Default::default()
            },
        };
        self.group_target = id.map(|s| s.to_string());
        self.overlay = Overlay::EditGroup;
    }

    /// 保存分组；新建时生成 id，编辑时整体覆盖（Tabby 的 newProfileGroup / writeProfileGroup）。
    pub fn save_group(&mut self) -> bool {
        let name = self.group_draft.name.trim().to_string();
        if name.is_empty() {
            return false;
        }
        self.group_draft.name = name;
        // 不能把自己或自己的后代当父分组，否则树会绕圈
        if let Some(t) = &self.group_target {
            if self.group_draft.parent == *t || self.is_descendant_group(t, &self.group_draft.parent) {
                self.group_draft.parent = String::new();
            }
        }
        if let Some(t) = self.group_target.clone() {
            if let Some(g) = self.cfg.groups.iter_mut().find(|g| g.id == t) {
                *g = self.group_draft.clone();
                g.id = t;
            }
        } else {
            let mut g = self.group_draft.clone();
            g.id = format!("g{:x}", now_secs() << 8 | (self.cfg.groups.len() as u64 + 7));
            // 同名分组直接复用（Tabby 允许重名，这里保持 id 稳定即可）
            self.cfg.groups.push(g);
        }
        self.overlay = Overlay::None;
        self.mark_dirty();
        true
    }

    fn is_descendant_group(&self, ancestor: &str, maybe_child: &str) -> bool {
        let mut cur = maybe_child;
        for _ in 0..16 {
            if cur.is_empty() {
                return false;
            }
            if cur == ancestor {
                return true;
            }
            match self.cfg.groups.iter().find(|g| g.id == cur) {
                Some(g) => cur = &g.parent,
                None => return false,
            }
        }
        false
    }

    /// 删除分组：子分组上提一层、组内配置改为未分组（Tabby 删组不删配置）。
    pub fn delete_group(&mut self, id: &str) -> usize {
        let parent = self.cfg.groups.iter().find(|g| g.id == id).map(|g| g.parent.clone()).unwrap_or_default();
        let mut moved = 0usize;
        for g in self.cfg.groups.iter_mut() {
            if g.parent == id {
                g.parent = parent.clone();
            }
        }
        for s in self.cfg.sessions.iter_mut() {
            if s.group == id {
                s.group = String::new();
                moved += 1;
            }
        }
        self.cfg.groups.retain(|g| g.id != id);
        self.collapsed_groups.remove(id);
        self.mark_dirty();
        moved
    }

    /// 以模板新建一份配置（Tabby 的 isTemplate：模板本身不进列表）。
    pub fn spawn_from_template(&mut self, index: usize) -> Option<usize> {
        let base = self.cfg.sessions.get(index)?.clone();
        if !base.is_template {
            return None;
        }
        let mut s = base.clone();
        s.id = format!("s{:x}", now_secs() << 12 | (self.cfg.sessions.len() as u64 + 5));
        s.name = format!("{} (副本)", base.name);
        s.is_template = false;
        s.host = String::new();
        s.last_used = 0;
        self.cfg.sessions.push(s);
        self.mark_dirty();
        Some(self.cfg.sessions.len() - 1)
    }

    pub fn toggle_group(&mut self, id: &str) {
        if !self.collapsed_groups.remove(id) {
            self.collapsed_groups.insert(id.to_string());
        }
    }

    /// 会话加上所在分组（含父链）的默认值。
    pub fn effective_session(&self, index: usize) -> Option<Session> {
        self.cfg.sessions.get(index).map(|s| {
            let mut eff = crate::config::apply_group_defaults(&self.cfg.groups, s);
            // 组继承完仍然是 0 才落到全局默认端口，顺序不能反
            if eff.port == 0 {
                eff.port = self.cfg.settings.ssh.default_port.max(1);
            }
            eff
        })
    }

    /// Tabby 的 “Open all in group”。
    pub fn open_all_in_group(&mut self, gid: &str) {
        let ids: Vec<usize> = self.cfg.sessions.iter().enumerate().filter(|(_, s)| s.group == gid).map(|(i, _)| i).collect();
        for i in ids {
            self.open_session(i);
        }
    }

    pub fn clear_recents(&mut self) {
        for sess in &mut self.cfg.sessions {
            sess.last_used = 0;
        }
        self.mark_dirty();
    }

    pub fn selector_entries(&self) -> Vec<SelectorEntry> {
        selector_entries(&self.cfg.sessions, &self.cfg.groups, &self.selector_query, self.cfg.settings.ui.show_recent_profiles)
    }

    /// 选择器里回车/点击某一项。
    pub fn selector_activate(&mut self, idx: usize) {
        let Some(e) = self.selector_entries().get(idx).cloned() else { return };
        match e.kind {
            SelectorKind::Profile(i) => {
                self.overlay = Overlay::None;
                self.open_session(i);
            }
            SelectorKind::OpenGroup(g) => {
                self.overlay = Overlay::None;
                self.open_all_in_group(&g);
            }
            SelectorKind::QuickConnect(q) => {
                self.overlay = Overlay::None;
                if q.trim().is_empty() {
                    self.toast("先输入地址，例如 root@10.0.0.1 -p 2222");
                } else if !self.open_quick(&q) {
                    self.toast("无法解析连接地址");
                }
            }
            SelectorKind::ManageProfiles => {
                self.overlay = Overlay::None;
                self.cfg.settings.ui.sidebar_visible = true;
                self.focus_session_search = true;
                self.mark_dirty();
            }
            SelectorKind::ClearRecents => self.clear_recents(),
        }
        self.selector_selected = 0;
    }

    /// 载入当前配置原文（Tabby 的“显示配置文件”）。
    pub fn load_config_text(&mut self) {
        self.config_text = self.cfg.to_toml_string();
        self.config_error = None;
    }

    /// 默认值原文（Tabby 的“显示默认配置”）。
    pub fn load_default_config_text(&mut self) {
        self.config_text = AppConfig::default().to_toml_string();
        self.config_error = None;
    }

    /// 保存并应用：解析文本替换整个配置；失败时保留原配置并给出错误。
    pub fn apply_config_text(&mut self, ctx: &Context) -> bool {
        match self.cfg.clone_from_toml(&self.config_text) {
            Ok(()) => {
                self.config_error = None;
                self.dirty = true;
                self.refresh_theme(ctx);
                self.sync_fonts(ctx);
                for t in &mut self.tabs {
                    t.term.invalidate();
                }
                self.pending_invalidate = true;
                self.toast("配置已应用");
                true
            }
            Err(e) => {
                self.toast(format!("配置有误：{e}"));
                self.config_error = Some(e);
                false
            }
        }
    }

    /// 确认多行粘贴：真的把文本送进该标签的终端。
    pub fn confirm_paste(&mut self) {
        let Some((tab, text)) = self.paste_confirm.take() else { return };
        let ts = self.cfg.settings.terminal.clone();
        let clean = crate::term::view::sanitize_paste(&text, &ts);
        if let Some(t) = self.tabs.get_mut(tab) {
            let modes = crate::term::input::KeyModes::from(&t.term.vt.grid.modes);
            let bytes = crate::term::input::paste_bytes(&clean, modes);
            if let Some(c) = t.term.control.as_ref() {
                c.send_bytes(&bytes);
            }
        }
        self.focus_terminal();
    }

    pub fn cancel_paste(&mut self) {
        self.paste_confirm = None;
        self.focus_terminal();
    }

    /// 打开链接/邮箱。测试进程里绝不启动外部程序。
    pub fn open_link(&mut self, link: String) {
        self.opened_link = Some(link.clone());
        if cfg!(test) || link.is_empty() {
            return;
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("cmd").args(["/C", "start", "", &link]).spawn();
        }
        #[cfg(not(windows))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&link).spawn();
        }
    }

    /// 打开配置文件表单（新建或编辑）时统一初始化草稿。
    pub fn begin_edit(&mut self, sess: Session, target: Option<usize>, pw: String, passphrase: String) {
        self.editing = sess;
        self.edit_target = target;
        self.editing_password = pw;
        self.editing_passphrase = passphrase;
        self.show_editing_password = false;
        self.fwd_specs = self
            .editing
            .forwarded_ports
            .iter()
            .map(|f| f.to_spec())
            .collect();
        self.overlay = if target.is_some() {
            Overlay::EditSession
        } else {
            Overlay::NewSession
        };
    }

    /// 加一条默认转发草稿（表单“添加转发”按钮的动作）。
    pub fn add_forwarding_spec(&mut self) {
        let port = 8080 + self.fwd_specs.len() as u16;
        self.fwd_specs.push(format!("L:127.0.0.1:{port}:127.0.0.1:80"));
        self.sync_fwd_specs();
    }

    /// 把转发草稿解析回模型；无效条目丢弃并由界面提示。
    pub fn sync_fwd_specs(&mut self) -> usize {
        let mut list = Vec::new();
        for spec in &self.fwd_specs {
            if let Some(f) = crate::config::parse_forwarded(spec) {
                list.push(f);
            }
        }
        let invalid = self.fwd_specs.iter().filter(|x| !x.trim().is_empty()).count() - list.len();
        self.editing.forwarded_ports = list;
        invalid
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// 弹窗关闭后把键盘交回当前终端。
    pub fn focus_terminal(&mut self) {
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.term.want_focus = true;
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        let at = self.started.elapsed().as_secs_f64();
        self.status.push((msg.into(), at));
        while self.status.len() > 3 {
            self.status.remove(0);
        }
        self.status_at = at;
    }

    pub fn autosave(&mut self, now: f64) {
        // 磁盘上的配置没读成功时，内存里这份是「默认值 + 本次改动」。
        // 这时候落盘会把用户原有的会话、分组、known_hosts 整体冲掉，
        // 而且用户完全看不到（解析失败只弹一条会被顶掉的 toast）。宁可不再自动保存。
        if self.load_error.is_some() {
            return;
        }
        if !self.dirty || now - self.last_save < 1.2 {
            return;
        }
        self.last_save = now;
        self.dirty = false;
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            persist(&cfg);
        });
    }

    pub fn theme_list(&self) -> Vec<ThemeSpec> {
        let mut v = theme::built_in_themes();
        v.extend(self.cfg.custom_themes.iter().cloned());
        v
    }

    pub fn apply_theme_id(&mut self, ctx: &Context, id: &str) {
        self.cfg.settings.theme = id.to_string();
        self.mark_dirty();
        self.refresh_theme(ctx);
    }

    pub fn save_custom_theme(&mut self, ctx: &Context) {
        let mut spec = self.theme_draft.clone();
        spec.custom = true;
        if spec.id.is_empty() {
            spec.id = format!("custom-{}", now_secs());
        }
        if spec.name.is_empty() {
            spec.name = "我的主题".into();
        }
        if spec.group.is_empty() {
            spec.group = "自定义".into();
        }
        let name = spec.name.clone();
        if let Some(existing) = self.cfg.custom_themes.iter_mut().find(|t| t.id == spec.id) {
            *existing = spec.clone();
        } else {
            self.cfg.custom_themes.push(spec.clone());
        }
        self.cfg.settings.theme = spec.id.clone();
        self.mark_dirty();
        self.refresh_theme(ctx);
        self.toast(format!("已保存主题“{name}”"));
    }

    pub fn delete_custom_theme(&mut self, ctx: &Context, id: &str) {
        self.cfg.custom_themes.retain(|t| t.id != id);
        if self.cfg.settings.theme == id {
            self.cfg.settings.theme = "one-dark-pro".into();
        }
        self.mark_dirty();
        self.refresh_theme(ctx);
    }

}

fn tuning_of(g: &ChromeSettings) -> ChromeTuning {
    ChromeTuning { corner: g.corner, style: g.style, glass: g.glass, animation: g.animation }
}

pub fn pick_spec_pub(cfg: &AppConfig, id: &str) -> ThemeSpec {
    pick_spec(cfg, id)
}

fn pick_spec(cfg: &AppConfig, id: &str) -> ThemeSpec {
    let mut specs = theme::built_in_themes();
    specs.extend(cfg.custom_themes.iter().cloned());
    specs.into_iter().find(|s| s.id == id).unwrap_or_else(|| ThemeSpec::normalized(ThemeSpec::default()))
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}


// ------------------------------------------------------------ eframe

impl eframe::App for GlassSshApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let _ = ctx;
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            mark("进入首次 ui()");
        }
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);

        self.pre_frame(&ctx, now);
        if self.hwnd.is_none() {
            self.hwnd = crate::win::hwnd_of(frame);
            self.apply_caption_theme();
        }
        let tab_name = self.tab_title(self.active);
        let title = if tab_name.is_empty() { "FasterSSH".to_string() } else { format!("FasterSSH — {tab_name}") };
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }

        if !self.sized {
            if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
                self.sized = true;
                mark("首帧就绪");
                mark("首帧就绪");
                let cur = ctx.input(|i| i.viewport().inner_rect).map(|r| r.size()).unwrap_or(egui::vec2(1200.0, 780.0));
                let want = egui::vec2(cur.x.min((m.x * 0.84).max(900.0)), cur.y.min((m.y * 0.84).max(560.0)));
                if (want - cur).length() > 2.0 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
                }
            }
        }
        self.root(ui);
    }


    /// 让系统玻璃透出桌面：清屏色使用带 alpha 的窗口底色（预乘）。
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = self.skin.pal.window;
        let a = c.a() as f32 / 255.0;
        [
            c.r() as f32 / 255.0 * a,
            c.g() as f32 / 255.0 * a,
            c.b() as f32 / 255.0 * a,
            a,
        ]
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(20)
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        // 同 autosave：解析失败时内存里那份不是用户的真实配置，不能覆盖回去。
        if self.load_error.is_some() {
            return;
        }
        persist(&self.cfg);
    }
}

impl GlassSshApp {
    fn status_timeout(&mut self, now: f64) {
        self.status.retain(|(_, at)| now - *at <= 3.4);
        if let Some(last) = self.status.last() {
            self.status_at = last.1;
        }
    }
}

/// 本进程自己最后一次写盘的时间戳。
///
/// `maybe_reload` 靠 mtime 变化判断「用户在编辑器里改了配置」，但自动保存也是写盘：
/// 写完 dirty 已清零，下一帧就会把自己的输出当成外部改动，于是
/// ① 弹一条莫名其妙的「配置文件已重新载入」，② 用刚落盘的旧值覆盖内存里的新值
/// （侧栏拖宽后立刻回弹就是这么来的）。记下自己写的 mtime 就能把这两件事一起关掉。
static LAST_SELF_SAVE: std::sync::Mutex<Option<std::time::SystemTime>> = std::sync::Mutex::new(None);

fn note_self_save(path: &std::path::Path) {
    if let Ok(m) = std::fs::metadata(path) {
        if let Ok(t) = m.modified() {
            *LAST_SELF_SAVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(t);
        }
    }
}

/// 把配置写回磁盘。无头测试里必须什么都不做：测试跑的是内存中的配置，
/// 落盘会把用户的真实配置覆盖掉。
fn persist(cfg: &AppConfig) {
    if cfg!(test) {
        return;
    }
    let path = config_path();
    // 覆盖前留一份上一版：解析失败或误操作导致配置被重写时还有东西可以捞。
    if let Ok(meta) = std::fs::metadata(&path) {
        // 只在内容有变化的当天第一次写入时备份，避免每次自动保存都刷掉备份。
        let bak = path.with_extension("toml.bak");
        let fresh = std::fs::metadata(&bak).map(|m| m.modified().ok() <= meta.modified().ok()).unwrap_or(true);
        if fresh {
            let _ = std::fs::copy(&path, &bak);
        }
    }
    let _ = cfg.save(&path);
    note_self_save(&path);
}
