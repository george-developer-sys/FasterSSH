//! 按键 / 鼠标事件到终端转义序列的编码。

use egui::{Key, Modifiers, Pos2};

use crate::term::grid::Modes;

/// 终端当前上报模式（从 Grid.modes 复制出来，避免借用冲突）。
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyModes {
    pub app_cursor: bool,
    pub sgr_mouse: bool,
    pub bracketed_paste: bool,
    pub mouse: bool,
    pub focus_events: bool,
}

impl KeyModes {
    pub fn from(m: &Modes) -> KeyModes {
        KeyModes {
            app_cursor: m.contains(Modes::APP_CURSOR),
            sgr_mouse: m.contains(Modes::MOUSE_SGR),
            bracketed_paste: m.contains(Modes::BRACKETED_PASTE),
            mouse: m.contains(Modes::MOUSE_CLICK)
                || m.contains(Modes::MOUSE_DRAG)
                || m.contains(Modes::MOUSE_MOTION),
            focus_events: m.contains(Modes::MOUSE_FOCUS),
        }
    }
}

/// xterm 修饰键掩码：shift=1 alt=2 ctrl=4，基础值 1。
fn mask(m: &Modifiers) -> Option<u8> {
    // Windows 的 AltGr 会以 Ctrl+Alt 形式上报，此时不应当作组合键。
    if m.alt && m.ctrl {
        return None;
    }
    let bits = (m.shift as u8) + (m.alt as u8) * 2 + (m.ctrl as u8) * 4 + (m.mac_cmd as u8) * 8;
    if bits == 0 {
        None
    } else {
        Some(1 + bits)
    }
}

fn with_alt(prefix_alt: bool, body: Vec<u8>) -> Vec<u8> {
    if prefix_alt {
        let mut v = Vec::with_capacity(body.len() + 1);
        v.push(0x1b);
        v.extend_from_slice(&body);
        v
    } else {
        body
    }
}

fn csi(params: &str, mods: Option<u8>, term: u8) -> Vec<u8> {
    let mut s = String::with_capacity(12);
    s.push_str("\x1b[");
    s.push_str(params);
    if let Some(m) = mods {
        s.push(';');
        s.push_str(&m.to_string());
    }
    s.push(term as char);
    s.into_bytes()
}

