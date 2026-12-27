//! 终端绘制与交互：按行缓存 LayoutJob、选区、光标、滚动条、鼠标上报、搜索高亮。

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::config::{BellMode, CursorShape as CursorShapePref, TerminalSettings};
use crate::fonts::FontEngine;
use crate::chrome::Skin;
use crate::term::grid::{
    Cell, CursorShape, F_BLINK, F_BOLD, F_DIM, F_HIDDEN, F_INVERSE, F_ITALIC, F_STRIKE,
    F_UNDERLINE, Line, Modes, SelectKind, Selection, TermColor,
};
use crate::term::input::{self as ti, KeyModes};
use crate::term::{CachedRow, Term};
use crate::theme::{mix, with_alpha, Palette};
use crate::chrome;

pub struct ViewOutcome {
    pub resize: Option<(usize, usize)>,
    pub clipboard: Option<String>,
    pub focused: bool,
    pub more: bool,
    /// 处于“按任意键重连”提示状态时，任意按键都被吃掉并请求重连。
    pub reconnect: bool,
    /// 需要用户确认的多行粘贴（Tabby: warnOnMultilinePaste）。
    pub paste_confirm: Option<String>,
    /// Ctrl+点击命中的链接（Tabby 的 linkifier）。
    pub open_link: Option<String>,
}

/// 把剪贴板文本变成要发给远端的字节；多行且开启警告时先要用户确认。
pub(crate) fn paste_bytes_for(text: &str, ts: &crate::config::TerminalSettings, key_modes: KeyModes) -> Option<Vec<u8>> {
    let text = sanitize_paste(text, ts);
    if text.is_empty() {
        return Some(Vec::new());
    }
    let multiline = text.contains('\n') || text.contains('\r');
    if multiline && ts.warn_on_multiline_paste {
        return None;
    }
    Some(ti::paste_bytes(&text, key_modes))
}

