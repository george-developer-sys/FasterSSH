//! 终端会话：把 vte 网格、SSH 通道、渲染缓存和搜索状态绑在一起。

pub mod grid;
pub mod input;
pub mod vt;
pub mod view;
pub mod search;

use std::collections::HashMap;

use crate::config::TerminalSettings;
use crate::ssh::{ConnState, EventReceiver, SshControl, SshEvent};
use crate::term::vt::TermEvent;

/// 一轮轮询的结果。
pub struct PollOutput {
    /// 需要用户在弹窗里回答的事件（主机密钥、口令）。
    pub prompts: Vec<SshEvent>,
    /// 标题、响铃、剪贴板等通知。
    pub notices: Vec<TermEvent>,
    /// 还有积压数据，需要立刻再绘制一帧。
    pub more: bool,
    pub bytes: usize,
    /// 本轮收到了远端关闭（会话结束）。
    pub closed: Option<Option<u32>>,
}

pub struct Term {
    /// 本机 shell 的清屏字节。cmd.exe 不认 Ctrl+L，必须发 `cls` + 回车；
    /// 由 app::connect_local 按实际 shell 设置，None 表示用 Ctrl+L。
    pub clear_sequence: Option<Vec<u8>>,
    pub vt: crate::term::vt::Vt,
    pub control: Option<SshControl>,
    pub events: Option<EventReceiver>,
    pub state: ConnState,
    pub error: Option<String>,
    pub banner: Option<String>,
    pub exit_code: Option<u32>,
    /// (行 id, 行版本, 样式版本) -> 缓存行。
    pub row_cache: HashMap<(u64, u64, u64), CachedRow>,
    /// 主题/字体变化时自增，让缓存整体失效。
    pub style_revision: u64,
    pub search: SearchState,
    pub ime_preedit: String,
    pub last_activity: f64,
    pub bell_flash: f64,
    /// 本会话统计，状态栏展示。
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub connect_ms: Option<u64>,
    /// 下一次绘制时把键盘焦点交给终端（新建/切换标签时使用）。
    pub want_focus: bool,
    /// 登录脚本（Tabby 的 loginScripts）与其触发状态。
    pub login_scripts: Vec<crate::config::LoginScript>,
    pub scripts_fired: Vec<bool>,
    /// 会话结束后等待“按任意键重连”（Tabby 的 offerReconnection）。
    pub reconnect_offer: bool,
    /// 上一次上报给远端的焦点状态（DECSET 1004）。
    pub focus_reported: bool,
}

pub struct CachedRow {
    pub galley: std::sync::Arc<egui::Galley>,
    /// (起始列, 宽度列, 背景色)
    pub bg: Vec<(u32, u32, egui::Color32)>,
}

#[derive(Default)]
pub struct SearchState {
    pub open: bool,
    pub query: String,
    pub matches: Vec<(i32, usize, usize)>,
    pub current: usize,
    /// 正模式下表达式非法。
    pub invalid: bool,
}

impl Term {
    pub fn new(cols: usize, rows: usize, ts: &TerminalSettings) -> Term {
        Term {
            vt: {
                let mut v = crate::term::vt::Vt::new(cols, rows, ts.scrollback);
                // Grid 默认 true，之前没人从设置同步过来，
                // 于是「输出时自动回到最新一行」这个开关完全不生效。
                v.grid.auto_scroll = ts.auto_scroll;
                v
            },
            control: None,
            clear_sequence: None,
            events: None,
            state: ConnState::Idle,
            error: None,
            banner: None,
            exit_code: None,
            row_cache: HashMap::new(),
            style_revision: 1,
            search: SearchState::default(),
            ime_preedit: String::new(),
            last_activity: 0.0,
            bell_flash: 0.0,
            rx_bytes: 0,
            tx_bytes: 0,
            connect_ms: None,
            want_focus: false,
            reconnect_offer: false,
            login_scripts: Vec::new(),
            scripts_fired: Vec::new(),
            focus_reported: false,
        }
    }

    pub fn attach(&mut self, control: SshControl, rx: EventReceiver) {
        self.vt.attach_writer(control.input.clone());
        self.control = Some(control);
        self.events = Some(rx);
        self.state = ConnState::Connecting;
    }

    pub fn send(&mut self, bytes: &[u8]) {
        if let Some(c) = &self.control {
            c.send_bytes(bytes);
            self.tx_bytes += bytes.len() as u64;
        }
    }

    pub fn notify_resize(&self, cols: usize, rows: usize) {
        if let Some(c) = &self.control {
            c.resize(cols as u32, rows as u32);
        }
    }

    /// 直接改本地网格尺寸（独立窗口在主窗口之外渲染，不走 view 的自动重排）。
    pub fn set_grid_size(&mut self, cols: usize, rows: usize) -> bool {
        let changed = self.vt.grid.resize(cols, rows);
        if changed {
            self.row_cache.clear();
        }
        changed
    }

