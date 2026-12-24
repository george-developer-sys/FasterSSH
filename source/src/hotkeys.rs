//! 可编辑热键：对齐 Tabby 的 `hotkeys.util.ts` + `hotkeys.service.ts`。
//!
//! - 按键名与 Tabby 一致：字母大写、方向键去掉 `Arrow`、`,`/`[`/`]`/`-`/`=` 用字符本身。
//! - 修饰键顺序固定为 Ctrl → Win → Alt → Shift（`getKeystrokeName`）。
//! - 一条热键可以是**多键序列**（空格分隔），匹配逻辑同 `matchActiveHotkey`：
//!   取最近的按键历史，命中的最长序列胜出。

use std::collections::BTreeMap;

use egui::{Key, Modifiers};

/// (动作 id, 中文名, 默认按键)。id 用 Tabby 的点分命名，方便对照 configDefaults.windows.yaml。
pub const DEFAULTS: &[(&str, &str, &[&str])] = &[
    ("app:new-tab", "新建标签", &["Ctrl-Shift-T"]),
    ("app:close-tab", "关闭标签", &["Ctrl-Shift-W"]),
    ("app:next-tab", "下一个标签", &["Ctrl-Shift-Right", "Ctrl-Tab"]),
    ("app:previous-tab", "上一个标签", &["Ctrl-Shift-Left", "Ctrl-Shift-Tab"]),
    ("app:toggle-sidebar", "显示 / 隐藏侧栏", &["Ctrl-B"]),
    ("app:preferences", "打开设置", &["Ctrl-,"]),
    ("app:search", "终端内搜索", &["Ctrl-Shift-F"]),
    ("app:copy", "复制选中内容", &["Ctrl-Shift-C", "Ctrl-Insert"]),
    ("app:paste", "粘贴", &["Ctrl-Shift-V", "Shift-Insert"]),
    ("app:select-all", "全选终端内容", &["Ctrl-Shift-A"]),
    ("app:reconnect", "重新连接", &["Ctrl-Shift-R"]),
    ("app:quick-connect", "快速连接（配置文件选择器）", &["Ctrl-Shift-E"]),
    ("app:command-selector", "命令选择器", &["Ctrl-Shift-P"]),
    ("app:fullscreen", "全屏", &["F11", "Alt-Enter"]),
    ("app:open-start-page", "打开起始页", &[]),
    ("app:increase-font", "放大终端字体", &["Ctrl-=", "Ctrl-+"]),
    ("app:decrease-font", "缩小终端字体", &["Ctrl--"]),
    ("app:reset-font", "还原终端字体", &["Ctrl-0"]),
    ("app:split-right", "分屏：拆到右边", &["Ctrl-Shift-S"]),
    ("app:split-bottom", "分屏：拆到下面", &["Ctrl-Shift-D"]),
    ("app:split-left", "分屏：拆到左边", &[]),
    ("app:split-top", "分屏：拆到上面", &[]),
    ("app:pane-nav-right", "面板焦点：右", &["Ctrl-Alt-Right"]),
    ("app:pane-nav-left", "面板焦点：左", &["Ctrl-Alt-Left"]),
    ("app:pane-nav-up", "面板焦点：上", &["Ctrl-Alt-Up"]),
    ("app:pane-nav-down", "面板焦点：下", &["Ctrl-Alt-Down"]),
    ("app:pane-nav-previous", "面板焦点：上一个", &["Ctrl-Alt-["]),
    ("app:pane-nav-next", "面板焦点：下一个", &["Ctrl-Alt-]"]),
    ("app:pane-maximize", "最大化当前面板", &["Ctrl-Alt-Enter"]),
    ("app:pane-increase-horizontal", "面板加宽", &["Ctrl-Alt-Shift-Right"]),
    ("app:pane-decrease-horizontal", "面板变窄", &["Ctrl-Alt-Shift-Left"]),
    ("app:pane-increase-vertical", "面板加高", &["Ctrl-Alt-Shift-Down"]),
    ("app:pane-decrease-vertical", "面板变矮", &["Ctrl-Alt-Shift-Up"]),
    ("app:close-pane", "关闭当前面板", &[]),
    ("app:save-layout", "把布局存为配置文件", &[]),
    ("app:tab-1", "切到第 1 个标签", &["Alt-1"]),
    ("app:tab-2", "切到第 2 个标签", &["Alt-2"]),
    ("app:tab-3", "切到第 3 个标签", &["Alt-3"]),
    ("app:tab-4", "切到第 4 个标签", &["Alt-4"]),
    ("app:tab-5", "切到第 5 个标签", &["Alt-5"]),
    ("app:tab-6", "切到第 6 个标签", &["Alt-6"]),
    ("app:tab-7", "切到第 7 个标签", &["Alt-7"]),
    ("app:tab-8", "切到第 8 个标签", &["Alt-8"]),
    ("app:tab-9", "切到第 9 个标签", &["Alt-9"]),
    ("app:tab-10", "切到第 10 个标签", &["Alt-0"]),
    ("app:pane-nav-1", "面板 1", &["Ctrl-Alt-1"]),
    ("app:pane-nav-2", "面板 2", &["Ctrl-Alt-2"]),
    ("app:pane-nav-3", "面板 3", &["Ctrl-Alt-3"]),
    ("app:pane-nav-4", "面板 4", &["Ctrl-Alt-4"]),
    ("app:pane-nav-5", "面板 5", &["Ctrl-Alt-5"]),
    ("app:pane-nav-6", "面板 6", &["Ctrl-Alt-6"]),
    ("app:pane-nav-7", "面板 7", &["Ctrl-Alt-7"]),
    ("app:pane-nav-8", "面板 8", &["Ctrl-Alt-8"]),
    ("app:pane-nav-9", "面板 9", &["Ctrl-Alt-9"]),
];