pub fn key_bytes(key: Key, m: &Modifiers, modes: KeyModes) -> Option<Vec<u8>> {
    let mm = mask(m);
    let alt_only = m.alt && !m.ctrl;

    // 方向键：xterm 约定 Up=A Down=B Right=C Left=D；
    // DECCKM 打开时同样用 ESC O 前缀，只是字母不变（不是 Keypad 的 N/P/Q）。
    let arrow = match key {
        Key::ArrowUp => Some(('A', 'A')),
        Key::ArrowDown => Some(('B', 'B')),
        Key::ArrowRight => Some(('C', 'C')),
        Key::ArrowLeft => Some(('D', 'D')),
        _ => None,
    };
    if let Some((normal, _)) = arrow {
        if mm.is_none() {
            if modes.app_cursor {
                // DECCKM: ESC O A/B/C/D
                return Some(vec![0x1b, b'O', normal as u8]);
            }
            return Some(with_alt(alt_only, vec![0x1b, b'[', normal as u8]));
        }
        return Some(csi("1", mm, normal as u8));
    }

    // 基础控制键
    match key {
        Key::Enter => {
            if m.shift {
                return Some(b"\n".to_vec());
            }
            return Some(with_alt(alt_only, b"\r".to_vec()));
        }
        Key::Tab => {
            if m.shift {
                return Some(b"\x1b[Z".to_vec());
            }
            return Some(with_alt(alt_only, b"\t".to_vec()));
        }
        Key::Backspace => return Some(with_alt(alt_only, b"\x7f".to_vec())),
        Key::Escape => return Some(b"\x1b".to_vec()),
        _ => {}
    }

    // Ctrl + 字母/符号 → C0
    if m.ctrl && !m.alt {
        if let Some(c) = ctrl_letter(key) {
            return Some(vec![c]);
        }
    }

    // 功能键 / 编辑键
    if modes.app_cursor {
        match key {
            Key::Home => return Some(vec![0x1b, b'O', b'H']),
            Key::End => return Some(vec![0x1b, b'O', b'F']),
            _ => {}
        }
    }

    let plain: &[u8] = match key {
        Key::Home => b"\x1b[H",
        Key::End => b"\x1b[F",
        Key::PageUp => b"\x1b[5~",
        Key::PageDown => b"\x1b[6~",
        Key::Insert => b"\x1b[2~",
        Key::Delete => b"\x1b[3~",
        Key::F1 => b"\x1bOP",
        Key::F2 => b"\x1bOQ",
        Key::F3 => b"\x1bOR",
        Key::F4 => b"\x1bOS",
        Key::F5 => b"\x1b[15~",
        Key::F6 => b"\x1b[17~",
        Key::F7 => b"\x1b[18~",
        Key::F8 => b"\x1b[19~",
        Key::F9 => b"\x1b[20~",
        Key::F10 => b"\x1b[21~",
        Key::F11 => b"\x1b[23~",
        Key::F12 => b"\x1b[24~",
        _ => return None,
    };

    if let Some(m) = mm {
        let coded = match key {
            Key::Home => Some(("1", b'H')),
            Key::End => Some(("1", b'F')),
            Key::PageUp => Some(("5", b'~')),
            Key::PageDown => Some(("6", b'~')),
            Key::Insert => Some(("2", b'~')),
            Key::Delete => Some(("3", b'~')),
            Key::F5 => Some(("15", b'~')),
            Key::F6 => Some(("17", b'~')),
            Key::F7 => Some(("18", b'~')),
            Key::F8 => Some(("19", b'~')),
            Key::F9 => Some(("20", b'~')),
            Key::F10 => Some(("21", b'~')),
            Key::F11 => Some(("23", b'~')),
            Key::F12 => Some(("24", b'~')),
            _ => None,
        };
        if let Some((p, f)) = coded {
            return Some(csi(p, Some(m), f));
        }
    }

    Some(with_alt(alt_only, plain.to_vec()))
}

/// Ctrl + 字母 / 符号 → C0 控制码。
fn ctrl_letter(key: Key) -> Option<u8> {
    let c = match key {
        Key::A => 'a',
        Key::B => 'b',
        Key::C => 'c',
        Key::D => 'd',
        Key::E => 'e',
        Key::F => 'f',
        Key::G => 'g',
        Key::H => 'h',
        Key::I => 'i',
        Key::J => 'j',
        Key::K => 'k',
        Key::L => 'l',
        Key::M => 'm',
        Key::N => 'n',
        Key::O => 'o',
        Key::P => 'p',
        Key::Q => 'q',
        Key::R => 'r',
        Key::S => 's',
        Key::T => 't',
        Key::U => 'u',
        Key::V => 'v',
        Key::W => 'w',
        Key::X => 'x',
        Key::Y => 'y',
        Key::Z => 'z',
        Key::OpenBracket => '[',
        Key::Backslash => '\\',
        Key::CloseBracket => ']',
        Key::Minus => '_',
        Key::Equals => '^',
        Key::Space => ' ',
        Key::Quote => '@',
        _ => return None,
    };
    if c == ' ' || c == '@' {
        return Some(0x00);
    }
    if c.is_ascii_alphabetic() {
        return Some(c as u8 - b'a' + 1);
    }
    Some(match c {
        '[' => 27,
        '\\' => 28,
        ']' => 29,
        '^' => 30,
        '_' => 31,
        _ => return None,
    })
}

/// 普通文本输入（含 IME 上屏结果）。
/// Alt 作为 Meta：Alt+可见字符送高位字节，而不是 ESC 前缀（Tabby: altIsMeta）。
pub fn text_bytes_meta(text: &str, meta: bool) -> Vec<u8> {
    if !meta {
        return text.as_bytes().to_vec();
    }
    let mut out = Vec::new();
    for ch in text.chars() {
        if ch.is_ascii_graphic() || ch == ' ' {
            out.push((ch as u32 as u8) | 0x80);
        } else {
            out.push(0x1b);
            out.extend_from_slice(ch.to_string().as_bytes());
        }
    }
    out
}

