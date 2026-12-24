//! vte 解析结果到网格操作的映射：CSI / ESC / OSC / SGR。

use tokio::sync::mpsc::UnboundedSender;

use vte::{Params, Parser, Perform};

use crate::term::grid::{
    CursorShape, Grid, Modes, Pen, Point, TermColor, WrapPending, F_BLINK, F_BOLD, F_DIM,
    F_HIDDEN, F_ITALIC, F_INVERSE, F_STRIKE, F_UNDERLINE,
};

/// 终端向外（UI）发出的事件。
#[derive(Clone, Debug)]
pub enum TermEvent {
    Title(String),
    Bell,
    /// OSC 52 剪贴板写入。
    Clipboard(String),
    /// 连接层面的提示（转发建立、未实现的功能等）。
    Notice(String),
}

pub struct Vt {
    pub grid: Grid,
    parser: Parser,
    events: Vec<TermEvent>,
    writer: Option<UnboundedSender<Vec<u8>>>,
    reply: Vec<u8>,
    gl_dec: bool,
    gr_dec: bool,
    g_dec: [bool; 4],
    g_used: [bool; 4],
    last_char: Option<char>,
    pub mouse_reporting: bool,
    pub sync_update: bool,
}

impl Vt {
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Vt {
        Vt {
            grid: Grid::new(cols, rows, scrollback),
            parser: Parser::new(),
            events: Vec::new(),
            writer: None,
            reply: Vec::new(),
            gl_dec: false,
            gr_dec: false,
            g_dec: [false; 4],
            g_used: [false; 4],
            last_char: None,
            mouse_reporting: false,
            sync_update: false,
        }
    }

    pub fn attach_writer(&mut self, w: UnboundedSender<Vec<u8>>) {
        self.writer = Some(w);
    }

    pub fn take_events(&mut self) -> Vec<TermEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let Vt { grid, parser, events, reply, gl_dec, gr_dec, g_dec, g_used, last_char, mouse_reporting, sync_update, .. } = self;
        let mut h = Handler {
            grid,
            events,
            reply,
            gl_dec,
            gr_dec,
            g_dec,
            g_used,
            last_char,
            mouse_reporting,
            sync_update,
        };
        parser.advance(&mut h, bytes);
        if !self.reply.is_empty() {
            if let Some(w) = &self.writer {
                let _ = w.send(std::mem::take(&mut self.reply));
            }
        }
    }

    pub fn reset(&mut self) {
        let (cols, rows, sb) = (self.grid.cols, self.grid.rows, self.grid.max_scrollback);
        // auto_scroll 是用户设置而不是终端状态：Grid::new 会把它打回硬编码的 true，
        // 于是「输出时自动贴底 = 关」在任何一次重连 / RIS / DECSTR 之后静默失效。
        let auto = self.grid.auto_scroll;
        self.grid = Grid::new(cols, rows, sb);
        self.grid.auto_scroll = auto;
    }
}

struct Handler<'a> {
    grid: &'a mut Grid,
    events: &'a mut Vec<TermEvent>,
    reply: &'a mut Vec<u8>,
    gl_dec: &'a mut bool,
    gr_dec: &'a mut bool,
    g_dec: &'a mut [bool; 4],
    g_used: &'a mut [bool; 4],
    last_char: &'a mut Option<char>,
    mouse_reporting: &'a mut bool,
    sync_update: &'a mut bool,
}