/// 在整行文本里找光标所在的链接（http/https/www/邮箱），Tabby 用 linkifier 做同样的事。
pub fn link_at(text: &str, col: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if col >= chars.len() {
        return None;
    }
    let stop = |c: char| {
        c.is_whitespace()
            || matches!(c, '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | ',' | ';')
    };
    let mut a = col;
    while a > 0 && !stop(chars[a - 1]) {
        a -= 1;
    }
    let mut z = col;
    while z < chars.len() && !stop(chars[z]) {
        z += 1;
    }
    if z <= a {
        return None;
    }
    let token: String = chars[a..z].iter().collect();
    let t = token.trim_end_matches(['.', ':', ',', '?', '!']);
    if t.starts_with("http://") || t.starts_with("https://") || t.starts_with("www.") {
        return Some(t.to_string());
    }
    if let Some(at) = t.find('@') {
        if at > 0 && t[at + 1..].contains('.') && !t[at + 1..].starts_with('.') {
            return Some(format!("mailto:{t}"));
        }
    }
    None
}

pub fn show(
    ui: &mut Ui,
    term: &mut Term,
    skin: &Skin,
    fonts: &FontEngine,
    ts: &TerminalSettings,
    pal: &Palette,
    ctx: &Context,
    letter_spacing: f32,
    hotkeys: &std::collections::BTreeMap<String, Vec<String>>,
    // locked：有浮层（设置、表单、确认框、菜单）挡在上面时为 true。
    // egui 的 smooth_scroll_delta 是全局的，不挡的话滚轮会同时滚到底下的终端。
    locked: bool,
) -> ViewOutcome {
    let mut out = ViewOutcome { resize: None, clipboard: None, focused: false, more: false, reconnect: false, paste_confirm: None, open_link: None };

    let id = ui.scope_id().with("terminal");
    let (rect, resp) = ui.allocate_at_least(ui.available_size(), Sense::click_and_drag());
    // egui 不会因为点击就自动把焦点给可聚焦控件，控件自己 request；不这样做的话
    // 任何弹窗关闭后终端就再也拿不到键盘，点进去打字完全没反应。
    if ts.focus_follows_mouse && resp.hovered() && !resp.has_focus() {
        // Tabby: focusFollowsMouse —— 悬停即接管键盘
        term.want_focus = true;
    }
    if !locked && (term.want_focus || resp.clicked() || resp.drag_started()) {
        term.want_focus = false;
        resp.request_focus();
    }
    // 关键：egui 的 Memory::handle_input 在**任何 UI 代码跑之前**就把裸 Tab /
    // 方向键 / Esc 当成「焦点跳转」处理掉，终端因此永远收不到 Tab，
    // shell 的命令行补全完全失效。这里声明这些键归终端自己，
    // 别让焦点系统截走（xterm / Windows Terminal / Tabby 都是这个行为）。
    if resp.has_focus() || resp.clicked() {
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                resp.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }
    let focused = resp.has_focus();
    out.focused = focused;

    // 终端画面铺满整个面板，不圆角：圆角会让它与外层面板之间露出一圈底色缝隙。
    ui.painter().rect_filled(rect, CornerRadius::ZERO, pal.term_bg);

    let mut m = fonts.metrics;
    // Tabby 的 linePadding：额外行距直接进单元高度，行列计算与绘制都用它
    m.cell_h = (m.cell_h + ts.line_padding.max(0.0)).max(1.0);
    let pad = ts.padding;
    let cols = (((rect.width() - pad * 2.0) / m.advance.max(1.0)).floor() as usize).max(2);
    let rows = (((rect.height() - pad * 2.0) / m.cell_h.max(1.0)).floor() as usize).max(2);
    let resized = term.vt.grid.resize(cols, rows);
    if resized {
        out.resize = Some((cols, rows));
        term.row_cache.clear();
    }

    let origin = Pos2::new(rect.left() + pad, rect.top() + pad);
    let cell = (m.advance, m.cell_h);
    let grid = &mut term.vt.grid;

    let mouse_on = grid.modes.contains(Modes::MOUSE_CLICK)
        || grid.modes.contains(Modes::MOUSE_DRAG)
        || grid.modes.contains(Modes::MOUSE_MOTION);
    let key_modes = KeyModes::from(&grid.modes);
    let top_abs = grid.visible_top();
    let use_alt = grid.use_alt;

    let mut send: Vec<u8> = Vec::new();
    let mut clear_cache = false;
    let mut pending_clear = false;

    // ---- 键盘 ------------------------------------------------------
    // Tabby：断开后写“Press any key to reconnect”，下一次按键不是发给远端而是重连。
    if term.reconnect_offer && focused {
        let any_key = ctx.input(|i| {
            i.key_pressed(egui::Key::Enter)
                || i.key_pressed(egui::Key::Space)
                || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. } | egui::Event::Text(_)))
        });
        if any_key {
            term.reconnect_offer = false;
            out.reconnect = true;
        }
    }
    if focused && !locked && !term.reconnect_offer {
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            match ev {
                egui::Event::Key { key, pressed, modifiers, .. } => {
                    if !pressed {
                        continue;
                    }
                    if crate::app::app_shortcut_in(hotkeys, key, &modifiers).is_some() {
                        // 应用级快捷键不发给远端
                        continue;
                    }
                    // Tab 在终端有焦点时发给远端做命令补全，不让 egui 拿去做焦点切换
                    if key == Key::Tab && !modifiers.ctrl && !modifiers.alt {
                        if let Some(bytes) = ti::key_bytes(key, &modifiers, key_modes) {
                            send.extend(bytes);
                        }
                        ctx.input_mut(|i| i.consume_key(modifiers, Key::Tab));
                        continue;
                    }
                    match (key, modifiers.ctrl, modifiers.shift) {
                        (Key::C, true, true) => {
                            let t = grid.selected_text();
                            if !t.is_empty() {
                                out.clipboard = Some(t);
                            }
                            continue;
                        }
                        (Key::V, true, true) => {
                            let text = read_clipboard();
                            match paste_bytes_for(&text, ts, key_modes) {
                                Some(bytes) => send.extend(bytes),
                                None => out.paste_confirm = Some(text.clone()),
                            }
                            continue;
                        }
                        (Key::A, true, true) => {
                            // Tabby/xterm 的 selectAll：整段回滚区 + 屏幕
                            let first = -(grid.scrollback.len() as i32);
                            let last = grid.rows as i32 - 1;
                            grid.select(Some(Selection {
                                anchor: (0, first),
                                focus: (grid.cols as u32, last),
                                kind: SelectKind::Char,
                            }));
                            clear_cache = true;
                            continue;
                        }
                        _ => {}
                    }
                    if let Some(bytes) = ti::key_bytes(key, &modifiers, key_modes) {
                        send.extend(bytes);
                    }
                }
                egui::Event::Text(text) => {
                    if !text.is_empty() {
                        // Tabby: altIsMeta —— Alt+字母送高位字节，而不是 ESC 前缀
                        if ts.alt_is_meta && ctx.input(|i| i.modifiers.alt) {
                            send.extend(ti::text_bytes_meta(&text, true));
                        } else {
                            send.extend(ti::text_bytes(&text, &Modifiers::NONE));
                        }
                    }
                }
                egui::Event::Ime(ime_ev) => match ime_ev {
                    egui::ImeEvent::Preedit { text, .. } => term.ime_preedit = text,
                    egui::ImeEvent::Commit(text) => {
                        term.ime_preedit.clear();
                        send.extend(ti::text_bytes(&text, &Modifiers::NONE));
                    }
                    _ => {}
                },
                egui::Event::Paste(text) => {
                    match paste_bytes_for(&text, ts, key_modes) {
                        Some(bytes) => send.extend(bytes),
                        None => out.paste_confirm = Some(text.clone()),
                    }
                }
                egui::Event::Copy | egui::Event::Cut => {
                    let t = grid.selected_text();
                    if t.is_empty() {
                        send.push(0x03);
                    } else {
                        out.clipboard = Some(t);
                    }
                }
                _ => {}
            }
        }
    } else {
        term.ime_preedit.clear();
    }

    if ts.scroll_on_input && !send.is_empty() && grid.scroll_offset != 0 && !grid.use_alt {
        grid.scroll_to(0);
        clear_cache = true;
    }

    // ---- 鼠标 ------------------------------------------------------
    let mods = ctx.input(|i| i.modifiers);
    // 指针事件自带按下时的修饰键；比全局 modifiers 更准（也便于无头测试注入组合键）
    let press_mods: Modifiers = ctx.input(|i| {
        i.events
            .iter()
            .rev()
            .find_map(|e| match e {
                egui::Event::PointerButton { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(mods)
    });
    // 拖选时指针很容易滑出终端矩形（拖到状态栏、标签栏甚至窗口外）。
    // 之前 hover 一旦被 `rect.contains` 过滤掉，选区就不再更新，而且下面那条
    // 「点在外面就清空选区」的分支会直接把刚选中的内容抹掉——表现就是
    // 「稍微出界拖动就断，选字特别卡顿」。改成：按住不放期间不看边界，
    // 只把算出来的行列夹回可视网格。
    let dragging = !locked && resp.is_pointer_button_down_on();
    let hover = if locked {
        None
    } else {
        ctx.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()))
            .filter(|pp| pp.is_finite() && (dragging || rect.contains(*pp)))
    };
    let break_chars: Vec<char> = ts.word_chars.chars().collect();

    if let Some(pp) = hover {
        let cell_idx = ti::cell_of(pp, origin, cell);
        let abs = top_abs + (cell_idx.1.min(rows.saturating_sub(1)) as i32);
        if mouse_on && !mods.shift {
            if resp.drag_started_by(egui::PointerButton::Primary) {
                send.extend(ti::mouse_bytes(button_of(ctx), cell_idx, key_modes, false, false, &mods));
            }
            if resp.dragged() && (grid.modes.contains(Modes::MOUSE_DRAG) || grid.modes.contains(Modes::MOUSE_MOTION)) {
                send.extend(ti::mouse_bytes(button_of(ctx), cell_idx, key_modes, true, false, &mods));
            }
            if ctx.input(|i| i.pointer.any_released()) {
                send.extend(ti::mouse_bytes(button_of(ctx), cell_idx, key_modes, false, true, &mods));
            }
        } else if resp.clicked() && press_mods.shift && grid.selection.is_some() {
            // Tabby/xterm：Shift+点击把选区从锚点拉到点击处
            if let Some(sel) = grid.selection {
                grid.select(Some(Selection { anchor: sel.anchor, focus: (cell_idx.0 as u32, abs), kind: sel.kind }));
            }
        } else if resp.clicked() && press_mods.ctrl {
            // Tabby 的 linkifier：Ctrl+点击打开链接
            let row_text = grid.row_text(abs);
            if let Some(link) = link_at(&row_text, cell_idx.0) {
                out.open_link = Some(link);
            }
        } else if resp.drag_started() || resp.double_clicked() || resp.triple_clicked() {
            // 单击不产生选区：之前 `resp.clicked()` 也会建一个 1 格宽的高亮块，
            // 于是随便点一下终端就出现一个色块。选区只在按住拖动、
            // 或双击（选词）/三击（选行）时建立。
            let kind = if resp.triple_clicked() && ts.triple_click_line {
                SelectKind::Line
            } else if resp.double_clicked() {
                SelectKind::Word
            } else {
                SelectKind::Char
            };
            let sel = match kind {
                SelectKind::Char => {
                    let (a, b) = (cell_idx.0 as u32, cell_idx.0 as u32 + 1);
                    Selection { anchor: (a, abs), focus: (b, abs), kind }
                }
                SelectKind::Word => {
                    let (a, b) = grid.word_range(cell_idx.0 as u32, abs, &break_chars);
                    Selection { anchor: (a, abs), focus: (b, abs), kind }
                }
                // 三击选「整行」= 整条逻辑行：落在折行的任何一段都要向两侧扩展，
                // 否则复制长输出会在换行处被啃掉半截。
                SelectKind::Line => {
                    let (ys, ye) = grid.logical_range(abs);
                    Selection { anchor: (0, ys), focus: (grid.line_end(ye), ye), kind }
                }
            };
            grid.select(Some(sel));
        } else if resp.clicked() {
            grid.select(None);
        } else if resp.dragged() {
            if let Some(sel) = grid.selection {
                // 出界时把列夹回网格内，指针在窗口外也能继续把选区拖到头/尾行
                let col = (cell_idx.0.min(cols.saturating_sub(1))) as u32;
                let focus = match sel.kind {
                    SelectKind::Char => (col, abs),
                    SelectKind::Word => {
                        let (a, b) = grid.word_range(col, abs, &break_chars);
                        (if sel.anchor.0 <= a { b } else { a }, abs)
                    }
                    // 拖过折行时焦点吸附到逻辑行边界
                    SelectKind::Line => {
                        let (_, ye) = grid.logical_range(abs);
                        (grid.line_end(ye), ye)
                    }
                };
                grid.select(Some(Selection { anchor: sel.anchor, focus, kind: sel.kind }));
            }
        }
    } else if resp.clicked() && grid.selection.is_some() {
        grid.select(None);
    }
    // 选中即复制。之前这段嵌在 `hover` 块里判 `drag_stopped`：
    // 松手时指针一旦出界就整个跳过，双击选词、三击选行也根本不复制，
    // 实测这个设置项形同不存在。改成「主键释放且选区非空」，与指针位置无关。
    let primary_released = ctx.input(|i| i.pointer.button_released(egui::PointerButton::Primary));
    if !locked && ts.copy_on_select && primary_released {
        let t = grid.selected_text();
        if !t.is_empty() {
            out.clipboard = Some(t);
        }
    }

    // ---- 右键 / 中键（Tabby: rightClick、pasteOnMiddleClick）-----------
    // Windows 上 Tabby 默认把右键当作“粘贴”，有选区时才走菜单。
    // right_click_consumed 决定后面还弹不弹右键菜单：之前两个都会触发，
    // 于是设成“直接粘贴”时右键既粘了又弹菜单。
    let mut right_click_consumed = false;
    // 必须指针确实在本终端矩形内：之前只判「本帧有右键释放」，
    // 于是在侧栏、标签栏、甚至设置面板上点右键都会往终端里粘贴。
    if !locked && hover.is_some() && ctx.input(|i| i.pointer.button_released(egui::PointerButton::Secondary)) {
        let has_sel = grid.selection.is_some();
        match (ts.right_click, has_sel) {
            (crate::config::RightClickAction::Clipboard, false) => {
                right_click_consumed = true;
                let text = read_clipboard();
                if !text.is_empty() {
                    match paste_bytes_for(&text, ts, key_modes) {
                        Some(bytes) => {
                            send.extend(bytes);
                            out.more = true;
                        }
                        None => out.paste_confirm = Some(text.clone()),
                    }
                }
            }
            _ => {}
        }
    }
    if ts.paste_on_middle_click
        && !locked
        && hover.is_some()
        && ctx.input(|i| i.pointer.button_released(egui::PointerButton::Middle))
    {
        let text = read_clipboard();
        if !text.is_empty() {
            match paste_bytes_for(&text, ts, key_modes) {
                Some(bytes) => {
                    send.extend(bytes);
                    out.more = true;
                }
                None => out.paste_confirm = Some(text.clone()),
            }
        }
    }

    // ---- 滚轮 ------------------------------------------------------
    let scroll = if locked { 0.0 } else { ctx.input(|i| i.smooth_scroll_delta().y) };
    if scroll.abs() > 0.5 && hover.is_some() {
        let lines = (scroll / m.cell_h).round() as i32;
        // egui 约定：delta 描述「内容该怎么动」，y > 0 表示内容往下走 = 往回翻历史；
        // scroll_offset 同样是「离底部往回多少行」，两者同号。之前相减且两个分支判据互相矛盾，滚轮整体反向。
        let up = lines > 0;
        let cell_idx = hover.map(|h| ti::cell_of(h, origin, cell)).unwrap_or((0, 0));
        if mouse_on && (mods.alt || use_alt && !grid.modes.contains(Modes::ALT_SCROLL)) {
            for _ in 0..lines.abs() {
                send.extend(ti::wheel_bytes(up, cell_idx, key_modes, &Modifiers::NONE));
            }
        } else if mouse_on && use_alt && grid.modes.contains(Modes::ALT_SCROLL) {
            for _ in 0..lines.abs() {
                send.extend(if up { b"\x1b[A".to_vec() } else { b"\x1b[B".to_vec() });
            }
        } else if mouse_on {
            for _ in 0..lines.abs() {
                send.extend(ti::wheel_bytes(up, cell_idx, key_modes, &Modifiers::NONE));
            }
        } else {
            let max = grid.max_scroll() as i32;
            let target = (grid.scroll_offset as i32 + lines).clamp(0, max) as usize;
            if grid.scroll_to(target) {
                clear_cache = true;
            }
        }
        out.more = true;
    }

    // ---- 滚动条 ----------------------------------------------------
    if !ts.hide_scrollbar && !use_alt && grid.max_scroll() > 0 {
        let total = (grid.scrollback.len() + grid.rows) as f32;
        let from = (1.0 - (grid.scroll_offset as f32 + grid.rows as f32) / total).clamp(0.0, 1.0);
        let to = (1.0 - grid.scroll_offset as f32 / total).clamp(0.0, 1.0);
        if let Some(t) = chrome::thin_scrollbar(ui, id, rect, from, to, skin) {
            let max = grid.max_scroll();
            let target = ((1.0 - t) * max as f32).round().clamp(0.0, max as f32) as usize;
            grid.scroll_to(target);
            clear_cache = true;
            out.more = true;
        }
    }

    // ---- 右键菜单 --------------------------------------------------
    let mut do_clear = false;
    let menu_allowed = !locked && !right_click_consumed;
    if menu_allowed {
    resp.clone().context_menu(|ui| {
        if ui.button(skin.icons.copy() + " 复制").clicked() {
            let t = grid.selected_text();
            if !t.is_empty() {
                out.clipboard = Some(t);
            }
            ui.close();
        }
        if ui.button(skin.icons.paste() + " 粘贴").clicked() {
            let text = read_clipboard();
            if !text.is_empty() {
                send.extend(ti::paste_bytes(&text, key_modes));
            }
            ui.close();
        }
        if ui.button("清屏").clicked() {
            do_clear = true;
            ui.close();
        }
    });
    }
    if do_clear {
        // 连着远端 → 发 Ctrl+L 让它自己清屏重画提示符（等同手敲 clear）；
        // 只有本机预览才在本地抹网格。逻辑集中在 Term::clear_screen / clear_via_remote。
        if let Some(bytes) = term.clear_via_remote() {
            send.extend(bytes);
            out.more = true;
        } else {
            clear_cache = true;
            pending_clear = true;
        }
    }

    // 焦点变化时按 DECSET 1004 上报（vim / tmux 需要）
    if key_modes.focus_events && term.focus_reported != focused {
        term.focus_reported = focused;
        term.send(&ti::focus_bytes(focused));
    }
    if !send.is_empty() {
        term.send(&send);
    }
    if pending_clear {
        term.clear_screen();
    } else if clear_cache {
        term.row_cache.clear();
    }
    if pending_clear {
        ctx.request_repaint();
    }

    // ---- 绘制 ------------------------------------------------------
    let p = ui.painter();
    let now = ctx.input(|i| i.time);
    let grid = &term.vt.grid;
    let blink_phase = if !ts.cursor_blink || !grid.cursor_blinking {
        true
    } else {
        ((now * 1000.0 / ts.blink_ms.max(150) as f64) as i64 % 2) == 0
    };
    if focused && ts.cursor_blink && grid.cursor_blinking {
        ctx.request_repaint_after(std::time::Duration::from_millis((ts.blink_ms as u64).max(120)));
    }

    let style_rev = term.style_revision;
    let selection = grid.selection;
    let mut used: std::collections::HashSet<(u64, u64, u64)> = std::collections::HashSet::new();

    for i in 0..rows {
        let abs = top_abs + i as i32;
        let y = origin.y + i as f32 * m.cell_h;
        let Some(line) = grid.line_at(abs) else { continue };

        let key = (line.id, line.revision, style_rev);
        used.insert(key);
        let cached: &CachedRow = match term.row_cache.get(&key) {
            Some(c) => c,
            None => {
                let row = build_row(&p, line, pal, fonts, m.cell_h, letter_spacing);
                term.row_cache.insert(key, row);
                term.row_cache.get(&key).unwrap()
            }
        };
        let galley = cached.galley.clone();

        for (start, width, color) in &cached.bg {
            if color.a() == 0 {
                continue;
            }
            let r = Rect::from_min_size(
                Pos2::new(origin.x + *start as f32 * m.advance, y),
                Vec2::new(*width as f32 * m.advance, m.cell_h),
            );
            p.rect_filled(r, CornerRadius::ZERO, *color);
        }

        if let Some(sel) = selection {
            let ((x0, y0), (x1, y1)) = sel.ordered();
            if abs >= y0 && abs <= y1 {
                let a = if abs == y0 { x0 } else { 0 };
                let b = if abs == y1 { x1 } else { grid.cols as u32 };
                if b > a {
                    let r = Rect::from_min_size(
                        Pos2::new(origin.x + a as f32 * m.advance, y),
                        Vec2::new((b - a) as f32 * m.advance, m.cell_h),
                    );
                    p.rect_filled(r, 2u8, with_alpha(pal.selection, 0.75));
                }
            }
        }

        if term.search.open && !term.search.query.is_empty() {
            for (mi, (row, s, e)) in term.search.matches.iter().enumerate() {
                if *row != abs || *e <= *s {
                    continue;
                }
                let r = Rect::from_min_size(
                    Pos2::new(origin.x + *s as f32 * m.advance, y),
                    Vec2::new((*e - *s) as f32 * m.advance, m.cell_h),
                );
                let cur = mi == term.search.current;
                p.rect_filled(r, CornerRadius::same(2), if cur { pal.search_hit_current } else { with_alpha(pal.search_hit, 0.55) });
            }
        }

        let gy = y + (m.cell_h - galley.size().y).max(0.0) / 2.0;
        p.galley(Pos2::new(origin.x, gy), galley, pal.term_fg);
    }

    if term.row_cache.len() > rows.saturating_mul(3).max(128) {
        term.row_cache.retain(|k, _| used.contains(k));
    }

    // ---- 光标 ------------------------------------------------------
    let cur = grid.cursor;
    let cur_row = cur.y as i32 - top_abs;
    let cursor_visible = grid.cursor_visible && cur_row >= 0 && (cur_row as usize) < rows;
    if cursor_visible && blink_phase {
        let cy = origin.y + cur_row as f32 * m.cell_h;
        let cx = origin.x + cur.x as f32 * m.advance;
        let cell_rect = Rect::from_min_size(Pos2::new(cx, cy), Vec2::new(m.advance, m.cell_h));
        let glyph = grid
            .lines()
            .get(cur.y as usize)
            .and_then(|l| l.cells.get(cur.x as usize))
            .map(|c| c.ch)
            .unwrap_or(' ');
        let shape = match ts.cursor_shape {
            CursorShapePref::Block => grid.cursor_shape,
            CursorShapePref::Beam => CursorShape::Beam,
            CursorShapePref::Underline => CursorShape::Underline,
            CursorShapePref::Hollow => CursorShape::Hollow,
        };
        let bold_id = if fonts.has_bold_face { fonts.mono_bold.clone() } else { fonts.mono.clone() };
        match shape {
            CursorShape::Block => {
                p.rect_filled(cell_rect, 2u8, pal.cursor);
                if glyph != ' ' {
                    p.galley(
                        Pos2::new(cell_rect.left(), cy + (m.cell_h - fonts.row_height_of(&bold_id, ctx)) / 2.0),
                        ctx.fonts_mut(|f| f.layout(glyph.to_string(), bold_id, pal.cursor_text, f32::INFINITY)),
                        pal.cursor_text,
                    );
                }
            }
            CursorShape::Beam => {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(cell_rect.left(), cell_rect.top() + 1.0),
                        Vec2::new(2.0, cell_rect.height() - 2.0),
                    ),
                    CornerRadius::same(1),
                    pal.cursor,
                );
            }
            CursorShape::Underline => {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(cell_rect.left(), cell_rect.bottom() - 2.0),
                        Vec2::new(cell_rect.width(), 2.0),
                    ),
                    CornerRadius::same(1),
                    pal.cursor,
                );
            }
            CursorShape::Hollow => {
                p.rect_stroke(cell_rect, CornerRadius::same(2), Stroke::new(1.4, pal.cursor), StrokeKind::Middle);
            }
        }
    }

    // IME 组字
    if !term.ime_preedit.is_empty() && cursor_visible {
        let cy = origin.y + cur_row as f32 * m.cell_h;
        let cx = origin.x + cur.x as f32 * m.advance;
        let w = term.ime_preedit.chars().count() as f32 * m.advance;
        let r = Rect::from_min_size(Pos2::new(cx, cy), Vec2::new(w, m.cell_h));
        p.rect(r, CornerRadius::same(2), with_alpha(pal.accent, 0.14), Stroke::new(1.0, pal.accent), StrokeKind::Middle);
        // 输入法候选文字画在终端格子上，必须用终端自身的配色：
        // 浅色外壳 + 深色终端时 pal.text 是深字，落在黑底上完全看不见。
        p.text(Pos2::new(cx, cy), Align2::LEFT_TOP, term.ime_preedit.clone(), fonts.mono.clone(), pal.term_fg);
    }

    // 响铃闪烁
    if ts.bell == BellMode::Visual && term.bell_flash > 0.0 && now - term.bell_flash < 0.28 {
        let a = (0.28 - (now - term.bell_flash)) * 0.9;
        // 响铃闪烁同属终端内部效果，跟随主题 ANSI 黄而不是界面的语义色。
        p.rect_filled(rect, CornerRadius::ZERO, with_alpha(pal.color_index(3), a.max(0.0) as f32));
    }

    if focused {
        ctx.send_viewport_cmd(egui::ViewportCommand::IMERect(rect));
    }
    out
}