    /// 本地清屏（没有连接时才用）：清掉画面与回滚，光标归位、滚动位置回到底部。
    ///
    /// 连着远端时**不能**走这里——见 `clear_via_remote`。
    pub fn clear_screen(&mut self) {
        self.vt.grid.clear_scrollback();
        self.vt.grid.erase_display(2);
        // 光标必须归位，否则清完还停在旧行列上，看着像没清干净。
        self.vt.grid.cursor_home();
        self.vt.grid.scroll_to(0);
        self.row_cache.clear();
    }

    /// 连着远端时的「清屏」：把 Ctrl+L 交给远端，由它自己清屏并重画提示符。
    ///
    /// 两个原因不能只清本地网格：
    /// 1. 转义序列是**输入**，写进 PTY 会被当成 stdin（变成方向键/被忽略），
    ///    不会像 `clear` 那样让远端重画；
    /// 2. 只清本地会留下一个悬空光标和空提示符——用户看到的就是「屏幕被抹掉但指针没复位」。
    /// Ctrl+L 在 bash/zsh 里就是清屏重画提示符，在 vim/less 里是重绘屏幕，都是期望行为。
    pub fn clear_via_remote(&mut self) -> Option<Vec<u8>> {
        if self.control.is_some() {
            // 默认 Ctrl+L：远端 shell、PowerShell（PSReadLine 绑到 Clear-Host）、
            // Git Bash（readline clear-screen）都吃这套。
            Some(self.clear_sequence.clone().unwrap_or_else(|| vec![0x0c]))
        } else {
            None
        }
    }

    pub fn cols(&self) -> usize {
        self.vt.grid.cols
    }

    pub fn rows(&self) -> usize {
        self.vt.grid.rows
    }

    /// 当前 DEC 私有模式对应的按键编码方式（粘贴、应用光标方向键等要用）。
    pub fn key_modes(&self) -> crate::term::input::KeyModes {
        crate::term::input::KeyModes::from(&self.vt.grid.modes)
    }

    pub fn connected(&self) -> bool {
        matches!(self.state, ConnState::Connected)
    }

    /// 取走 SSH 线程积压的消息，把输出喂给解析器。
    pub fn poll(&mut self, now: f64, budget: usize) -> PollOutput {
        let mut pending: Vec<u8> = Vec::with_capacity(16 * 1024);
        let mut events = Vec::new();
        let mut more = false;
        if let Some(rx) = &self.events {
            events = rx.poll(&mut pending, budget, &mut more);
        }
        let bytes = pending.len();
        if bytes > 0 {
            self.rx_bytes += bytes as u64;
            let text = String::from_utf8_lossy(&pending).to_string();
            self.vt.feed(&pending);
            // 登录脚本：匹配到 expect 就把 send 敲进去，每个脚本只触发一次
            if !self.login_scripts.is_empty() {
                let sends = crate::config::login_script_matches(&self.login_scripts, &mut self.scripts_fired, &text);
                if let Some(c) = self.control.as_ref() {
                    for line in sends {
                        c.send_bytes(line.as_bytes());
                    }
                }
            }
            self.last_activity = now;
            // 输出到达时按设置回到最新一行
            if self.vt.grid.auto_scroll && self.vt.grid.scroll_offset != 0 {
                self.vt.grid.scroll_to(0);
            }
        }
        let mut closed: Option<Option<u32>> = None;
        let mut extra_notices: Vec<TermEvent> = Vec::new();
        let mut prompts = Vec::new();
        for ev in events {
            match &ev {
                SshEvent::State(s) => {
                    if *s == ConnState::Connected && self.connect_ms.is_none() && self.last_activity > 0.0 {
                        self.connect_ms = Some(((now - self.last_activity) * 1000.0).max(0.0) as u64);
                    }
                    // 连接失败后 worker 退出会让通道断开并补发 Closed，
                    // 那种情况下保留 Failed，界面才看得到真正的原因。
                    if !(matches!(s, ConnState::Closed) && matches!(self.state, ConnState::Failed(_))) {
                        self.state = s.clone();
                    }
                    if let ConnState::Failed(e) = s {
                        self.error = Some(e.clone());
                    }
                }
                SshEvent::Closed(code) => {
                    self.exit_code = *code;
                    closed = Some(*code);
                }
                SshEvent::Banner(b) => self.banner = Some(b.clone()),
                SshEvent::HostKey { .. } | SshEvent::Ask { .. } => prompts.push(ev),
                SshEvent::AuthRejected | SshEvent::PasswordOk(_) => prompts.push(ev),
                SshEvent::Notice(text) => extra_notices.push(TermEvent::Notice(text.clone())),
                SshEvent::Output(_) => {}
            }
        }
        let mut notices = self.vt.take_events();
        notices.extend(extra_notices);
        PollOutput { prompts, notices, more, bytes, closed }
    }

    pub fn invalidate(&mut self) {
        self.style_revision = self.style_revision.wrapping_add(1);
        self.row_cache.clear();
    }

    pub fn reset(&mut self) {
        self.vt.reset();
        self.row_cache.clear();
        self.error = None;
        self.exit_code = None;
    }
}