/// Tabby 的 getKeystrokeName：修饰键按固定顺序，按键名在后。
pub fn keystroke(m: &Modifiers, key: Key) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if m.ctrl {
        parts.push("Ctrl");
    }
    // Windows/Linux 上 egui 的 command 就是 Ctrl，只有 macOS 才代表 ⌘；
    // 不做这个区分的话，真实的 Ctrl 组合会被写成 "Ctrl-Win-E" 而匹配不上。
    if m.command && cfg!(target_os = "macos") {
        parts.push("Win");
    }
    if m.alt {
        parts.push("Alt");
    }
    if m.shift {
        parts.push("Shift");
    }
    let name = key_name(key);
    parts.push(name);
    parts.join("-")
}

fn key_name(key: Key) -> &'static str {
    match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Plus => "+",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Semicolon => ";",
        Key::Colon => ":",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::Quote => "'",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::Enter => "Enter",
        Key::Space => "Space",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Insert => "Insert",
        Key::Escape => "Escape",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        _ => "?",
    }
}

/// 反向解析：把 "Ctrl-Shift-S" 变成 (Modifiers, Key)。用于录入框与匹配。
pub fn parse_keystroke(text: &str) -> Option<(Modifiers, Key)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut m = Modifiers::NONE;
    // 减号键会写成 "Ctrl--"（修饰键 + 分隔符 + 键名 "-"）
    if text == "-" || text.ends_with("--") {
        let mod_part = text.trim_end_matches('-');
        for p in mod_part.split('-').filter(|s| !s.is_empty()) {
            match p.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => m.ctrl = true,
                "alt" => m.alt = true,
                "shift" => m.shift = true,
                "win" | "meta" | "cmd" | "super" | "command" => m.command = true,
                _ => return None,
            }
        }
        return Some((m, Key::Minus));
    }
    let parts: Vec<&str> = text.split('-').collect();
    let (key_part, mods) = parts.split_last()?;
    for p in mods {
        match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => m.ctrl = true,
            "alt" => m.alt = true,
            "shift" => m.shift = true,
            "win" | "meta" | "cmd" | "super" | "command" => m.command = true,
            _ => return None,
        }
    }
    let key = match key_part.to_ascii_uppercase().as_str() {
        "A" => Key::A,
        "B" => Key::B,
        "C" => Key::C,
        "D" => Key::D,
        "E" => Key::E,
        "F" => Key::F,
        "G" => Key::G,
        "H" => Key::H,
        "I" => Key::I,
        "J" => Key::J,
        "K" => Key::K,
        "L" => Key::L,
        "M" => Key::M,
        "N" => Key::N,
        "O" => Key::O,
        "P" => Key::P,
        "Q" => Key::Q,
        "R" => Key::R,
        "S" => Key::S,
        "T" => Key::T,
        "U" => Key::U,
        "V" => Key::V,
        "W" => Key::W,
        "X" => Key::X,
        "Y" => Key::Y,
        "Z" => Key::Z,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        "LEFT" => Key::ArrowLeft,
        "RIGHT" => Key::ArrowRight,
        "UP" => Key::ArrowUp,
        "DOWN" => Key::ArrowDown,
        "ENTER" | "RETURN" => Key::Enter,
        "SPACE" => Key::Space,
        "TAB" => Key::Tab,
        "BACKSPACE" => Key::Backspace,
        "DELETE" | "DEL" => Key::Delete,
        "INSERT" => Key::Insert,
        "ESCAPE" | "ESC" => Key::Escape,
        "HOME" => Key::Home,
        "END" => Key::End,
        "PAGEUP" => Key::PageUp,
        "PAGEDOWN" => Key::PageDown,
        "[" => Key::OpenBracket,
        "]" => Key::CloseBracket,
        "," => Key::Comma,
        "." => Key::Period,
        ";" => Key::Semicolon,
        "/" => Key::Slash,
        "\\" => Key::Backslash,
        "'" => Key::Quote,
        "=" => Key::Equals,
        "+" => Key::Plus,
        "-" => Key::Minus,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        _ => return None,
    };
    Some((m, key))
}