// ------------------------------------------------------------ 行构建

fn build_row(
    p: &egui::Painter,
    line: &Line,
    pal: &Palette,
    fonts: &FontEngine,
    cell_h: f32,
    letter_spacing: f32,
) -> CachedRow {
    let mut job = LayoutJob::default();
    job.break_on_newline = false;
    let mut bg: Vec<(u32, u32, Color32)> = Vec::new();
    let cols = line.cells.len();
    let mut col = 0usize;

    while col < cols {
        let cell = line.cells[col];
        if cell.width == 0 {
            col += 1;
            continue;
        }
        let (fg, bgc, flags) = resolve(&cell, pal);
        let start = col;
        let wide = cell.width == 2;
        let mut text = String::new();
        text.push(if flags & F_HIDDEN != 0 { ' ' } else { normalize(cell.ch) });
        col += cell.width.max(1) as usize;

        if !wide {
            while col < cols {
                let c2 = line.cells[col];
                if c2.width == 0 {
                    col += 1;
                    continue;
                }
                let (f2, b2, fl2) = resolve(&c2, pal);
                if (f2, b2, fl2) != (fg, bgc, flags) || c2.width == 2 {
                    break;
                }
                text.push(if fl2 & F_HIDDEN != 0 { ' ' } else { normalize(c2.ch) });
                col += 1;
            }
        }

        let width = (col - start) as u32;
        if bgc.a() > 0 {
            bg.push((start as u32, width, bgc));
        }

        let fmt = TextFormat {
            font_id: pick_font(flags, fonts),
            color: fg,
            extra_letter_spacing: letter_spacing,
            line_height: Some(cell_h),
            italics: flags & F_ITALIC != 0,
            underline: if flags & F_UNDERLINE != 0 { Stroke::new(1.0, fg) } else { Stroke::NONE },
            strikethrough: if flags & F_STRIKE != 0 { Stroke::new(1.0, fg) } else { Stroke::NONE },
            valign: egui::Align::Center,
            ..Default::default()
        };
        job.append(&text, 0.0, fmt);
    }

    CachedRow { galley: p.layout_job(job), bg }
}