impl Handler<'_> {
    fn send(&mut self, data: &[u8]) {
        self.reply.extend_from_slice(data);
    }

    /// 第 idx 个参数，缺省或 0 时用 default。
    fn p(params: &Params, idx: usize, default: u16) -> u16 {
        params
            .iter()
            .nth(idx)
            .and_then(|g| g.first().copied())
            .map(|v| if v == 0 { default } else { v })
            .unwrap_or(default)
    }

    fn count(params: &Params, default: usize) -> usize {
        Self::p(params, 0, default as u16) as usize
    }

    fn set_mode(&mut self, private: bool, params: &Params, on: bool) {
        for group in params.iter() {
            for &raw in group {
                if private {
                    self.set_private_mode(raw, on);
                } else {
                    match raw {
                        4 => self.grid.modes.set(Modes::INSERT, on),
                        20 => self.grid.modes.set(Modes::NEWLINE_LF, on),
                        _ => {}
                    }
                }
            }
        }
        self.refresh_mouse_reporting();
        self.grid.bump();
    }

    fn refresh_mouse_reporting(&mut self) {
        let m = self.grid.modes;
        *self.mouse_reporting =
            m.contains(Modes::MOUSE_CLICK) || m.contains(Modes::MOUSE_DRAG) || m.contains(Modes::MOUSE_MOTION);
    }

    fn set_private_mode(&mut self, mode: u16, on: bool) {
        match mode {
            1 => self.grid.modes.set(Modes::APP_CURSOR, on),
            4 => self.grid.modes.set(Modes::INSERT, on),
            6 => {
                self.grid.modes.set(Modes::ORIGIN, on);
                self.grid.cursor = Point::new(0, self.grid.top_margin as u32);
                self.grid.wrap_pending = WrapPending::None;
            }
            7 => self.grid.modes.set(Modes::WRAP, on),
            12 => self.grid.modes.set(Modes::BLINK_CURSOR, on),
            25 => {
                self.grid.cursor_visible = on;
                self.grid.modes.set(Modes::SHOW_CURSOR, on);
            }
            1000 => self.grid.modes.set(Modes::MOUSE_CLICK, on),
            1002 => self.grid.modes.set(Modes::MOUSE_DRAG, on),
            1003 => self.grid.modes.set(Modes::MOUSE_MOTION, on),
            1004 => self.grid.modes.set(Modes::MOUSE_FOCUS, on),
            1005 => self.grid.modes.set(Modes::MOUSE_UTF8, on),
            1006 => self.grid.modes.set(Modes::MOUSE_SGR, on),
            1007 => self.grid.modes.set(Modes::ALT_SCROLL, on),
            1042 => self.grid.modes.set(Modes::URGENCY, on),
            2004 => self.grid.modes.set(Modes::BRACKETED_PASTE, on),
            2026 => {
                self.grid.modes.set(Modes::SYNC_UPDATE, on);
                *self.sync_update = on;
            }
            47 | 1047 => {
                if on {
                    self.grid.enter_alt(false);
                } else {
                    self.grid.leave_alt();
                }
            }
            1049 => {
                if on {
                    self.grid.enter_alt(true);
                } else {
                    self.grid.leave_alt();
                }
            }
            _ => {}
        }
    }

    fn sgr(&mut self, params: &Params) {
        let mut flat: Vec<u16> = params.iter().flatten().copied().collect();
        if flat.is_empty() {
            flat.push(0);
        }
        let pen = &mut self.grid.pen;
        let mut i = 0usize;
        while i < flat.len() {
            let v = flat[i];
            let extra = match v {
                0 => {
                    *pen = Pen::default();
                    0
                }
                1 => {
                    pen.flags |= F_BOLD;
                    0
                }
                2 => {
                    pen.flags = (pen.flags | F_DIM) & !F_BOLD;
                    0
                }
                3 => {
                    pen.flags |= F_ITALIC;
                    0
                }
                4 => {
                    pen.flags |= F_UNDERLINE;
                    0
                }
                5 | 6 => {
                    pen.flags |= F_BLINK;
                    0
                }
                7 => {
                    pen.flags |= F_INVERSE;
                    0
                }
                8 => {
                    pen.flags |= F_HIDDEN;
                    0
                }
                9 => {
                    pen.flags |= F_STRIKE;
                    0
                }
                21 | 22 => {
                    pen.flags &= !(F_BOLD | F_DIM);
                    0
                }
                23 => {
                    pen.flags &= !F_ITALIC;
                    0
                }
                24 => {
                    pen.flags &= !F_UNDERLINE;
                    0
                }
                25 => {
                    pen.flags &= !F_BLINK;
                    0
                }
                27 => {
                    pen.flags &= !F_INVERSE;
                    0
                }
                28 => {
                    pen.flags &= !F_HIDDEN;
                    0
                }
                29 => {
                    pen.flags &= !F_STRIKE;
                    0
                }
                c @ 30..=37 => {
                    pen.fg = TermColor::indexed((c - 30) as u8);
                    0
                }
                c @ 40..=47 => {
                    pen.bg = TermColor::indexed((c - 40) as u8);
                    0
                }
                c @ 90..=97 => {
                    pen.fg = TermColor::indexed((c - 90 + 8) as u8);
                    0
                }
                c @ 100..=107 => {
                    pen.bg = TermColor::indexed((c - 100 + 8) as u8);
                    0
                }
                39 => {
                    pen.fg = TermColor::DEFAULT;
                    0
                }
                49 => {
                    pen.bg = TermColor::DEFAULT;
                    0
                }
                c @ (38 | 48 | 58) => {
                    let (color, used) = parse_extended(&flat[i + 1..]);
                    if let Some(col) = color {
                        match c {
                            38 => pen.fg = col,
                            48 => pen.bg = col,
                            _ => {}
                        }
                    }
                    used
                }
                _ => 0,
            };
            i += 1 + extra;
        }
    }
}