/// 一条热键：空格分隔的按键序列（Tabby 的 sequence）。
pub fn split_sequence(text: &str) -> Vec<String> {
    text.split_whitespace().map(|s| s.to_ascii_lowercase()).collect()
}

pub fn defaults_map() -> BTreeMap<String, Vec<String>> {
    let mut m = BTreeMap::new();
    for (id, _, keys) in DEFAULTS {
        m.insert((*id).to_string(), keys.iter().map(|k| k.to_string()).collect());
    }
    m
}

/// 用户配置覆盖默认值；用户写了空列表就表示“显式解绑”。
pub fn effective(user: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, Vec<String>> {
    let mut map = defaults_map();
    for (k, v) in user {
        map.insert(k.clone(), v.clone());
    }
    map
}

/// Tabby 的 matchActiveHotkey：按键历史末尾要完整对上某条序列，最长者胜出。
pub fn matching(map: &BTreeMap<String, Vec<String>>, history: &[String]) -> Option<String> {
    if history.is_empty() {
        return None;
    }
    let low: Vec<String> = history.iter().map(|k| k.to_ascii_lowercase()).collect();
    let mut best: Option<(usize, String)> = None;
    for (id, seqs) in map {
        for raw in seqs {
            let seq = split_sequence(raw);
            if seq.is_empty() || seq.len() > low.len() {
                continue;
            }
            let tail = &low[low.len() - seq.len()..];
            if tail != seq.as_slice() {
                continue;
            }
            if best.as_ref().map(|(n, _)| seq.len() > *n).unwrap_or(true) {
                best = Some((seq.len(), id.clone()));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// 某个动作当前的所有绑定（给设置页展示）。
pub fn bindings_of(map: &BTreeMap<String, Vec<String>>, id: &str) -> Vec<String> {
    map.get(id).cloned().unwrap_or_default()
}

pub fn label_of(id: &str) -> &str {
    DEFAULTS.iter().find(|(i, _, _)| *i == id).map(|(_, l, _)| *l).unwrap_or(id)
}