fn normalize(c: char) -> char {
    match c {
        '\u{0}' | '\u{a0}' => ' ',
        c if (c as u32) < 0x20 => ' ',
        c => c,
    }
}

fn pick_font(flags: u8, fonts: &FontEngine) -> FontId {
    if flags & F_BOLD != 0 && fonts.has_bold_face {
        fonts.mono_bold.clone()
    } else if flags & F_ITALIC != 0 && fonts.has_italic_face {
        fonts.mono_italic.clone()
    } else {
        fonts.mono.clone()
    }
}

fn resolve(cell: &Cell, pal: &Palette) -> (Color32, Color32, u8) {
    let mut flags = cell.flags;
    let mut fg = resolve_color(cell.fg, pal, false);
    let mut bg = resolve_color(cell.bg, pal, true);
    if flags & F_INVERSE != 0 {
        std::mem::swap(&mut fg, &mut bg);
        flags &= !F_INVERSE;
    }
    if flags & F_DIM != 0 {
        fg = mix(fg, bg, 0.35);
    }
    if flags & F_BLINK != 0 {
        flags &= !F_BLINK;
    }
    (fg, bg, flags)
}

fn resolve_color(c: TermColor, pal: &Palette, is_bg: bool) -> Color32 {
    if c.is_default() {
        if is_bg {
            Color32::TRANSPARENT
        } else {
            pal.term_fg
        }
    } else if c.is_indexed() {
        pal.color_index(c.index())
    } else {
        let v = c.rgb_value();
        Color32::from_rgb(((v >> 16) & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, (v & 0xFF) as u8)
    }
}

fn button_of(ctx: &Context) -> u8 {
    ctx.input(|i| {
        if i.pointer.button_down(egui::PointerButton::Secondary) {
            2
        } else if i.pointer.button_down(egui::PointerButton::Middle) {
            1
        } else {
            0
        }
    })
}

impl FontEngine {
    /// 光标重绘时需要的行高（避免再查一次字体缓存）。
    pub fn row_height_of(&self, _id: &FontId, _ctx: &Context) -> f32 {
        self.metrics.row_height
    }
}

/// Tabby 的粘贴处理：默认去掉行尾空白，可选把换行折成空格。
pub fn sanitize_paste(text: &str, ts: &crate::config::TerminalSettings) -> String {
    let mut t = text.to_string();
    if ts.replace_newlines_with_spaces_on_paste {
        t = t.replace('\n', " ").replace('\r', " ");
        return t;
    }
    if ts.trim_whitespace_on_paste {
        t = t.lines().map(|l| l.trim_end()).collect::<Vec<_>>().join("
");
    }
    t
}

pub(crate) fn read_clipboard() -> String {
    arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .unwrap_or_default()
}