/// 解析 `5;n` 或 `2;r;g;b`，返回颜色与被消耗的后续参数个数。
fn parse_extended(rest: &[u16]) -> (Option<TermColor>, usize) {
    match rest.first().copied() {
        Some(5) => {
            let idx = rest.get(1).copied().unwrap_or(0) as u8;
            (Some(TermColor::indexed(idx)), 2)
        }
        Some(2) => {
            let r = rest.get(1).copied().unwrap_or(0) as u32;
            let g = rest.get(2).copied().unwrap_or(0) as u32;
            let b = rest.get(3).copied().unwrap_or(0) as u32;
            (Some(TermColor::rgb((r << 16) | (g << 8) | b)), 4)
        }
        _ => (None, 0),
    }
}

/// DEC 特殊字符集（线绘图）映射。
fn dec_special(c: char) -> char {
    match c {
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'q' => '─',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'a' => '·',
        'f' => '°',
        'g' => '▒',
        '~' => '·',
        'o' => '≤',
        '|' => '≤',
        'y' => '⎣',
        'z' => '⎦',
        '{' => '·',
        '}' => '·',
        other => other,
    }
}

impl Perform for Handler<'_> {
    fn print(&mut self, c: char) {
        let mapped = if *self.gl_dec { dec_special(c) } else { c };
        *self.last_char = Some(mapped);
        self.grid.put(mapped);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x08 => self.grid.backspace(),
            0x09 => self.grid.tab(),
            0x0a | 0x0b | 0x0c => self.grid.line_feed(),
            0x0d => {
                self.grid.cursor.x = 0;
                self.grid.wrap_pending = WrapPending::None;
            }
            0x0e => {
                *self.gr_dec = self.g_dec[1];
                self.g_used[1] = true;
            }
            0x0f => *self.gl_dec = self.g_dec[0],
            0x07 => {
                self.grid.bell_revision = self.grid.bump();
                self.events.push(TermEvent::Bell);
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let private = intermediates.first() == Some(&b'?');
        let space = intermediates.first() == Some(&b' ');
        let first = params.iter().next().and_then(|p| p.first().copied()).unwrap_or(0);
        let (cols, rows) = (self.grid.cols, self.grid.rows);
        match action {
            'A' => self.grid.cursor.y = self.grid.cursor.y.saturating_sub(Self::p(params, 0, 1) as u32),
            'B' | 'e' => self.grid.cursor.y = (self.grid.cursor.y + Self::p(params, 0, 1) as u32).min(rows as u32 - 1),
            'C' => {
                self.grid.cursor.x = (self.grid.cursor.x + Self::p(params, 0, 1) as u32).min(cols as u32 - 1);
                self.grid.wrap_pending = WrapPending::None;
            }
            'D' => {
                self.grid.cursor.x = self.grid.cursor.x.saturating_sub(Self::p(params, 0, 1) as u32);
                self.grid.wrap_pending = WrapPending::None;
            }
            'E' => {
                self.grid.cursor.y = (self.grid.cursor.y + Self::p(params, 0, 1) as u32).min(rows as u32 - 1);
                self.grid.cursor.x = 0;
            }
            'F' => {
                self.grid.cursor.y = self.grid.cursor.y.saturating_sub(Self::p(params, 0, 1) as u32);
                self.grid.cursor.x = 0;
            }
            'G' | '`' => {
                self.grid.cursor.x = (Self::p(params, 0, 1) as u32).saturating_sub(1).min(cols as u32 - 1);
                self.grid.wrap_pending = WrapPending::None;
            }
            'd' => self.grid.cursor.y = (Self::p(params, 0, 1) as u32).saturating_sub(1).min(rows as u32 - 1),
            'H' | 'f' => {
                let y = Self::p(params, 0, 1) as u32 - 1;
                let x = Self::p(params, 1, 1) as u32 - 1;
                let base = if self.grid.modes.contains(Modes::ORIGIN) { self.grid.top_margin as u32 } else { 0 };
                self.grid.cursor.x = x.min(cols as u32 - 1);
                self.grid.cursor.y = (base + y).min(rows as u32 - 1);
                self.grid.wrap_pending = WrapPending::None;
            }
            'I' => {
                for _ in 0..Self::count(params, 1) {
                    self.grid.tab();
                }
            }
            'Z' => {
                for _ in 0..Self::count(params, 1) {
                    let x = self.grid.cursor.x as usize;
                    let prev = self.grid.tabs.iter().take(x).rposition(|t| *t).unwrap_or(0);
                    self.grid.cursor.x = prev as u32;
                }
            }
            'J' => self.grid.erase_display(first),
            'K' => self.grid.erase_line(first),
            '@' => self.grid.insert_cells(self.grid.cursor.y as usize, self.grid.cursor.x as usize, Self::count(params, 1)),
            'P' => self.grid.delete_cells(self.grid.cursor.x as usize, Self::count(params, 1)),
            'X' => self.grid.erase_chars(Self::count(params, 1)),
            'L' => self.grid.insert_lines(Self::count(params, 1)),
            'M' => self.grid.delete_lines(Self::count(params, 1)),
            'S' => self.grid.scroll_up(Self::count(params, 1)),
            'T' => self.grid.scroll_down(Self::count(params, 1)),
            'b' => {
                if let Some(c) = *self.last_char {
                    let n = Self::count(params, 1).min(cols * 4);
                    for _ in 0..n {
                        self.grid.put(c);
                    }
                }
            }
            'c' => {
                if intermediates.first() == Some(&b'>') {
                    self.send(b"\x1b[>0;10;1c");
                } else {
                    self.send(b"\x1b[?62;1;2;6;9;15;18;21;22c");
                }
            }
            'g' => self.grid.tab_clear(first),
            'h' => self.set_mode(private, params, true),
            'l' => self.set_mode(private, params, false),
            'm' => self.sgr(params),
            'n' => {
                if first == 6 {
                    let s = format!("\x1b[{};{}R", self.grid.cursor.y + 1, self.grid.cursor.x + 1);
                    self.send(s.as_bytes());
                } else {
                    self.send(b"\x1b[0n");
                }
            }
            'p' if intermediates.first() == Some(&b'!') => {
                // DECSTR 软复位
                let (c, r, sb) = (self.grid.cols, self.grid.rows, self.grid.max_scrollback);
                let auto = self.grid.auto_scroll;
                *self.grid = Grid::new(c, r, sb);
                self.grid.auto_scroll = auto;
            }
            'r' => {
                let top = Self::p(params, 0, 1);
                let bottom = Self::p(params, 1, rows as u16);
                let _ = rows;
                self.grid.set_margins(top, bottom);
            }
            's' => self.grid.save_cursor(),
            'u' => self.grid.restore_cursor(),
            'q' if space => match first {
                0 | 1 | 2 => {
                    self.grid.cursor_shape = CursorShape::Block;
                    self.grid.cursor_blinking = first != 2;
                }
                3 | 4 => {
                    self.grid.cursor_shape = CursorShape::Underline;
                    self.grid.cursor_blinking = first != 4;
                }
                5 | 6 => {
                    self.grid.cursor_shape = CursorShape::Beam;
                    self.grid.cursor_blinking = first != 6;
                }
                _ => {}
            },
            _ => {}
        }
        self.grid.bump();
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        match (intermediates.first().copied(), byte) {
            (None, b'7') => self.grid.save_cursor(),
            (None, b'8') => self.grid.restore_cursor(),
            (None, b'D') => self.grid.index(),
            (None, b'E') => {
                self.grid.line_feed();
                self.grid.cursor.x = 0;
            }
            (None, b'M') => self.grid.reverse_index(),
            (None, b'c') => {
                let (c, r, sb) = (self.grid.cols, self.grid.rows, self.grid.max_scrollback);
                let auto = self.grid.auto_scroll;
                *self.grid = Grid::new(c, r, sb);
                self.grid.auto_scroll = auto;
                *self.gl_dec = false;
                *self.gr_dec = false;
                *self.g_dec = [false; 4];
                self.events.push(TermEvent::Title(String::new()));
            }
            (None, b'H') => self.grid.tab_set(),
            (Some(mark @ (b'(' | b')' | b'*' | b'+')), ch) => {
                let slot = match mark {
                    b'(' => 0,
                    b')' => 1,
                    b'*' => 2,
                    _ => 3,
                };
                self.g_dec[slot] = ch == b'0';
                if slot == 0 {
                    *self.gl_dec = self.g_dec[0];
                }
            }
            _ => {}
        }
        self.grid.bump();
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        let Some((&head, rest)) = params.split_first() else { return };
        let get = |i: usize| rest.get(i).map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default();
        let n: Option<u8> = std::str::from_utf8(head).ok().and_then(|s| s.parse().ok());
        match n {
            Some(0) | Some(2) => {
                let title = get(0);
                self.grid.title = title.clone();
                self.events.push(TermEvent::Title(title));
            }
            Some(7) => {
                let url = get(0);
                self.grid.working_dir = url
                    .strip_prefix("file://localhost")
                    .or_else(|| url.strip_prefix("file://"))
                    .unwrap_or(&url)
                    .to_string();
            }
            // Tabby 的 detectProgress：OSC 9;4;<code> 是 VS Code 系的进度约定
            Some(9) => {
                if rest.first().map(|x| &x[..]) == Some(b"4") {
                    let code = rest
                        .get(1)
                        .and_then(|v| std::str::from_utf8(v).ok())
                        .and_then(|v| v.trim().parse::<u8>().ok())
                        .unwrap_or(0);
                    self.grid.progress = code;
                    self.grid.bump();
                }
            }
            Some(52) => {
                if let Some(text) = rest.get(1).and_then(|p| decode_b64(p)) {
                    self.events.push(TermEvent::Clipboard(text));
                }
            }
            Some(10) | Some(11) | Some(4) => {
                if rest.first().copied() == Some(&b"?"[..]) {
                    let reply = match n {
                        Some(10) => b"\x1b]10;rgb:b2/b2/b2\x1b\\".to_vec(),
                        Some(11) => b"\x1b]11;rgb:0000/0000/0000\x1b\\".to_vec(),
                        _ => b"\x1b]4;0;rgb:0000/0000/0000\x1b\\".to_vec(),
                    };
                    self.send(&reply);
                }
            }
            _ => {}
        }
    }

    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
}

fn decode_b64(data: &[u8]) -> Option<String> {
    use base64::Engine;
    let s = std::str::from_utf8(data).ok()?;
    if s == "?" {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(s.as_bytes()).ok()?;
    String::from_utf8(bytes).ok()
}