pub fn text_bytes(text: &str, m: &Modifiers) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 4);
    let alt_prefix = m.alt && !m.ctrl;
    for ch in text.chars() {
        if m.ctrl && !m.alt && (ch as u32) < 0x80 {
            if let Some(c) = ctrl_from_char(ch) {
                out.push(c);
                continue;
            }
        }
        if alt_prefix {
            out.push(0x1b);
        }
        if ch == '\n' {
            out.push(b'\r');
            continue;
        }
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    }
    out
}

fn ctrl_from_char(ch: char) -> Option<u8> {
    let lower = ch.to_ascii_lowercase();
    if lower.is_ascii_alphabetic() {
        return Some(lower as u8 - b'a' + 1);
    }
    Some(match ch {
        '[' | '{' => 27,
        '\\' | '|' => 28,
        ']' | '}' => 29,
        '^' | '~' => 30,
        '_' | '-' => 31,
        ' ' => 0,
        _ => return None,
    })
}

pub fn paste_bytes(text: &str, modes: KeyModes) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = Vec::with_capacity(normalized.len() + 16);
    if modes.bracketed_paste {
        out.extend_from_slice(b"\x1b[200~");
    }
    for ch in normalized.chars() {
        if ch == '\n' {
            out.push(b'\r');
        } else {
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
    }
    if modes.bracketed_paste {
        out.extend_from_slice(b"\x1b[201~");
    }
    out
}

pub fn focus_bytes(gained: bool) -> Vec<u8> {
    if gained {
        b"\x1b[I".to_vec()
    } else {
        b"\x1b[O".to_vec()
    }
}

/// 鼠标事件上报。button: 0=左 1=中 2=右。
pub fn mouse_bytes(
    button: u8,
    cell: (usize, usize),
    modes: KeyModes,
    motion: bool,
    release: bool,
    mods: &Modifiers,
) -> Vec<u8> {
    let (x, y) = (cell.0 + 1, cell.1 + 1);
    let mut cb = match button {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 3,
    };
    if motion {
        cb += 32;
    }
    if release && !modes.sgr_mouse {
        // 传统 X10 编码用 +3 表示松开；SGR 用结尾的 'm' 表示，按钮码不变
        cb += 3;
    }
    cb += (mods.shift as u8) * 4 + (mods.alt as u8) * 8 + (mods.ctrl as u8) * 16;

    if modes.sgr_mouse {
        format!("\x1b[<{cb};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes()
    } else if x < 224 && y < 224 {
        vec![0x1b, b'[', b'M', 32 + cb, 32 + x as u8, 32 + y as u8]
    } else {
        Vec::new()
    }
}

/// 滚轮上报（64/65）。
pub fn wheel_bytes(up: bool, cell: (usize, usize), modes: KeyModes, mods: &Modifiers) -> Vec<u8> {
    if !modes.mouse {
        return Vec::new();
    }
    let (x, y) = (cell.0 + 1, cell.1 + 1);
    let code = if up { 64 } else { 65 } + (mods.shift as u8) * 4;
    if modes.sgr_mouse {
        format!("\x1b[<{code};{x};{y}M").into_bytes()
    } else if x < 224 && y < 224 {
        vec![0x1b, b'[', b'M', 32 + code, 32 + x as u8, 32 + y as u8]
    } else {
        Vec::new()
    }
}

pub fn cell_of(pos: Pos2, origin: Pos2, cell: (f32, f32)) -> (usize, usize) {
    let x = ((pos.x - origin.x) / cell.0.max(0.1)).floor();
    let y = ((pos.y - origin.y) / cell.1.max(0.1)).floor();
    (x.max(0.0) as usize, y.max(0.0) as usize)
}

/// 独立窗口（拖出去的标签）用的按键编码：直接复用主终端那一份 `key_bytes`，
/// 连同 DECCKM 之类的模式一起，保证两边发出的字节完全相同。
/// 可打印字符不走这里，由 `Event::Text` 原样送出。
pub fn detach_key_bytes(key: egui::Key, mods: &egui::Modifiers, modes: &KeyModes) -> Option<Vec<u8>> {
    key_bytes(key, mods, *modes)
}
