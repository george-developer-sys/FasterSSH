//! 界面绘制。所有函数都是 `GlassSshApp` 的方法，借用 `self.skin` 克隆出来的 `Skin`，
//! 从而可以和 `&mut self` 同时使用。

use egui::text::LayoutJob;
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, Pos2, Rect, ScrollArea,
    Sense, Stroke, StrokeKind, TextStyle, Ui, UiBuilder, Vec2, WidgetText,
};

use crate::app::{GlassSshApp, Overlay, Prompt, TabAct};
use crate::term::Term;
use crate::config::*;
use crate::chrome::{self, ButtonVariant, UiButton, Skin};
use crate::settings::input_frame;
use crate::shells::ShellKind;
use crate::ssh::{ConnState, HostKeyAnswer};
use crate::term::view as termview;
use crate::prism;
use crate::theme::{hex, with_alpha, Palette};

/// 全屏状态：优先用应用自己记的提示，其次问视口。
fn fullscreen_hint_active(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

fn clear_frame() -> Frame {
    Frame::new().fill(Color32::TRANSPARENT).stroke(Stroke::NONE).corner_radius(CornerRadius::ZERO).inner_margin(Margin::ZERO)
}

/// 标题行右侧五个整格高按钮：窗口控制键 3×46，工具键 2×46。
pub(crate) const CAPTION_W: f32 = 138.0;
pub(crate) const TOOL_W: f32 = 92.0;
/// 标签条里「+」预留的宽度，不能让横向滚动区把它挤到工具键上面。
const TAB_ADD_W: f32 = 36.0;

/// 侧栏宽度区间。默认 268，双击分隔条回到它。
const SIDEBAR_MIN: f32 = 196.0;
const SIDEBAR_MAX: f32 = 430.0;
const SIDEBAR_DEFAULT: f32 = 268.0;

/// 在指定矩形内放一个子 Ui。`salt` 决定子 Ui 的 id，必须稳定：
/// 否则控件 id 会随每帧控件数量漂移，点击状态会串到别的控件上。
/// ScrollArea 会对内容排版两遍（第一遍只为量出内容尺寸），同一控件的记录只保留最后一次。
fn keep_last_rects(mut v: Vec<(String, Rect)>) -> Vec<(String, Rect)> {
    let mut out: Vec<(String, Rect)> = Vec::with_capacity(v.len());
    for (k, r) in v.drain(..) {
        match out.iter_mut().find(|(ek, _)| *ek == k) {
            Some(e) => e.1 = r,
            None => out.push((k, r)),
        }
    }
    out
}

pub fn in_rect<R>(ui: &mut Ui, salt: &str, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(
        UiBuilder::new().id_salt(salt).max_rect(rect).layout(Layout::top_down(Align::Min)),
        add,
    )
    .inner
}

impl GlassSshApp {
    pub fn root(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let rect = ui.max_rect();
        self.screen = rect;
        // 记住用户拖到多大的窗口。之前 window_width/height 只在 main.rs 读一次，
        // 全代码没有任何写回，等于一个只读的死设置。
        // 最大化 / 全屏时 inner_rect 是虚拟尺寸，写回会让下次普通启动尺寸诡异。
        if !self.maximized && !fullscreen_hint_active(&ctx) && rect.is_positive() {
            let w = rect.width().round();
            let h = rect.height().round();
            let sw = self.cfg.settings.ui.window_width;
            let sh = self.cfg.settings.ui.window_height;
            if (sw - w).abs() > 2.0 || (sh - h).abs() > 2.0 {
                self.cfg.settings.ui.window_width = w;
                self.cfg.settings.ui.window_height = h;
                self.mark_dirty();
            }
        }
        let skin = self.skin.clone();
        // 上一帧改过主题/字体：此时 skin 已是新的，清掉用旧样式排好的行缓存
        if self.pending_invalidate {
            self.pending_invalidate = false;
            for t in &mut self.tabs {
                t.term.invalidate();
            }
            ctx.request_repaint();
        }
        self.handle_shortcuts(&ctx, now);

        chrome::backdrop(ui, rect, &skin);
        self.sidebar_rect = None;

        let sidebar_visible = self.cfg.settings.ui.sidebar_visible;
        let sidebar_width = self.cfg.settings.ui.sidebar_width;
        let status_visible = self.cfg.settings.ui.status_bar;

        // Tabby 的 appearance.tabsLocation：标签栏可在顶部或底部
        let tabs_bottom = self.cfg.settings.ui.tabs_location == TabsLocation::Bottom;
        // Tabby 的 appearance.tabsInFullscreen=false：全屏时收起标签栏（F11 / Alt-Enter 退出）
        let fullscreen = self
            .fullscreen_hint
            .unwrap_or_else(|| ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)));
        self.tab_bar_hidden = fullscreen && !self.cfg.settings.ui.tabs_in_fullscreen;
        if !self.tab_bar_hidden {
            if tabs_bottom {
                // 先占最下沿，状态栏自然排在它上面
                egui::Panel::bottom("tabbar").frame(clear_frame()).show(ui, |ui| self.tab_bar(ui, &skin));
            } else {
                egui::Panel::top("tabbar").frame(clear_frame()).show(ui, |ui| self.tab_bar(ui, &skin));
            }
        }

        if status_visible {
            egui::Panel::bottom("statusbar").frame(clear_frame()).show(ui, |ui| self.status_bar(ui, &skin, now));
        }

        if sidebar_visible {
            // 不用 egui 自带的 Panel::resizable：它的拖拽把手是在「显示面板那一刻」注册到父 Ui 的，
            // 而下面的 CentralPanel（终端有一整块 click_and_drag 区域）注册得更晚，命中栈里更靠后，
            // 于是边界上的拖动被终端抢走，面板只会一路钳到 min_size —— 表现就是「拖不动 / 立刻回弹」。
            // 改成自己持有宽度、把手在所有面板注册完之后再挂上去。
            let w = sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
            egui::Panel::left("sidebar")
                .resizable(false)
                .exact_size(w)
                .show_separator_line(false)
                .frame(clear_frame())
                .show(ui, |ui| self.sidebar(ui, &skin));
        }

        egui::CentralPanel::default().frame(clear_frame()).show(ui, |ui| self.center(ui, &skin));

        if sidebar_visible {
            self.sidebar_resize_handle(ui, &skin);
        }

        // 无边框窗口：缩放边要压在所有内容之上才抢得到拖动
        self.resize_edges(ui);

        if self.overlay != Overlay::None {
            self.overlay_layer(ui, &skin);
        }
        if self.prompt.is_some() {
            self.prompt_layer(ui, &skin);
        }
        self.menu_layer(ui, &skin);
        self.toast_layer(ui, &skin, now);

        // 拖出去的标签：真实多窗口（无窗口后端的无头测试里会退化成嵌入窗口）
        self.render_detached_windows(&ctx, now);

        if self.dirty {
            self.autosave(now);
        }
        if self.prompt.is_some() || self.overlay != Overlay::None || !self.status.is_empty() {
            ctx.request_repaint();
        }
    }

    /// 应用级快捷键（终端区域会跳过这些组合，见 term::view::show）。
    /// 为每个已拖出的标签维护一个独立窗口：主窗口发布标题/画面，
    /// 子窗口把键入送回主窗口的连接（eframe 的多 viewport 是 'static 闭包，
    /// 所以两边只通过 DetachShare 通信）。
    fn render_detached_windows(&mut self, ctx: &egui::Context, _now: f64) {
        if self.detached.is_empty() {
            return;
        }
        let ids: Vec<usize> = self.detached.clone();
        for tab_id in ids {
            let Some(idx) = self.tab_index(tab_id) else {
                self.recall_tab(tab_id);
                continue;
            };
            let Some(share) = self.detach_share(tab_id) else { continue };
            // 发布
            let title = self.tab_title(idx);
            let lines: Vec<String> = self.tabs[idx].term.vt.grid.text_lines(400).into_iter().map(|(_, t)| t).collect();
            {
                let mut t = share.title.lock().unwrap();
                *t = title.clone();
            }
            {
                let mut l = share.lines.lock().unwrap();
                *l = lines;
            }
            // 取回键入
            let pending: Vec<u8> = {
                let mut q = share.input.lock().unwrap();
                q.drain(..).collect()
            };
            if !pending.is_empty() {
                self.tabs[idx].term.send(&pending);
            }
            {
                let km = crate::term::input::KeyModes::from(&self.tabs[idx].term.vt.grid.modes);
                let mut m = share.modes.lock().unwrap();
                *m = km;
            }
            {
                // 独立窗口改大小 = 改远端终端尺寸（Tabby 的 detached tab 同样发 window-change）
                let (w, h) = {
                    let sz = share.size.lock().unwrap();
                    (sz[0], sz[1])
                };
                if w > 20.0 && h > 20.0 {
                    let mut m = self.fonts.metrics;
                    m.cell_h += self.cfg.settings.terminal.line_padding;
                    let (cols, rows) = crate::app::grid_size_for(w, h, m.advance, m.cell_h, 44.0);
                    if self.tabs[idx].term.set_grid_size(cols, rows) {
                        self.tabs[idx].term.notify_resize(cols, rows);
                    }
                }
            }
            if *share.recall.lock().unwrap() {
                self.recall_tab(tab_id);
                continue;
            }
            let builder = egui::ViewportBuilder::default()
                .with_title(format!("{title} — FasterSSH"))
                .with_inner_size([900.0, 600.0]);
            let s2 = share.clone();
            ctx.show_viewport_deferred(
                egui::ViewportId::from_hash_of(("detached-tab", tab_id)),
                builder,
                move |ui, _class| {
                    if ui.input(|i| i.viewport().close_requested()) {
                        *s2.closed.lock().unwrap() = true;
                    }
                    let pal_t = ui.style().visuals.widgets.inactive.fg_stroke.color;
                    let title = s2.title.lock().unwrap().clone();
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(title).strong().color(pal_t));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("收回主窗口").clicked() {
                                *s2.recall.lock().unwrap() = true;
                            }
                        });
                    });
                    ui.separator();
                    let sr = ui.max_rect();
                    {
                        let mut sz = s2.size.lock().unwrap();
                        *sz = [sr.width().max(1.0), sr.height().max(1.0)];
                    }
                    let events: Vec<egui::Event> = ui.input(|i| i.events.clone());
                    for ev in events {
                        match ev {
                            egui::Event::Text(txt) => {
                                let mut q = s2.input.lock().unwrap();
                                q.extend_from_slice(txt.as_bytes());
                            }
                            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                                let km = *s2.modes.lock().unwrap();
                                if let Some(bytes) = crate::term::input::detach_key_bytes(key, &modifiers, &km) {
                                    let mut q = s2.input.lock().unwrap();
                                    q.extend_from_slice(&bytes);
                                }
                            }
                            _ => {}
                        }
                    }
                    let lines = s2.lines.lock().unwrap().clone();
                    egui::ScrollArea::vertical().id_salt("detached-screen").auto_shrink([false, false]).show(ui, |ui| {
                        ui.style_mut().spacing.item_spacing.y = 0.0;
                        for line in &lines {
                            ui.monospace(line.as_str());
                        }
                        if lines.is_empty() {
                            ui.monospace("（等待远端输出…）");
                        }
                    });
                },
            );
            // 用户直接关掉子窗口（而不是点「收回主窗口」）：把标签接回来，别留在半分离态。
            if *share.closed.lock().unwrap() {
                self.recall_tab(tab_id);
            }
        }
    }

    /// 自绘的侧栏拖拽条。在所有面板注册完之后调用，因此命中优先级高于终端区域。
    fn sidebar_resize_handle(&mut self, ui: &mut Ui, skin: &Skin) {
        let Some(side) = self.sidebar_rect else { return };
        let screen = ui.max_rect();
        let x = side.right();
        // 命中条向两侧各延伸若干点：只留 1px 的话手指几乎按不到，
        // 但也不能太宽，否则会吃掉终端左侧的选中操作。
        let grab = 7.0f32;
        let rect = Rect::from_min_max(
            Pos2::new(x - grab, screen.top() + self.tab_bar_rect.map_or(0.0, |r| r.height())),
            Pos2::new(x + grab, screen.bottom()),
        );
        let resp = ui.interact(rect, ui.scope_id().with(egui::IdSalt::new("sidebar-resize-handle")), Sense::drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }

        if resp.dragged() {
            let dx = resp.drag_delta().x;
            let cur = self.cfg.settings.ui.sidebar_width;
            let next = (cur + dx).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
            if (next - cur).abs() > 0.2 {
                self.cfg.settings.ui.sidebar_width = next;
                self.mark_dirty();
                ui.ctx().request_repaint();
            }
        }
        if resp.double_clicked() {
            self.cfg.settings.ui.sidebar_width = SIDEBAR_DEFAULT;
            self.mark_dirty();
            ui.ctx().request_repaint();
        }

        // 静态时是一条发丝分隔线，hover / 拖动时加粗并染上强调色，明确「这里可以拖」。
        let pal = &skin.pal;
        let hot = resp.dragged() || resp.hovered();
        ui.painter().vline(
            x,
            rect.y_range(),
            Stroke::new(if hot { 3.0 } else { 1.0 }, if hot { pal.accent } else { pal.border }),
        );
    }

    /// 无边框窗口的缩放手柄。
    ///
    /// `with_decorations(false)` 之后系统不再提供边框，但 `ViewportCommand::BeginResize`
    /// 仍可用（egui-winit 会转成 winit 的 `drag_resize_window`），所以自己在八条边上触发它。
    /// 这些交互项在最后一帧注册，命中优先级高于内容区。
    fn resize_edges(&mut self, ui: &mut Ui) {
        let r = self.screen;
        if r.width() < 1.0 {
            return;
        }
        let t = 6.0f32;
        let c = 16.0f32;
        use egui::ResizeDirection as D;
        let edges: [(&str, Rect, D, egui::CursorIcon); 8] = [
            ("n", Rect::from_min_max(pos2(r.left() + c, r.top()), pos2(r.right() - c, r.top() + t)), D::North, egui::CursorIcon::ResizeVertical),
            ("s", Rect::from_min_max(pos2(r.left() + c, r.bottom() - t), pos2(r.right() - c, r.bottom())), D::South, egui::CursorIcon::ResizeVertical),
            ("w", Rect::from_min_max(pos2(r.left(), r.top() + c), pos2(r.left() + t, r.bottom() - c)), D::West, egui::CursorIcon::ResizeHorizontal),
            ("e", Rect::from_min_max(pos2(r.right() - t, r.top() + c), pos2(r.right(), r.bottom() - c)), D::East, egui::CursorIcon::ResizeHorizontal),
            ("nw", Rect::from_min_max(r.min, pos2(r.left() + c, r.top() + c)), D::NorthWest, egui::CursorIcon::ResizeNorthWest),
            ("ne", Rect::from_min_max(pos2(r.right() - c, r.top()), r.max - vec2(-0.0, c)), D::NorthEast, egui::CursorIcon::ResizeNorthEast),
            ("sw", Rect::from_min_max(pos2(r.left(), r.bottom() - c), pos2(r.left() + c, r.bottom())), D::SouthWest, egui::CursorIcon::ResizeNorthEast),
            ("se", Rect::from_min_max(pos2(r.right() - c, r.bottom() - c), r.max), D::SouthEast, egui::CursorIcon::ResizeNorthWest),
        ];
        for (name, rect, dir, cursor) in edges {
            let resp = ui.interact(rect, ui.scope_id().with(egui::IdSalt::new(format!("resize-{name}"))), Sense::drag());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(cursor);
            }
            if resp.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, now: f64) {
        let events = ctx.input(|i| i.events.clone());
        // 有浮层（设置、表单、确认框、选择器、菜单）时，用户的所有输入都只属于最顶层窗口：
        // 应用级热键一律不生效，否则在设置里打字会顺手切标签、开分屏、关面板。
        let modal = self.modal_up();
        let capturing = self.hotkey_capture.is_some();
        for ev in events {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = ev else { continue };
            log::debug!("[按键] {key:?} {modifiers:?}");
            if capturing {
                // 录入模式：这一帧的按键只归录入框，别的窗口一律不响应。
                let ks = crate::hotkeys::keystroke(&modifiers, key);
                let (id, slot) = self.hotkey_capture.take().expect("上面判过");
                if ks == "Escape" {
                    self.toast("已取消录入");
                } else if ks.ends_with('?') {
                    // 认不出的键继续等，不要把 "?" 写进配置
                    self.hotkey_capture = Some((id, slot));
                } else {
                    self.set_hotkey(&id, slot, ks.clone());
                    self.toast(format!("已绑定 {ks}"));
                }
                continue;
            }
            if modal {
                continue;
            }
            // 用户可编辑的热键表（含多键序列）优先，未命中的组合留给终端
            if let Some(cmd) = self.hotkey_cmd(key, &modifiers, now) {
                self.dispatch_cmd(ctx, cmd);
            }
        }
    }

    /// 执行一条应用命令；命令选择器与热键走同一条路径（Tabby 的 commands.service）。
    pub(crate) fn dispatch_cmd(&mut self, ctx: &egui::Context, cmd: crate::app::AppCmd) {
        use crate::app::AppCmd;
        match cmd {
            AppCmd::SwitchTab(n) => {
                let vis = self.visible_tabs();
                if let Some(&i) = vis.get(n) {
                    // 分屏标签恢复到最后聚焦的面板（Tabby 的 focusedTab）
                    let target = match self.tabs[i].split.as_ref() {
                        Some(g) => self.tab_index(g.focused).unwrap_or(i),
                        None => i,
                    };
                    self.active = target;
                    self.tabs[target].term.want_focus = true;
                    self.pending_invalidate = true;
                }
            }
            AppCmd::Split(side) => {
                self.split_pane(side);
                self.pending_invalidate = true;
            }
            AppCmd::PaneNav(side) => {
                if self.pane_nav(side) {
                    self.pending_invalidate = true;
                }
            }
            AppCmd::PaneStep(d) => {
                if self.pane_nav_linear(d) {
                    self.pending_invalidate = true;
                }
            }
            AppCmd::PaneGoto(n) => {
                if self.pane_nav_index(n) {
                    self.pending_invalidate = true;
                }
            }
            AppCmd::PaneMaximize => {
                self.toggle_pane_maximize();
                self.pending_invalidate = true;
            }
            AppCmd::PaneResize(d) => {
                if self.resize_pane(d) {
                    self.pending_invalidate = true;
                }
            }
            AppCmd::ClosePane => {
                let a = self.active;
                if self.pane_host_index(a).is_some() {
                    self.close_tab(ctx, a);
                } else {
                    self.request_close_tab(ctx, a);
                }
            }
            AppCmd::SaveLayout => {
                self.layout_naming = true;
                self.layout_draft = String::new();
            }
            AppCmd::StartPage => {
                self.open_start_page();
                self.pending_invalidate = true;
            }
            AppCmd::CommandPalette => {
                self.palette_open = true;
                self.palette_query = String::new();
                self.palette_selected = 0;
            }
            AppCmd::NewTab => match self.selected_session_index() {
                Some(i) => self.open_session(i),
                None => self.open_default_local(),
            },
            AppCmd::CloseTab => {
                let a = self.active;
                self.request_close_tab(ctx, a);
            }
            AppCmd::NextTab => self.cycle_tab(1),
            AppCmd::PrevTab => self.cycle_tab(-1),
            AppCmd::ToggleFullscreen => {
                let on = !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
            }
            AppCmd::ToggleSidebar => {
                let v = !self.cfg.settings.ui.sidebar_visible;
                self.cfg.settings.ui.sidebar_visible = v;
                self.mark_dirty();
            }
            AppCmd::Settings => self.overlay = Overlay::Settings,
            AppCmd::Search => {
                let a = self.active;
                if let Some(t) = self.tabs.get_mut(a) {
                    t.term.search.open = !t.term.search.open;
                    if t.term.search.open {
                        self.focus_term_search = Some(a);
                    }
                }
            }
            AppCmd::Copy => {
                let a = self.active;
                if let Some(t) = self.tabs.get_mut(a) {
                    let text = t.term.vt.grid.selected_text();
                    if text.is_empty() {
                        self.toast("没有选中内容");
                    } else {
                        ctx.copy_text(text);
                        self.toast("已复制选中文本");
                    }
                }
            }
            AppCmd::Paste => {
                let a = self.active;
                let text = crate::term::view::read_clipboard();
                if text.is_empty() {
                    self.toast("剪贴板是空的");
                } else if let Some(t) = self.tabs.get_mut(a) {
                    let ts = self.cfg.settings.terminal.clone();
                    let km = t.term.key_modes();
                    match crate::term::view::paste_bytes_for(&text, &ts, km) {
                        Some(bytes) => {
                            if !bytes.is_empty() {
                                t.term.send(&bytes);
                                self.toast("已粘贴");
                            }
                        }
                        None => self.paste_confirm = Some((a, text)),
                    }
                }
            }
            AppCmd::SelectAll => {
                let a = self.active;
                if let Some(t) = self.tabs.get_mut(a) {
                    let rows = t.term.rows();
                    t.term.vt.grid.select_all(rows);
                    self.toast("已全选终端内容");
                }
            }
            AppCmd::FontBigger => self.bump_font(ctx, 1.0),
            AppCmd::FontSmaller => self.bump_font(ctx, -1.0),
            AppCmd::FontReset => self.bump_font(ctx, 0.0),
            AppCmd::Reconnect => self.reconnect(),
            AppCmd::QuickConnect => self.open_selector(),
        }
    }

    fn bump_font(&mut self, ctx: &egui::Context, delta: f32) {
        let cur = self.cfg.settings.fonts.term_size;
        self.cfg.settings.fonts.term_size = if delta == 0.0 {
            crate::config::FontSettings::default().term_size
        } else {
            (cur + delta).clamp(8.0, 48.0)
        };
        self.mark_dirty();
        self.refresh_fonts_ctx(ctx);
    }


    // ---------------------------------------------------------- 标签栏

    fn tab_bar(&mut self, ui: &mut Ui, skin: &Skin) {
        let icons = skin.icons;
        let ctx = ui.ctx().clone();
        let height = 44.0;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        self.tab_bar_rect = Some(rect);
        // 本帧的命中矩形全部重录：拖窗口与独立窗口判定要靠它排除控件区域
        self.icon_rects.retain(|(k, _)| !k.starts_with("tb-") && !k.starts_with("sr-") && !k.starts_with("win-"));
        // 工具条站的是“外壳”层，用发丝线与内容区分，而不是一块圆角卡片。
        chrome::chrome_bar(ui, rect, skin);

        // 左：侧栏开关（侧栏收起时同样常驻，随时能再打开）
        let left = Rect::from_min_max(rect.min, pos2(rect.left() + 38.0, rect.bottom()));
        let mut toggle_sidebar = false;
        in_rect(ui, "tab:sidebar", left, |ui| {
            // 图标按钮要在 44 高的标签条里垂直居中，否则贴着上边很突兀
            let pad = ((left.height() - 30.0) * 0.5).max(0.0);
            ui.add_space(pad);
            ui.horizontal(|ui| {
                ui.add_space(5.0);
                let hb = chrome::icon_button(ui, "tb-sidebar", &icons.sidebar(), 30.0, skin)
                    .on_hover_text("显示 / 隐藏会话栏 (Ctrl+B)");
                self.hamburger_rect = Some(hb.rect);
                if hb.clicked() {
                    toggle_sidebar = true;
                }
            });
        });

        // 中：标签页。右端要给「工具按钮 + 窗口控制键」让位，否则标签会顶到关闭键下面。
        let cap_w = CAPTION_W;
        let tabs = Rect::from_min_max(
            pos2(rect.left() + 44.0, rect.top() + 6.0),
            pos2(rect.right() - cap_w - TOOL_W - 10.0, rect.bottom() - 4.0),
        );
        let mut activate: Option<usize> = None;
        let mut close_tab: Option<usize> = None;
        let mut new_tab = false;
        let mut rects: Vec<(usize, Rect)> = Vec::new();
        let mut drag_from: Option<usize> = None;
        let show_options = self.cfg.settings.ui.show_tab_options;
        in_rect(ui, "tab:strip", tabs, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                // 横向 ScrollArea 默认吃掉整条可用宽度，「+」会被挤到标签栏右端之外，
                // 标签一多就和工具键重叠并抢走它们的点击。这里先给「+」留出预算。
                let scroll_w = (tabs.width() - TAB_ADD_W - 4.0).max(80.0);
                ScrollArea::horizontal().id_salt("tabs").max_width(scroll_w).show(ui, |ui| {
                    let metas: Vec<(usize, String, egui::Color32, Option<u32>, u8, f32)> = self
                        .tabs
                        .iter()
                        .enumerate()
                        // 分屏面板属于同一个标签，不在标签栏里各占一格
                        .filter(|(_, t)| t.in_group.is_none())
                        .map(|(i, t)| {
                            (
                                i,
                                if t.pinned {
                                    format!("{} •", self.tab_title(i))
                                } else {
                                    self.tab_title(i)
                                },
                                self.tab_dot(i),
                                if t.session.color == 0 { None } else { Some(t.session.color) },
                                t.term.vt.grid.progress,
                                // Tabby 的 flexTabs：均分整条标签栏；否则按内容限宽
                                if self.cfg.settings.ui.flex_tabs {
                                    (tabs.width() / self.tabs.len().max(1) as f32).max(90.0)
                                } else if t.preview {
                                    200.0
                                } else {
                                    260.0
                                },
                            )
                        })
                        .collect();
                    for (i, title, dot, color_hex, progress, max_w) in metas {
                        let color = color_hex.map(hex);
                        let (resp, hit) = chrome::tab_item(
                            ui,
                            Id::unique(("tab", i)),
                            &title,
                            dot,
                            i == self.active,
                            self.cfg.settings.ui.show_tab_close,
                            show_options,
                            Some(i + 1),
                            color,
                            progress,
                            max_w,
                            skin,
                        );
                        rects.push((i, resp.rect));
                        if resp.drag_started() || resp.dragged() {
                            drag_from = Some(i);
                        }
                        if resp.clicked() {
                            activate = Some(i);
                        }
                        // Tabby：中键关闭、双击重命名、右键或“…”打开菜单
                        if hit.close || resp.middle_clicked() {
                            close_tab = Some(i);
                        }
                        if resp.double_clicked() {
                            self.tab_menu = Some(i);
                            self.tab_action(&ctx, TabAct::Rename);
                        }
                        if hit.options || resp.secondary_clicked() {
                            self.tab_menu = Some(i);
                            self.tab_menu_anchor = Some(resp.rect);
                            self.tab_menu_fresh = 3;
                        }
                    }
                });
                let add = chrome::icon_button(ui, "tab-add", &icons.add(), 28.0, skin)
                    .on_hover_text("新建标签 (Ctrl-Shift-T)");
                self.icon_rects.push(("tb-add".into(), add.rect));
                if add.clicked() {
                    new_tab = true;
                }
            });
        });

        // 右：工具键与窗口键并排（绘制在标签条之后，见下面的 tab:caption）
        let mut open_term_search = false;
        let mut open_settings = false;

        if toggle_sidebar {
            let v = !self.cfg.settings.ui.sidebar_visible;
            self.cfg.settings.ui.sidebar_visible = v;
            // 展开侧栏时直接可以打字搜索，收起时无需聚焦
            self.focus_session_search = v;
            self.mark_dirty();
        }
        if let Some(i) = activate {
            self.active = i;
            if i < self.tabs.len() {
                self.tabs[i].term.want_focus = true;
            }
        }
        if let Some(i) = close_tab {
            self.request_close_tab(&ctx, i);
        }
        // Tabby 的标签拖拽重排：拖到另一个标签上就换位
        self.tab_rects = rects.clone();
        if let Some(from) = drag_from {
            if let Some(pp) = ctx.input(|i| i.pointer.interact_pos()) {
                // rects 里存的是 (self.tabs 下标, 矩形)，但 enumerate 的下标只数可见项；
                // 有分屏面板时两者不等，用 enumerate 下标会插到错误位置。
                if let Some((_, (to, _))) = rects.iter().enumerate().find(|(_, (_, r))| r.contains(pp)) {
                    if *to != from {
                        self.move_tab(from, *to);
                    }
                } else if pp.y > rect.bottom() + 26.0 || pp.y < rect.top() - 26.0 || pp.x < rect.left() - 40.0 || pp.x > rect.right() + 40.0 {
                    // 拖出标签栏 → 独立窗口（tabDrag.service + hostWindow.openNewWindow）
                    // 阈值不能只有 6px：重排时手一抖就被判成拖出，弹出一个新窗口。
                    if !self.detach_tab(from) {
                        self.toast("起始页与分屏面板不能单独拖出成窗");
                    }
                }
            }
        }
        if new_tab {
            match self.selected_session_index() {
                Some(i) => self.open_session(i),
                None => self.open_default_local(),
            }
        }
        // ── 右端按钮群：终端搜索、设置，再加三个窗口控制键 ──────────────
        // 无边框窗口（见 main.rs 的 with_decorations(false)），窗口键必须自己画、
        // 自己发 ViewportCommand。工具键复用同一个整格高控件，五个键才会等大、同一条基准线。
        {
            let maxed = self.maximized;
            let strip = Rect::from_min_max(
                pos2(rect.right() - CAPTION_W - TOOL_W, rect.top()),
                pos2(rect.right(), rect.bottom()),
            );
            in_rect(ui, "tab:caption", strip, |ui| {
                let cell_h = strip.height();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let cell = |ui: &mut Ui, key: &str, glyph: &str, kind: chrome::WinButton| {
                        let id = ui.scope_id().with(egui::IdSalt::new(format!("cell-{key}")));
                        chrome::win_button(ui, id, glyph, kind, cell_h, skin)
                    };
                    let g = icons.search();
                    let r = cell(ui, "search", &g, chrome::WinButton::Tool)
                        .on_hover_text("在终端输出中搜索 (Ctrl+Shift+F)");
                    self.icon_rects.push(("tb-search".into(), r.rect));
                    if r.clicked() {
                        open_term_search = true;
                    }
                    let g = icons.settings();
                    let r = cell(ui, "settings", &g, chrome::WinButton::Tool).on_hover_text("设置 (Ctrl+,)");
                    self.icon_rects.push(("tb-settings".into(), r.rect));
                    if r.clicked() {
                        open_settings = true;
                    }
                    let g = icons.minimize();
                    let r = cell(ui, "min", &g, chrome::WinButton::Minimize);
                    self.icon_rects.push(("win-min".into(), r.rect));
                    if r.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    let g = if maxed { icons.restore() } else { icons.maximize() };
                    let r = cell(ui, "max", &g, chrome::WinButton::Maximize);
                    self.icon_rects.push(("win-max".into(), r.rect));
                    if r.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
                    }
                    let g = icons.close();
                    let r = cell(ui, "close", &g, chrome::WinButton::Close);
                    self.icon_rects.push(("win-close".into(), r.rect));
                    if r.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
            // 工具键的响应要等这一格画完再判：放在绘制之前会让本帧的点击落空
            if open_term_search {
                let a = self.active;
                if let Some(t) = self.tabs.get_mut(a) {
                    t.term.search.open = !t.term.search.open;
                    if t.term.search.open {
                        self.focus_term_search = Some(a);
                    }
                }
            }
            if open_settings {
                self.overlay = Overlay::Settings;
            }
        }

        // ── 拖动窗口：只有标题行里没被任何控件占用的空白处才生效 ──────
        // 不能用 ui.interact 铺一整条 Sense::drag()：实测那会把标签和按钮的点击一起吃掉。
        // 改成拿本帧记录下来的所有可交互矩形做排除判断。
        {
            let pressed = ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
            let ppos = ctx.input(|i| i.pointer.interact_pos());
            if let (true, Some(pp)) = (pressed, ppos) {
                let in_bar = rect.contains(pp);
                let mut on_widget = false;
                if let Some(h) = self.hamburger_rect {
                    on_widget |= h.contains(pp);
                }
                on_widget |= rects.iter().any(|(_, r)| r.contains(pp));
                on_widget |= self.icon_rects.iter().any(|(_, r)| r.contains(pp));
                if in_bar && !on_widget {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
            }
            // 双击空白处切换最大化，与系统标题栏行为一致
            if let Some(pp) = ppos {
                if rect.contains(pp) && ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
                    let mut on_widget = self.icon_rects.iter().any(|(_, r)| r.contains(pp));
                    if let Some(h) = self.hamburger_rect {
                        on_widget |= h.contains(pp);
                    }
                    on_widget |= rects.iter().any(|(_, r)| r.contains(pp));
                    if !on_widget {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!self.maximized));
                    }
                }
            }
        }

        let _ = height;
    }

    // ---------------------------------------------------------- 侧栏

    fn sidebar(&mut self, ui: &mut Ui, skin: &Skin) {
        self.sidebar_rect = Some(ui.max_rect());
        // 贴边面板：整块铺满、不圆角、不投影，与右侧内容区只隔一条发丝线。
        // 之前是「浮在底色上的圆角卡片」，和标签栏/终端各自一块圆角矩形，
        // 拼起来就是用户说的割裂感。
        let rect = ui.max_rect();
        chrome::chrome_bar(ui, rect, skin);
        {
            let p = ui.painter();
            p.vline(
                rect.right() - 0.5,
                rect.y_range(),
                Stroke::new(1.0, skin.pal.border),
            );
        }
        let pal = &skin.pal;
        let icons = &skin.icons;
        let inner = rect.shrink2(vec2(16.0, 10.0));

        // 顶部：iOS 的大标题，工具按钮一律收进标签栏
        let head = Rect::from_min_max(inner.min, Pos2::new(inner.right(), inner.top() + 34.0));
        in_rect(ui, "ui3:head", head, |ui| {
            ui.horizontal(|ui| {
                ui.label(WidgetText::from("会话").size(prism::text::TITLE3).color(pal.text_strong));
            });
        });

        // 搜索框与下方「快速连接」框共用 chrome::field_h / chrome::pill_frame，
        // 保证两个胶囊的高度、圆角、内边距、描边完全一致。
        let ui_px = skin.ui_px(ui);
        let input_h = chrome::field_h(ui_px);
        let search = Rect::from_min_max(Pos2::new(inner.left(), head.bottom() + 8.0), Pos2::new(inner.right(), head.bottom() + 8.0 + input_h));
        let mut q = self.sidebar_query.clone();
        let grab_focus = self.focus_session_search;
        let mut search_used = Rect::ZERO;
        in_rect(ui, "ui4:search", search, |ui| {
            let mut buf = q.clone();
            // 与下方「快速连接」用**完全相同**的外框宽度：以前为了塞放大镜减了 30px，
            // 结果两个胶囊一长一短。放大镜改成叠在胶囊右端的内边距上，不参与宽度计算。
            let r = ui.add(
                egui::TextEdit::singleline(&mut buf)
                    .hint_text("搜索会话 / 主机")
                    .id_salt("session-search")
                    .frame(chrome::pill_frame(skin))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(search.width())
                    .min_size(Vec2::new(search.width(), input_h - 18.0))
                    .font(FontSel::body(ui)),
            );
            search_used = r.rect;
            let p = ui.painter();
            p.text(
                Pos2::new(search_used.right() - 19.0, search_used.center().y),
                egui::Align2::CENTER_CENTER,
                icons.search(),
                icons.font(ui_px * 0.82),
                pal.text_faint,
            );
            if grab_focus {
                r.request_focus();
            }
            if r.changed() {
                q = buf;
            }
        });
        self.search_rect = Some(search_used);
        if grab_focus {
            self.focus_session_search = false;
        }
        if q != self.sidebar_query {
            self.sidebar_query = q;
        }

        // 列表
        let label_h = 11.0f32 * 1.45 + 3.0;
        // 底部固定三行：标题 + 输入框 + 一行按钮
        let foot_btn_h = (ui_px * 1.32 + 14.0).max(30.0);
        let bottom_h = label_h + input_h + 8.0 + foot_btn_h + 24.0;
        let list_rect = Rect::from_min_max(Pos2::new(inner.left(), search.bottom() + 8.0), Pos2::new(inner.right(), inner.bottom() - bottom_h));
        let mut connect: Option<usize> = None;
        let mut edit: Option<usize> = None;
        let mut del: Option<usize> = None;
        let mut toggle_fav: Option<usize> = None;
        let query_empty = self.sidebar_query.trim().is_empty();
        let rows = self.tree_rows();
        let sessions = self.cfg.sessions.clone();
        let mut fold_toggle: Option<String> = None;
        let mut open_all: Option<String> = None;
        let mut edit_group: Option<String> = None;
        let mut open_local: Option<ShellKind> = None;

        in_rect(ui, "ui5:list_rect", list_rect, |ui| {
            ScrollArea::vertical().id_salt("sb-list").auto_shrink([false, false]).show(ui, |ui| {
                if sessions.is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        ui.label(WidgetText::from(if query_empty { "还没有保存的会话" } else { "没有匹配的会话" }).color(pal.text_dim));
                        ui.label(WidgetText::from("点击下方“新建会话”，或按 Ctrl-Shift-E 快速连接").color(pal.text_faint).size(prism::text::CAPTION2));
                    });
                }
                // 本机终端：直接起 ConPTY，不需要先建配置文件
                self.local_row_rects.clear();
                if !self.local_shells.is_empty() {
                    ui.add_space(4.0);
                    ui.label(WidgetText::from("本机终端").size(prism::text::CAPTION).color(pal.text_faint));
                    for sh in self.local_shells.iter() {
                        let name = sh.label();
                        if !query_empty && !name.to_lowercase().contains(&self.sidebar_query.trim().to_lowercase()) {
                            continue;
                        }
                        let resp = chrome::nav_item(
                            ui,
                            Id::unique(("local", sh.kind.id())),
                            &icons.terminal(),
                            &name,
                            Some(&sh.path.to_string_lossy()),
                            false,
                            None,
                            Some(pal.accent),
                            0.0,
                            skin,
                        );
                        self.local_row_rects.push((sh.kind.id().to_string(), resp.rect));
                        if resp.clicked() {
                            open_local = Some(sh.kind);
                        }
                    }
                    ui.add_space(8.0);
                }
                for row in rows {
                  match row {
                    crate::config::TreeRow::Group { id, title, depth, collapsed, count } => {
                        ui.add_space(10.0);
                        if title.is_empty() {
                            continue;
                        }
                        let mark = if collapsed { "\u{25b8}" } else { "\u{25be}" };
                        // 整行可点：宽度铺满，命中区域不再依赖图标列
                        let glyph = self
                            .cfg
                            .groups
                            .iter()
                            .find(|g| g.id == *id)
                            .and_then(|g| icons.by_name(&g.icon))
                            .map(|g| format!("{g} "))
                            .unwrap_or_default();
                        let label = format!("{}{mark} {glyph}{title} ({count})", "\u{a0}".repeat(depth * 2));
                        let r = ui.add(
                            egui::Button::new(WidgetText::from(label).color(pal.text_dim).size(prism::text::CAPTION))
                                .min_size(vec2(ui.available_width(), 26.0)),
                        );
                        if r.clicked() {
                            fold_toggle = Some(id.clone());
                        }
                        r.context_menu(|ui| {
                            if ui.button("打开组内全部").clicked() {
                                open_all = Some(id.clone());
                                ui.close();
                            }
                            if ui.button("编辑分组…").clicked() {
                                edit_group = Some(id.clone());
                                ui.close();
                            }
                        });
                    }
                    crate::config::TreeRow::Profile { index, depth } => {
                        let idx = index;
                        let s = &sessions[idx];
                        let indent: String = "\u{a0}".repeat(depth * 2);
                    let running = self.tab_of_session(&s.id);
                    let connected = running.map(|t| self.tabs[t].term.connected()).unwrap_or(false);
                    let is_active = running == Some(self.active);
                    let dot = if connected {
                        pal.ok
                    } else if running.is_some() {
                        pal.warn
                    } else if s.color != 0 {
                        hex(s.color)
                    } else {
                        pal.text_faint
                    };
                    let sub = format!(
                        "{}{}{}:{}",
                        if s.user.is_empty() { "" } else { &s.user },
                        if s.user.is_empty() { "" } else { "@" },
                        s.host,
                        if s.port == 0 { 22 } else { s.port }
                    );
                    let resp = chrome::nav_item(
                        ui,
                        Id::unique(("nav", s.id.clone())),
                        &icons.terminal(),
                        &format!("{indent}{}", s.display()),
                        Some(&sub),
                        is_active,
                        if s.favorite { Some("★") } else { None },
                        Some(dot),
                        0.0,
                        skin,
                    );
                    // 单击即连接；已开过这个会话就切到对应标签（双击等价于两次单击）
                    if resp.clicked() {
                        match running {
                            Some(t) => self.active = t,
                            None => connect = Some(idx),
                        }
                    }
                    let mut ctx_menu = Vec::new();
                    resp.context_menu(|ui| {
                        if ui.button("连接").clicked() {
                            ctx_menu.push(0);
                            ui.close();
                        }
                        if ui.button("编辑").clicked() {
                            ctx_menu.push(1);
                            ui.close();
                        }
                        if ui.button("收藏").clicked() {
                            ctx_menu.push(2);
                            ui.close();
                        }
                        if ui.button("删除").clicked() {
                            ctx_menu.push(3);
                            ui.close();
                        }
                    });
                    match ctx_menu.first() {
                        Some(0) => connect = Some(idx),
                        Some(1) => edit = Some(idx),
                        Some(2) => toggle_fav = Some(idx),
                        Some(3) => del = Some(idx),
                        _ => {}
                    }
                    let _ = resp.on_hover_text("单击连接，右键可编辑 / 收藏 / 删除");
                    }
                  }
                }
            });
        });
        if let Some(kind) = open_local {
            self.drop_start_page();
            self.open_local(kind);
        }
        if let Some(id) = fold_toggle {
            log::info!("折叠分组 {id}");
            self.toggle_group(&id);
            self.pending_invalidate = true;
        }
        if let Some(id) = edit_group {
            self.begin_edit_group(Some(&id));
        }
        if let Some(id) = open_all {
            self.open_all_in_group(&id);
        }
        let _ = sessions;

        if let Some(i) = connect {
            self.open_session(i);
        }
        if let Some(i) = edit {
            self.editing = self.cfg.sessions[i].clone();
            self.edit_target = Some(i);
            self.editing_password = self.cfg.secret(&password_key(&self.editing.id)).unwrap_or_default();
            self.editing_passphrase = self.cfg.secret(&passphrase_key(&self.editing.id)).unwrap_or_default();
            self.overlay = Overlay::EditSession;
            self.form_epoch += 1;
        }
        if let Some(i) = toggle_fav {
            self.cfg.sessions[i].favorite = !self.cfg.sessions[i].favorite;
            self.mark_dirty();
        }
        if let Some(i) = del {
            self.delete_session(i);
        }

        // 底部：快速连接 + 连接 / 新建会话
        let foot = Rect::from_min_max(Pos2::new(inner.left(), inner.bottom() - bottom_h + 8.0), inner.max);
        let mut do_quick = false;
        let mut do_new = false;
        self.foot_rects.clear();
        self.foot_row_tops = Vec::new();
        if std::env::var_os("FASTERSSH_LAYOUT_LOG").is_some() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                log::info!(
                    "[layout] panel={rect:?} inner={inner:?} list={list_rect:?} foot={foot:?} bottom_h={bottom_h:.1} input_h={input_h:.1}"
                );
            });
        }
        in_rect(ui, "ui6:foot", foot, |ui| {
            let mut quick = self.quick.clone();
            ui.label(WidgetText::from("快速连接").color(pal.text_faint).size(prism::text::CAPTION2));
            // 与上方搜索框同一套胶囊规格（chrome::field_h / chrome::pill_frame），
            // 输入框与下面两个按钮两端对齐：统一按当前可用宽度撑满。
            let span = ui.available_width();
            let r = ui.add(
                egui::TextEdit::singleline(&mut quick)
                    .hint_text("ssh root@host -p 22")
                    .frame(chrome::pill_frame(skin))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(span)
                    .min_size(Vec2::new(span, input_h - 18.0))
                    .font(FontSel::mono(ui)),
            );
            self.foot_rects.push(("quick".into(), r.rect));
            // 单行 TextEdit 在回车时就交还焦点，`has_focus()` 到下一帧已经是 false，
            // 所以必须走 lost_focus 分支——之前回车完全没反应，只能去点按钮。
            let enter_now = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if enter_now && !quick.trim().is_empty() {
                do_quick = true;
            }
            quick.clone_into(&mut self.quick);
            ui.add_space(8.0);
            // 按钮行始终一行且与输入框两端对齐：一律用 exact_width 硬上限，
            // 字号再大也只会截断文字，不会把整行撑出侧栏（实测 196 宽 + 22 号字会溢出 14px）。
            let gap = 8.0;
            let btn_h = foot_btn_h;
            let row_w = ui.available_width().max(96.0);
            self.foot_row_tops.push(("quick".into(), r.rect.top()));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(gap, 0.0);
                // 两个按钮按行宽等比例分配，拖宽侧栏时两边一起变宽；
                // 只有当放不下「新建会话」四个字时才退化成纯图标按钮。
                // 判据是「给新建会话留够文字宽度后，连接还能不能保住最小宽度」，
                // 而不是拿某个固定比例去比——固定比例在 268 这种常见宽度上会误判成放不下。
                // 四个字 + 图标(17) + 左右内边距(24) + 余量，少算图标位会让 268 这种常见宽度误判成放不下
                let need_new = ui_px * 4.0 + 52.0;
                let min_connect = ui_px * 2.2 + 34.0;
                let free = row_w - gap;
                let half = free * 0.5;
                let icon_w = (ui_px * 1.5 + 24.0).max(50.0);
                // 之前「新建会话」取固定的文字宽度下限，多余空间全给「连接」，
                // 于是拖动侧栏时只有连接在变宽。改成放得下文字就两栏等分，
                // 两个按钮同速增长；放不下「新建会话」四个字时才退化成纯图标。
                let fits = half >= need_new && (free - half) >= min_connect;
                let icon_only_new = !fits;
                let (w_new, w_connect) = if fits { (half, free - half) } else { (icon_w, (free - icon_w).max(min_connect)) };
                let b = chrome::button(
                    ui,
                    "连接",
                    &UiButton::new().accent().icon(icons.connect()).height(btn_h).exact_width(w_connect),
                    skin,
                );
                self.foot_rects.push(("connect".into(), b.rect));
                let hit = b.clicked();
                let _ = b.on_hover_text("支持 ssh 语法：ssh user@host -p 2222");
                if hit {
                    do_quick = true;
                }
                let nb = chrome::button(
                    ui,
                    if icon_only_new { "" } else { "新建会话" },
                    &UiButton::new().icon(icons.add()).height(btn_h).exact_width(w_new),
                    skin,
                );
                self.foot_rects.push(("new".into(), nb.rect));
                let hit = nb.clicked();
                let _ = nb.on_hover_text("新建会话");
                if hit {
                    do_new = true;
                }
            });
        });
        if do_quick {
            let input = self.quick.clone();
            if self.open_quick(&input) {
                self.quick.clear();
            } else {
                self.toast("无法解析连接地址，请用 ssh user@host -p 2222 这种写法");
            }
        }
        if do_new {
            self.editing = Session::new("", self.cfg.settings.ssh.default_port, &self.cfg.settings.ssh.default_user);
            self.edit_target = None;
            self.editing_password = String::new();
            self.editing_passphrase = String::new();
            self.overlay = Overlay::NewSession;
            self.form_epoch += 1;
        }
    }

    // ------------------------------------------------------- 中央区域

    fn center(&mut self, ui: &mut Ui, skin: &Skin) {
        self.center_rect = Some(ui.max_rect());
        // 与侧栏同理：内容区铺满，不再套一层圆角卡片。
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, CornerRadius::ZERO, skin.pal.window);
        if self.tabs.is_empty() {
            self.pane_rects.clear();
            return;
        }
        let inner = rect.shrink(8.0);
        let active = self.active.min(self.tabs.len() - 1);
        if self.tabs[active].start_page {
            // Tabby 的 start-page：logo + 命令 + 最近配置，代替终端区域
            self.pane_rects.clear();
            self.start_page_panel(ui, inner, skin);
            return;
        }
        let gap = crate::split::SPANNER;
        // Tabby 的 SplitTabComponent：一个标签内可以铺多个面板
        let panes: Vec<(usize, Rect)> = match self.pane_host_index(active) {
            Some(h) => {
                let list = self.tabs[h]
                    .split
                    .as_ref()
                    .map(|g| g.visible_rects(inner, gap))
                    .unwrap_or_else(|| vec![(self.tabs[h].id, inner)]);
                list.into_iter().filter_map(|(id, r)| self.tab_index(id).map(|i| (i, r))).collect()
            }
            None => vec![(active, inner)],
        };
        self.pane_rects = panes.clone();
        for (idx, pr) in &panes {
            let split = self.pane_host_index(*idx).is_some();
            self.pane(ui, skin, *idx, *pr, split);
        }
        // 分隔条：Tabby 的分屏是有拖手的 splitter，这里以前只能靠 Ctrl-Alt-Shift-方向键改比例，
        // 鼠标完全拖不动。缝隙本身就是命中区，拖动量按比例加到该面板的占比上。
        if panes.len() > 1 {
            self.pane_spanners(ui, skin, &panes, inner, gap);
        }
    }

    /// 画并处理分屏分隔条。返回是否发生过拖动（用于请求重绘）。
    fn pane_spanners(&mut self, ui: &mut Ui, skin: &Skin, panes: &[(usize, Rect)], inner: Rect, gap: f32) {
        let grab = (gap + 10.0).max(12.0);
        let pal = skin.pal.clone();
        for i in 0..panes.len() {
            for j in 0..panes.len() {
                if i == j {
                    continue;
                }
                let (ta, ra) = panes[i];
                let (tb, rb) = panes[j];
                let vertical = (rb.left() - ra.right() - gap).abs() < 1.5
                    && rb.top() < ra.bottom() - 4.0
                    && rb.bottom() > ra.top() + 4.0;
                let horizontal = (rb.top() - ra.bottom() - gap).abs() < 1.5
                    && rb.left() < ra.right() - 4.0
                    && rb.right() > ra.left() + 4.0;
                if !vertical && !horizontal {
                    continue;
                }
                let (rect, dir, extent) = if vertical {
                    let x = (ra.right() + rb.left()) * 0.5;
                    let top = ra.top().max(rb.top());
                    let bot = ra.bottom().min(rb.bottom());
                    (
                        Rect::from_min_max(Pos2::new(x - grab * 0.5, top), Pos2::new(x + grab * 0.5, bot)),
                        crate::split::Resize::H,
                        inner.width().max(1.0),
                    )
                } else {
                    let y = (ra.bottom() + rb.top()) * 0.5;
                    let l = ra.left().max(rb.left());
                    let r = ra.right().min(rb.right());
                    (
                        Rect::from_min_max(Pos2::new(l, y - grab * 0.5), Pos2::new(r, y + grab * 0.5)),
                        crate::split::Resize::V,
                        inner.height().max(1.0),
                    )
                };
                let id = egui::Id::unique(("spanner", ta, tb));
                let resp = ui.interact(rect, id, Sense::drag());
                // 静态时几乎隐形，hover / 拖动时才亮起来，避免在两块终端之间画一条粗杠
                let hot = resp.hovered() || resp.dragged();
                let p = ui.painter();
                if vertical {
                    let cx = rect.center().x;
                    let h = if hot { rect.height() * 0.34 } else { rect.height() * 0.22 };
                    p.rect_filled(
                        Rect::from_center_size(Pos2::new(cx, rect.center().y), vec2(if hot { 3.0 } else { 2.0 }, h)),
                        CornerRadius::same(2),
                        if hot { pal.accent } else { pal.text_faint },
                    );
                } else {
                    let cy = rect.center().y;
                    let w = if hot { rect.width() * 0.34 } else { rect.width() * 0.22 };
                    p.rect_filled(
                        Rect::from_center_size(Pos2::new(rect.center().x, cy), vec2(w, if hot { 3.0 } else { 2.0 })),
                        CornerRadius::same(2),
                        if hot { pal.accent } else { pal.text_faint },
                    );
                }
                if resp.dragged() {
                    let d = resp.drag_delta();
                    let delta = if vertical { d.x / extent } else { d.y / extent };
                    if delta.abs() > 0.0005 && self.resize_pane_drag(ta, dir, delta) {
                        ui.ctx().request_repaint();
                    }
                }
                let _ = tb;
            }
        }
    }

    /// 单个面板：搜索栏 + 终端 + 连接状态提示。
    fn pane(&mut self, ui: &mut Ui, skin: &Skin, idx: usize, inner: Rect, framed: bool) {
        if framed {
            // 分屏边界用发丝线，且只画右/下两条边——四边圆角框会让相邻面板
            // 之间出现双重线和缝隙，看起来像一个个独立窗口。
            let p = ui.painter();
            let c = skin.pal.border;
            p.vline(inner.right() - 0.5, inner.y_range(), Stroke::new(1.0, c));
            p.hline(inner.x_range(), inner.bottom() - 0.5, Stroke::new(1.0, c));
        }
        // 点哪个面板就该以它为准：状态栏、断开、终端搜索、这里的「重新连接」全都读 self.active。
        // 浮层打开时不抢焦点，否则点遮罩会把 active 切到背后那块面板。
        let modal_open = self.overlay != Overlay::None
            || self.prompt.is_some()
            || self.tab_menu.is_some()
            || self.paste_confirm.is_some()
            || self.close_confirm.is_some();
        if !modal_open {
            let hit = ui.input(|i| {
                i.pointer.button_clicked(egui::PointerButton::Primary) && i.pointer.interact_pos().is_some_and(|p| inner.contains(p))
            });
            if hit && self.active != idx {
                self.focus_pane(self.tabs[idx].id);
                self.active = idx;
                self.pending_invalidate = true;
            }
        }
        let mut top = inner.top();
        if self.tabs[idx].term.search.open {
            let bar = Rect::from_min_max(inner.min, Pos2::new(inner.right(), inner.top() + 44.0));
            self.search_bar(ui, bar, skin, idx);
            top = bar.bottom() + 8.0;
        }
        let term_rect = Rect::from_min_max(Pos2::new(inner.left(), top), inner.max);
        let ts = self.cfg.settings.terminal.clone();
        let ls = self.cfg.settings.fonts.letter_spacing;
        let preview = self.tabs[idx].preview;
        let mut term = std::mem::replace(&mut self.tabs[idx].term, Term::new(2, 2, &ts));
        let ctx = ui.ctx().clone();
        let hk = self.hotkeys.clone();
        let outcome = {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(term_rect)
                    .id_salt(("pane", idx))
                    .layout(Layout::top_down(Align::LEFT)),
            );
            termview::show(&mut child, &mut term, skin, &self.fonts, &ts, &skin.pal, &ctx, ls, &hk, self.modal_up())
        };
        if outcome.reconnect {
            self.reconnect_tab(idx);
        }
        if let Some(text) = outcome.paste_confirm {
            self.paste_confirm = Some((idx, text));
        }
        if let Some(link) = outcome.open_link {
            self.open_link(link);
        }
        if let Some((c, r)) = outcome.resize {
            term.notify_resize(c, r);
        }
        if let Some(text) = outcome.clipboard {
            ui.ctx().copy_text(text);
        }
        if outcome.more {
            ui.ctx().request_repaint();
        }
        let state = term.state.clone();
        let banner = term.banner.clone();
        self.tabs[idx].term = term;

        let acked = self.tabs[idx].notice_ack;
        match state {
            ConnState::Failed(e) => self.notice(ui, term_rect, skin, &e, "连接失败", true),
            ConnState::Closed if !preview && !acked => self.notice(ui, term_rect, skin, "远端已关闭连接", "已断开", false),
            ConnState::Connecting | ConnState::Handshake | ConnState::Authenticating => {
                let label = state.label();
                self.notice(ui, term_rect, skin, &label, "正在连接", false);
            }
            _ => {}
        }
        if let Some(b) = banner {
            self.banner_notice(ui, skin, &b);
        }
    }

    fn notice(&mut self, ui: &mut Ui, rect: Rect, skin: &Skin, text: &str, title: &str, error: bool) {
        let pal = skin.pal.clone();
        let head_font = FontSel::heading(ui);
        let body_font = FontSel::body(ui);
        let px = skin.ui_px(ui);
        let p = ui.painter();
        let size = vec2(
            (rect.width() * 0.62).min(520.0).max(240.0),
            (px * 4.4 + 62.0).max(118.0),
        );
        let size = size.min((rect.size() - vec2(16.0, 16.0)).max(vec2(240.0, 118.0)));
        let r = Rect::from_center_size(rect.center(), size);
        chrome::plate(ui, r, skin.r_alert(), &skin.glass_alert(), true);
        // 状态站在一块徽标牌上，和列表行的徽牌同一套语言
        let plate = if error { pal.scheme.plate(prism::PlateTone::Data) } else { pal.scheme.plate(prism::PlateTone::Connection) };
        let badge = Rect::from_center_size(Pos2::new(r.left() + 30.0, r.top() + 34.0), Vec2::splat(26.0));
        p.rect_filled(badge, CornerRadius::same(8), plate.fill);
        p.circle_filled(badge.center(), 4.5, plate.ink);
        let head_h = head_font.size;
        p.text(Pos2::new(r.left() + 50.0, r.top() + 20.0), egui::Align2::LEFT_TOP, title, head_font, pal.text_strong);
        // 正文必须真的画出来：之前只 layout 不 galley，连接失败的具体原因永远看不见。
        let job = LayoutJob::simple(text.to_string(), body_font.clone(), pal.text_dim, (r.width() - 70.0).max(60.0));
        let body = p.layout_job(job);
        p.galley(Pos2::new(r.left() + 50.0, r.top() + 20.0 + head_h * 1.45), body, pal.text_dim);
        let btn_h = (px * 1.32 + 12.0).max(30.0);
        let btn = Rect::from_min_size(Pos2::new(r.right() - 118.0, r.bottom() - btn_h - 14.0), vec2(104.0, btn_h));
        let clicked = crate::ui::in_rect(ui, "ui7:btn", btn, |ui| {
            chrome::button(
                ui,
                if error { "重新连接" } else { "知道了" },
                &UiButton::new().height(btn_h).variant(if error { ButtonVariant::Accent } else { ButtonVariant::Ghost }),
                skin,
            )
            .clicked()
        });
        let idx = self.active.min(self.tabs.len().saturating_sub(1));
        if clicked {
            if error {
                self.reconnect();
            } else if self.tabs.get_mut(idx).is_some() {
                // 「知道了」以前什么都不做，断开提示会一直压在终端上
                self.tabs[idx].notice_ack = true;
                self.pending_invalidate = true;
            }
        }
    }

    fn banner_notice(&mut self, ui: &mut Ui, skin: &Skin, banner: &str) {
        let pal = skin.pal.clone();
        let body = FontSel::body(ui);
        let rect = ui.max_rect();
        let px = skin.ui_px(ui);
        let lines: Vec<String> = banner.lines().take(3).map(|l| l.to_string()).collect();
        let h = (px * 1.45 * lines.len() as f32 + 22.0).max(48.0);
        let w = (rect.width() - 24.0).clamp(200.0, 460.0);
        let r = Rect::from_min_max(rect.min + vec2(12.0, 12.0), Pos2::new(rect.left() + 12.0 + w, rect.top() + 12.0 + h));
        let mut g = skin.glass_banner();
        g.rim_top = g.rim_top.max(0.5);
        g.rim_side = g.rim_top * 0.47;
        g.edge = pal.warn;
        g.edge_a = 0.55;
        chrome::plate(ui, r, skin.r_group(), &g, true);
        let p = ui.painter();
        // 以前只画第一行，多行告警被静默截断
        for (i, line) in lines.iter().enumerate() {
            let g2 = chrome::fit_text(ui, line, body.clone(), pal.text, (r.width() - 24.0).max(60.0));
            p.galley(Pos2::new(r.min.x + 12.0, r.min.y + 11.0 + i as f32 * px * 1.45), g2, pal.text);
        }
    }

    fn search_bar(&mut self, ui: &mut Ui, rect: Rect, skin: &Skin, idx: usize) {
        let pal = &skin.pal;
        let icons = skin.icons;
        chrome::panel(ui, rect, skin, false);
        let inner = rect.shrink(6.0);
        let (mut query, count, cur, invalid) = match self.tabs.get(idx) {
            Some(t) => (
                t.term.search.query.clone(),
                t.term.search.matches.len(),
                t.term.search.current,
                t.term.search.invalid,
            ),
            None => return,
        };
        let mut opt = Self::search_options(&self.cfg.settings.terminal);
        let mut next = false;
        let mut prev = false;
        let mut close = false;
        let mut opts_changed = false;
        let salt = format!("ui8:inner{idx}");
        in_rect(ui, salt.as_str(), inner, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let mut te = egui::TextEdit::singleline(&mut query)
                    .hint_text("在终端中搜索")
                    .id_salt(("term-search", idx))
                    .margin(egui::Margin::symmetric(12, 6))
                    .align(Align2::LEFT_CENTER)
                    .frame(
                        Frame::new()
                            .fill(skin.pal.inset)
                            .stroke(Stroke::new(1.0, if invalid { pal.err } else { pal.border }))
                            .corner_radius(skin.r_pill()),
                    )
                    .desired_width((inner.width() - 340.0).max(90.0));
                if invalid {
                    te = te.text_color(pal.err);
                }
                let r = ui.add(te);
                // 打开搜索就该能直接打字，不用先点一下输入框
                if self.focus_term_search == Some(idx) {
                    r.request_focus();
                }
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                if close {
                    self.focus_term_search = None;
                }
                // Tabby: terminal.searchOptions{caseSensitive, wholeWord, regex}
                let toggle = |ui: &mut Ui, id: &str, on: &mut bool, text: &str, tip: &str| {
                    let _ = id;
                    if ui.selectable_label(*on, WidgetText::from(text).size(prism::text::CAPTION)).on_hover_text(tip).clicked() {
                        *on = !*on;
                    }
                };
                toggle(ui, "sc-case", &mut opt.case_sensitive, "Aa", "区分大小写");
                toggle(ui, "sc-word", &mut opt.whole_word, "全词", "全词匹配");
                toggle(ui, "sc-re", &mut opt.regex, ".*", "正则表达式");
                let status = if invalid {
                    "表达式无效".to_string()
                } else if count == 0 {
                    "无命中".to_string()
                } else {
                    format!("{}/{}", cur + 1, count)
                };
                ui.label(WidgetText::from(status).color(if invalid { pal.err } else { pal.text_dim }).size(prism::text::CAPTION2).monospace());
                let rb = chrome::icon_button(ui, "sr-prev", "\u{2191}", 26.0, skin);
                self.icon_rects.push(("sr-prev".into(), rb.rect));
                if rb.clicked() {
                    prev = true;
                }
                let rb = chrome::icon_button(ui, "sr-next", "\u{2193}", 26.0, skin);
                self.icon_rects.push(("sr-next".into(), rb.rect));
                if rb.clicked() {
                    next = true;
                }
                let rb = chrome::icon_button(ui, "sr-close", &icons.close(), 26.0, skin);
                self.icon_rects.push(("sr-close".into(), rb.rect));
                if rb.clicked() {
                    close = true;
                }
                // Tabby：回车下一个，Shift+回车上一个
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if ui.input(|i| i.modifiers.shift) {
                        prev = true;
                    } else {
                        next = true;
                    }
                    r.request_focus();
                }
            });
        });
        if opt != Self::search_options(&self.cfg.settings.terminal) {
            opts_changed = true;
            let ts = &mut self.cfg.settings.terminal;
            ts.search_regex = opt.regex;
            ts.search_whole_word = opt.whole_word;
            ts.search_case_sensitive = opt.case_sensitive;
            self.mark_dirty();
        }
        let changed = self.tabs.get(idx).map(|t| t.term.search.query != query).unwrap_or(false);
        if let Some(t) = self.tabs.get_mut(idx) {
            t.term.search.query = query;
            if close {
                t.term.search.open = false;
            }
        }
        if changed || opts_changed {
            self.run_search(idx);
        }
        if next {
            self.jump_match(idx, 1);
        }
        if prev {
            self.jump_match(idx, -1);
        }
    }

    fn status_bar(&mut self, ui: &mut Ui, skin: &Skin, _now: f64) {
        self.status_rect = Some(ui.max_rect());
        let rect = ui.available_rect_before_wrap();
        chrome::chrome_bar(ui, rect, skin);
        {
            let p = ui.painter();
            p.hline(rect.left()..=rect.right(), rect.top() + 0.5, Stroke::new(1.0, skin.pal.border));
        }
        let pal = &skin.pal;
        let icons = skin.icons;
        let idx = self.active.min(self.tabs.len().saturating_sub(1));

        let mut bits: Vec<(String, Color32, f32)> = Vec::new();
        // 状态栏字号跟着界面字号走，写死 10/11.5/12 在 22 号字下整条不缩放
        let spx = skin.ui_px(ui).max(11.0);
        let s_main = spx * 0.78;
        let s_small = spx * 0.72;
        let mut do_disconnect = false;
        let can_disconnect = self.tabs.get(idx).map(|t| !t.preview && t.term.connected()).unwrap_or(false);
        if let Some(t) = self.tabs.get(idx) {
            let (color, text) = match t.term.state {
                ConnState::Connected => (pal.ok, "已连接"),
                ConnState::Connecting => (pal.warn, "连接中…"),
                ConnState::Handshake => (pal.warn, "协商算法…"),
                ConnState::Authenticating => (pal.warn, "认证中…"),
                ConnState::Failed(_) => (pal.err, "连接失败"),
                ConnState::Closed => (pal.text_faint, "已断开"),
                ConnState::Idle => (pal.accent, "空闲"),
            };
            bits.push(("\u{25cf}".to_string(), color, s_main));
            bits.push((text.to_string(), pal.text_dim, s_main));
            let target = if t.session.host.is_empty() {
                match ShellKind::from_id(&t.session.local_shell) {
                    Some(k) => k.label().to_string(),
                    None => "本机终端".to_string(),
                }
            } else {
                t.session.target()
            };
            bits.push((target, pal.text, s_main));
            bits.push((format!("{}\u{00d7}{}", t.term.cols(), t.term.rows()), pal.text_faint, s_small));
            bits.push(("UTF-8".to_string(), pal.text_faint, s_small));
            bits.push((
                format!("\u{56de}\u{6eda} {}/{}", t.term.vt.grid.scrollback.len(), t.term.vt.grid.max_scrollback),
                pal.text_faint,
                11.5,
            ));
            if t.term.rx_bytes > 0 {
                bits.push((
                    format!("\u{2193}{} \u{2191}{}", human(t.term.rx_bytes), human(t.term.tx_bytes)),
                    pal.text_faint,
                    11.5,
                ));
            }
            if t.term.vt.grid.scroll_offset > 0 {
                bits.push((
                    format!("\u{2191}{} \u{884c}", t.term.vt.grid.scroll_offset),
                    pal.warn,
                    11.5,
                ));
            }
        }
        let theme_label = format!(
            "{} \u{00b7} {} \u{00b7} {}pt",
            pal.name,
            self.cfg.settings.appearance.label(),
            self.cfg.settings.fonts.term_size.round()
        );

        ui.horizontal(|ui| {
            ui.add_space(10.0);
            for (text, color, size) in bits {
                ui.label(WidgetText::from(text).color(color).size(size));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if can_disconnect {
                    if chrome::icon_button(ui, "st-disconnect", &icons.disconnect(), 24.0, skin).clicked() {
                        do_disconnect = true;
                    }
                }
                ui.label(WidgetText::from(theme_label).color(pal.text_faint).size(prism::text::CAPTION2));
            });
        });
        if do_disconnect {
            self.disconnect(idx);
        }
    }

    /// 分组编辑对话框（Tabby 的 editProfileGroupModal：名称 / 父分组 / 图标 / 颜色 / 组默认值）。
    fn group_form(&mut self, ui: &mut Ui, panel: Rect, skin: &Skin) {
        self.group_panel_rect = Some(panel);
        let pal = skin.pal.clone();
        let icons = skin.icons;
        chrome::panel_opaque(ui, panel, skin);
        let inner = panel.shrink(18.0);
        let mut save = false;
        let mut cancel = false;
        let mut del = false;
        let groups = self.cfg.groups.clone();
        let is_new = self.group_target.is_none();
        let btn_band = 62.0;
        in_rect(ui, "ui19:group", inner, |ui| {
            ui.label(WidgetText::from(if is_new { "新建分组" } else { "编辑分组" }).size(prism::text::TITLE3).color(pal.text_strong));
            ui.add_space(8.0);
            // 表单比面板高时（字号 21+ 或窗口 900x520）以前会把「保存/取消」画到面板外，根本点不到。
            // 和会话表单一样：正文进滚动区，按钮钉在面板底带。
            let body_h = (inner.height() - 46.0 - btn_band).max(80.0);
            egui::ScrollArea::vertical().id_salt("group-form").max_height(body_h).auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("group:form").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label(WidgetText::from("名称").color(pal.text));
                let name = ui.add(
                    egui::TextEdit::singleline(&mut self.group_draft.name)
                        .desired_width(inner.width() * 0.62)
                        .hint_text("分组名称"),
                );
                if is_new {
                    name.request_focus();
                }
                ui.end_row();

                ui.label(WidgetText::from("父分组").color(pal.text));
                let cur = self.group_draft.parent.clone();
                let mut pick = cur.clone();
                egui::ComboBox::from_id_salt("group:parent")
                    .selected_text(if cur.is_empty() { "未分组".to_string() } else { crate::config::group_title(&groups, &cur) })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut pick, String::new(), "未分组");
                        for g in &groups {
                            if is_new || Some(&g.id) != self.group_target.as_ref() {
                                ui.selectable_value(&mut pick, g.id.clone(), crate::config::group_title(&groups, &g.id));
                            }
                        }
                    });
                self.group_draft.parent = pick;
                ui.end_row();

                ui.label(WidgetText::from("图标").color(pal.text));
                ui.horizontal(|ui| {
                    if let Some(glyph) = icons.by_name(&self.group_draft.icon) {
                        ui.label(WidgetText::from(glyph).color(pal.accent));
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut self.group_draft.icon)
                            .desired_width(inner.width() * 0.36)
                            .hint_text("folder"),
                    );
                });
                ui.end_row();

                ui.label(WidgetText::from(icons.folder()).color(pal.text_faint));
                let mut draft = self.group_draft.icon.clone();
                self.icon_browser(ui, &mut draft, skin);
                self.group_draft.icon = draft;
                ui.end_row();

                ui.label(WidgetText::from("颜色").color(pal.text));
                ui.horizontal(|ui| {
                    // 与配置文件表单同一组色标：0 表示不覆盖（Tabby 的 group.color 可留空）
                    let swatches = [0x0000_0000u32, 0x61af_ef, 0x98c3_79, 0xe5c0_7b, 0xe06c_75, 0xc678_dd, 0x56b6_c2];
                    for c in swatches {
                        let (r, resp) = ui.allocate_at_least(Vec2::splat(20.0), Sense::click());
                        ui.painter().rect(
                            r.shrink(3.0),
                            99u8,
                            if c == 0 { with_alpha(pal.text, 0.25) } else { hex(c) },
                            Stroke::new(1.0, pal.border),
                            StrokeKind::Middle,
                        );
                        if resp.clicked() {
                            self.group_draft.color = c;
                        }
                    }
                    if self.group_draft.color == 0 {
                        ui.label(WidgetText::from("默认").color(pal.text_faint).size(prism::text::CAPTION2));
                    }
                });
                ui.end_row();

                ui.label(WidgetText::from("组默认用户").color(pal.text));
                ui.add(egui::TextEdit::singleline(&mut self.group_draft.defaults.user).desired_width(160.0).hint_text("留空表示不设"));
                ui.end_row();

                ui.label(WidgetText::from("组默认端口").color(pal.text));
                let mut port = self.group_draft.defaults.port.to_string();
                if ui.add(egui::TextEdit::singleline(&mut port).desired_width(90.0)).changed() {
                    self.group_draft.defaults.port = port.parse().unwrap_or(22);
                }
                ui.end_row();

                ui.label(WidgetText::from("组默认私钥").color(pal.text));
                ui.add(egui::TextEdit::singleline(&mut self.group_draft.defaults.key_path).desired_width(inner.width() * 0.62).hint_text("~/.ssh/id_ed25519"));
                ui.end_row();

                ui.label(WidgetText::from("组默认登录命令").color(pal.text));
                ui.add(egui::TextEdit::singleline(&mut self.group_draft.defaults.startup_command).desired_width(inner.width() * 0.62));
                ui.end_row();
            });
            });

            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chrome::button(ui, "取消", &UiButton::new().ghost(), skin).clicked() {
                    cancel = true;
                }
                if chrome::button(ui, "保存", &UiButton::new().accent(), skin).clicked() {
                    save = true;
                }
                if !is_new
                    && chrome::button(ui, "删除分组", &UiButton::new().ghost().icon(icons.close()), skin).clicked()
                {
                    del = true;
                }
            });
        });
        if save {
            if !self.save_group() {
                self.toast("分组名称不能为空");
            }
        }
        if cancel {
            self.overlay = Overlay::None;
        }
        if del {
            if let Some(id) = self.group_target.clone() {
                let moved = self.delete_group(&id);
                self.toast(format!("已删除分组，{moved} 个配置改为未分组"));
            }
            self.overlay = Overlay::None;
        }
    }

    /// 图标浏览器（Tabby 的 Browse icons）：内置图标集一屏可选。
    fn icon_browser(&mut self, ui: &mut Ui, draft: &mut String, skin: &Skin) {
        self.icon_cell_rects.clear();
        let gallery = skin.icons.gallery();
        let pal = skin.pal.clone();
        // 每行几个由当前可用宽度决定：字号变大或面板变窄时自动减少，绝不画到框外。
        let cell = 34.0f32; // 28 宽 + 6 间距
        let avail = ui.available_width().max(cell);
        let per = ((avail / cell).floor() as usize).clamp(3, 9);
        let mut picked: Option<&'static str> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (n, (name, glyph)) in gallery.iter().enumerate() {
                let on = draft == name;
                let btn = egui::Button::new(WidgetText::from(glyph.as_str()).color(pal.text))
                    .min_size(vec2(28.0, 24.0))
                    .fill(if on { with_alpha(pal.accent, 0.28) } else { egui::Color32::TRANSPARENT });
                let r = ui.add(btn);
                self.icon_cell_rects.push(r.rect);
                if r.clicked() {
                    picked = Some(*name);
                }
                if per > 0 && (n + 1) % per == 0 && n + 1 < gallery.len() {
                    // horizontal_wrapped 会自行换行，这里只留一个可读的分隔
                }
            }
        });
        if let Some(p) = picked {
            *draft = p.to_string();
        }
    }

    /// 起始页（Tabby 的 startPage.component：logo + 命令按钮 + 最近配置）。
    fn start_page_panel(&mut self, ui: &mut Ui, inner: Rect, skin: &Skin) {
        let pal = skin.pal.clone();
        let icons = skin.icons;
        let mut act = StartAct::None;
        let limit = self.cfg.settings.ui.show_recent_profiles.max(0) as usize;
        let mut ranked: Vec<(u64, usize, String, String)> = self
            .cfg
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_template && !s.host.is_empty())
            .map(|(i, s)| (s.last_used, i, s.name.clone(), format!("{}:{}", s.user, s.port)))
            .collect();
        ranked.sort_by_key(|(t, i, _, _)| (std::cmp::Reverse(*t), *i));
        let recents: Vec<(usize, String, String)> = ranked
            .iter()
            .filter(|(t, _, _, _)| *t > 0)
            .take(limit)
            .map(|(_, i, n, sub)| (*i, n.clone(), sub.clone()))
            .collect();
        let all: Vec<(usize, String, String)> = ranked
            .into_iter()
            .map(|(_, i, n, sub)| (i, n, sub))
            .collect();
        let mut buttons: Vec<(String, egui::Rect)> = Vec::new();
        in_rect(ui, "ui20:start", inner, |ui| {
            ui.add_space(20.0);
            // 起始页头部：iOS 设置页那种“徽牌 + 大标题”的组合
            let plate = pal.scheme.plate_connection;
            let side = 46.0f32;
            let (badge, _) = ui.allocate_at_least(Vec2::new(side + 14.0, side), Sense::hover());
            {
                let p = ui.painter();
                let box_rect = Rect::from_min_size(Pos2::new(badge.left(), badge.center().y - side / 2.0), Vec2::splat(side));
                p.rect_filled(box_rect, CornerRadius::same((side * 0.26) as u8), plate.fill);
                p.rect_stroke(
                    box_rect,
                    CornerRadius::same((side * 0.26) as u8),
                    Stroke::new(prism::m::HAIRLINE, with_alpha(egui::Color32::WHITE, if pal.dark { 0.18 } else { 0.45 })),
                    StrokeKind::Inside,
                );
                let g = p.layout_no_wrap(icons.terminal(), egui::FontId::proportional(side * 0.52), plate.ink);
                p.galley(Pos2::new(box_rect.center().x - g.size().x / 2.0, box_rect.center().y - g.size().y / 2.0), g, plate.ink);
            }
            ui.horizontal(|ui| {
                ui.label(WidgetText::from("FasterSSH").size(prism::text::TITLE1).color(pal.text_strong));
                ui.label(
                    WidgetText::from(format!("版本 {} · 纯 Rust 的 SSH 客户端", env!("CARGO_PKG_VERSION")))
                        .size(prism::text::FOOTNOTE)
                        .color(pal.text_faint),
                );
            });
            ui.add_space(prism::m::INFO_SECTION_SPACING);
            ui.label(WidgetText::from("快速连接").size(prism::text::SUBHEADLINE).color(pal.text_dim));
            ui.horizontal(|ui| {
                let qh = chrome::field_h(skin.ui_px(ui));
                let f = ui.add(
                    egui::TextEdit::singleline(&mut self.start_quick)
                        .desired_width((inner.width() - 150.0).max(180.0))
                        .min_size(Vec2::new((inner.width() - 150.0).max(180.0), qh - 18.0))
                        .align(egui::Align2::LEFT_CENTER)
                        .frame(chrome::pill_frame(skin))
                        .hint_text("ssh user@host -p 2222"),
                );
                f.request_focus();
                let enter = ui.input(|x| x.key_pressed(egui::Key::Enter)) && f.has_focus();
                if chrome::button(ui, "连接", &UiButton::new().accent().icon(icons.connect()), skin).clicked() || enter {
                    act = StartAct::Quick;
                }
            });
            ui.add_space(14.0);
            ui.label(WidgetText::from("命令").size(prism::text::SUBHEADLINE).color(pal.text_dim));
            ui.horizontal_wrapped(|ui| {
                let __b = chrome::button(ui, "新建本地终端", &UiButton::new().ghost().icon(icons.terminal()), skin);
                buttons.push(("本机终端".to_string(), __b.rect));
                if __b.clicked() {
                    act = StartAct::Local;
                }
                let __b = chrome::button(ui, "打开配置文件", &UiButton::new().ghost().icon(icons.search()), skin);
                buttons.push(("配置文件选择器".to_string(), __b.rect));
                if __b.clicked() {
                    act = StartAct::Selector;
                }
                let __b = chrome::button(ui, "命令选择器", &UiButton::new().ghost().icon(icons.more()), skin);
                buttons.push(("命令选择器".to_string(), __b.rect));
                if __b.clicked() {
                    act = StartAct::Palette;
                }
                let __b = chrome::button(ui, "设置", &UiButton::new().ghost().icon(icons.settings()), skin);
                buttons.push(("设置".to_string(), __b.rect));
                if __b.clicked() {
                    act = StartAct::Settings;
                }
                let __b = chrome::button(ui, "关闭起始页", &UiButton::new().ghost().icon(icons.close()), skin);
                buttons.push(("关闭起始页".to_string(), __b.rect));
                if __b.clicked() {
                    act = StartAct::Close;
                }
            });
            if !recents.is_empty() {
                ui.add_space(14.0);
                ui.label(WidgetText::from("最近使用").size(prism::text::SUBHEADLINE).color(pal.text_dim));
                for (i, name, sub) in &recents {
                    let resp = chrome::nav_item(
                        ui,
                        Id::unique(("start-recent", i)),
                        &icons.connect(),
                        name,
                        Some(sub),
                        false,
                        None,
                        None,
                        0.0,
                        skin,
                    );
                    if resp.clicked() {
                        act = StartAct::Open(*i);
                    }
                }
            }
            let extra: Vec<(usize, String, String)> = all
                .iter()
                .filter(|(i, _, _)| !recents.iter().any(|(r, _, _)| r == i))
                .cloned()
                .collect();
            if !extra.is_empty() {
                ui.add_space(14.0);
                ui.label(WidgetText::from("全部配置文件").size(prism::text::SUBHEADLINE).color(pal.text_dim));
                for (i, name, sub) in &extra {
                    let resp = chrome::nav_item(
                        ui,
                        Id::unique(("start-all", i)),
                        &icons.terminal(),
                        name,
                        Some(sub),
                        false,
                        None,
                        None,
                        0.0,
                        skin,
                    );
                    if resp.clicked() {
                        act = StartAct::Open(*i);
                    }
                }
            }
        });
        self.start_buttons = buttons;
        match act {
            StartAct::None => {}
            StartAct::Local => {
                let a = self.active;
                self.tabs.remove(a);
                self.open_default_local();
            }
            StartAct::Close => {
                let ctx = ui.ctx().clone();
                self.close_start_page(&ctx);
            }
            StartAct::Selector => self.open_selector(),
            StartAct::Palette => self.dispatch_cmd(ui.ctx(), crate::app::AppCmd::CommandPalette),
            StartAct::Settings => self.overlay = Overlay::Settings,
            StartAct::Quick => {
                let q = self.start_quick.trim().to_string();
                if q.is_empty() {
                    return;
                }
                if self.open_quick(&q) {
                    self.drop_start_page();
                    self.start_quick.clear();
                } else {
                    self.toast("无法解析这个连接目标");
                }
            }
            StartAct::Open(i) => {
                self.open_session(i);
                self.drop_start_page();
            }
        }
    }


    /// 模态遮罩：既压暗背景，也把落在面板外的点击吃掉。
    ///
    /// 之前只 `rect_filled` 画一层颜色，没有 Sense，egui 会把点击继续路由给背后的标签栏
    /// 与终端——设置页开着时能误关标签、能直接往终端打字。`ui.interact` 先注册整屏命中区，
    /// 面板内的控件在它之后入栈，因此仍然优先命中，只有点到面板外才被吞掉。
    /// 返回 true 表示应当关闭这个浮层（点遮罩或按 Esc）。
    /// `keep` 是这一帧要显示的浮层面板矩形。
    ///
    /// 不能直接给整屏注册一个 `Sense::click()`：实测那样会把面板内控件的点击一起抢走
    /// （egui 的命中栈里根 Ui 后注册的交互项优先），结果就是浮层里的按钮全失灵。
    /// 所以只面板四周的四块矩形注册命中区，既挡住了背后的标签栏与终端，又不碰面板自己。
    fn modal_scrim(&mut self, ui: &mut Ui, skin: &Skin, keep: &[Rect], salt: &str, dismissible: bool) -> bool {
        let rect = self.screen;
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::ZERO, skin.pal.overlay);
        let k = match keep.first() {
            Some(first) => keep.iter().skip(1).fold(*first, |a, b| a.union(*b)).intersect(rect),
            None => rect,
        };
        let bands = [
            Rect::from_min_max(rect.min, Pos2::new(rect.right(), k.top())),
            Rect::from_min_max(Pos2::new(rect.left(), k.bottom()), Pos2::new(rect.right(), rect.bottom())),
            Rect::from_min_max(Pos2::new(rect.left(), k.top()), Pos2::new(k.left(), k.bottom())),
            Rect::from_min_max(Pos2::new(k.right(), k.top()), Pos2::new(rect.right(), k.bottom())),
        ];
        let mut clicked = false;
        for (i, b) in bands.iter().enumerate() {
            if !b.is_positive() {
                continue;
            }
            if ui.interact(*b, Id::unique(format!("fssh-scrim-{salt}-{i}")), Sense::click()).clicked() {
                clicked = true;
            }
        }
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if dismissible {
            clicked || esc
        } else {
            // 不可点空关闭的浮层（确认框）仍然要能用 Esc 取消，否则键盘用户被困住
            esc
        }
    }

    fn overlay_layer(&mut self, ui: &mut Ui, skin: &Skin) {
        let rect = self.screen;
        // 面板尺寸必须夹到窗口内：min_inner_size 是 900x520，而写死的 560x560 表单
        // 在这个高度下上下各溢出 20px，标题与「保存/取消」直接点不到。
        let fit = |want: Vec2| want.min((rect.size() - vec2(24.0, 20.0)).max(vec2(320.0, 240.0)));
        let panel = match self.overlay {
            Overlay::Settings => {
                let mx = (rect.width() * 0.05).clamp(12.0, 60.0);
                let my = (rect.height() * 0.06).clamp(12.0, 50.0);
                Rect::from_min_max(
                    Pos2::new(rect.left() + mx, rect.top() + my),
                    Pos2::new(rect.right() - mx, rect.bottom() - my),
                )
            }
            // 高度按窗口给足：560 装不下基础字段（名称/主机/端口/用户名/认证方式/密码/记住密码），
            // 认证方式会被挤到滚动区外，看起来像「下拉框没了」。
            Overlay::NewSession | Overlay::EditSession => Rect::from_center_size(rect.center(), fit(vec2(600.0, 760.0))),
            Overlay::EditGroup => Rect::from_center_size(rect.center(), fit(vec2(520.0, 520.0))),
            Overlay::Selector => Rect::from_center_size(rect.center(), fit(vec2(620.0, 460.0))),
            Overlay::None => return,
        };
        // 设置与选择器可以点空处/Esc 关闭；会话与分组表单里可能已经打了字，只允许 Esc。
        // 只有命令/配置选择器这种「面板即临时输入」的浮层才允许点空白关闭。
        // 设置、会话表单、分组表单里可能已经改了东西，点一下外面就关掉是丢数据的操作。
        let dismissible = matches!(self.overlay, Overlay::Selector);
        if self.modal_scrim(ui, skin, &[panel], "overlay", dismissible) {
            self.overlay = Overlay::None;
            self.focus_terminal();
            return;
        }
        match self.overlay {
            Overlay::Settings => self.settings_panel(ui, panel, skin),
            Overlay::NewSession | Overlay::EditSession => self.session_form(ui, panel, skin),
            Overlay::EditGroup => self.group_form(ui, panel, skin),
            Overlay::Selector => self.selector_panel(ui, panel, skin),
            Overlay::None => {}
        }
    }

    /// 这一帧 menu_layer 会画出来的面板并集，供遮罩绕开。
    fn menu_keep_rects(&self) -> Vec<Rect> {
        let c = self.screen.center();
        let mut v = Vec::new();
        let fit = |want: Vec2| want.min((self.screen.size() - vec2(24.0, 16.0)).max(vec2(320.0, 160.0)));
        if self.paste_confirm.is_some() {
            v.push(Rect::from_center_size(c, fit(vec2(520.0, 250.0))));
        }
        if self.close_confirm.is_some() {
            v.push(Rect::from_center_size(c, fit(vec2(420.0, 150.0))));
        }
        if self.renaming.is_some() {
            v.push(Rect::from_center_size(c, fit(vec2(420.0, 150.0))));
        }
        if self.layout_naming {
            v.push(Rect::from_center_size(c, fit(vec2(420.0, 150.0))));
        }
        if self.palette_open {
            v.push(Rect::from_center_size(c, fit(vec2(560.0, 420.0))));
        }
        if let Some(a) = self.tab_menu_anchor {
            v.push(Rect::from_min_size(a.left_bottom(), vec2(232.0, 420.0)).intersect(self.screen));
        }
        v
    }

    /// 标签菜单与重命名面板所在的图层：它们不属于 Overlay，任何时候都要能显示。
    fn menu_layer(&mut self, ui: &mut Ui, skin: &Skin) {
        // 审计缝必须每帧重建，否则上一条路径留下的矩形会让断言指到别处
        self.menu_rect = None;
        self.menu_item_rects.clear();
        let any_menu = self.tab_menu.is_some()
            || self.renaming.is_some()
            || self.paste_confirm.is_some()
            || self.close_confirm.is_some()
            || self.layout_naming
            || self.palette_open;
        if !any_menu {
            return;
        }
        // 遮罩必须先画、并且要带命中区，否则背后的标签栏与终端照样能点。
        // 之前粘贴/关闭确认面板排在遮罩之前，会被自己那层遮罩压暗。
        // 确认框（粘贴 / 关闭标签）保持模态：点空白处不关，避免误触丢操作。
        let soft = self.paste_confirm.is_none() && self.close_confirm.is_none();
        let dismiss = self.modal_scrim(ui, skin, &self.menu_keep_rects(), "menu", soft);
        if dismiss {
            self.tab_menu = None;
            self.renaming = None;
            self.paste_confirm = None;
            self.close_confirm = None;
            self.layout_naming = false;
            self.palette_open = false;
            self.focus_terminal();
            return;
        }
        if self.paste_confirm.is_some() {
            self.paste_confirm_panel(ui, skin);
        }
        if self.close_confirm.is_some() {
            self.close_confirm_panel(ui, skin);
        }
        if self.tab_menu.is_some() {
            self.tab_menu_panel(ui, skin);
        }
        if self.renaming.is_some() {
            self.rename_panel(ui, skin);
        }
        if self.layout_naming {
            self.layout_panel(ui, skin);
        }
        if self.palette_open {
            self.palette_panel(ui, skin);
        }
    }

    /// 命令选择器（Tabby 的 command-selector）：按名字搜动作，回车执行。
    fn palette_panel(&mut self, ui: &mut Ui, skin: &Skin) {
        let pal = skin.pal.clone();
        let size = egui::vec2(560.0, 420.0).min((self.screen.size() - vec2(24.0, 20.0)).max(vec2(360.0, 260.0)));
        let rect = Rect::from_center_size(self.screen.center(), size);
        chrome::panel_opaque(ui, rect, skin);
        let inner = rect.shrink(14.0);
        let entries = self.palette_entries(&self.palette_query.clone());
        let mut run: Option<String> = None;
        let mut close = false;
        let hotkeys = self.hotkeys.clone();
        in_rect(ui, "ui18:palette", inner, |ui| {
            let r = ui
                .add(egui::TextEdit::singleline(&mut self.palette_query).desired_width(inner.width()).hint_text("搜索命令…"));
            r.request_focus();
            ui.add_space(6.0);
            if ui.input(|x| x.key_pressed(egui::Key::ArrowDown)) {
                self.palette_selected = (self.palette_selected + 1).min(entries.len().saturating_sub(1));
            }
            if ui.input(|x| x.key_pressed(egui::Key::ArrowUp)) {
                self.palette_selected = self.palette_selected.saturating_sub(1);
            }
            if ui.input(|x| x.key_pressed(egui::Key::Escape)) {
                close = true;
            }
            let enter = ui.input(|x| x.key_pressed(egui::Key::Enter));
            let shown = entries.len().min(12);
            for (i, (id, _)) in entries.iter().enumerate().take(shown) {
                let sel = i == self.palette_selected;
                let keys = crate::hotkeys::bindings_of(&hotkeys, id).join("  /  ");
                let text = if keys.is_empty() {
                    crate::hotkeys::label_of(id).to_string()
                } else {
                    format!("{}    {keys}", crate::hotkeys::label_of(id))
                };
                if ui.selectable_label(sel, WidgetText::from(text).color(pal.text)).clicked() {
                    run = Some(id.clone());
                }
                if enter && sel {
                    run = Some(id.clone());
                }
            }
            if shown == 0 {
                ui.label(WidgetText::from("没有匹配的命令").color(pal.text_faint));
                if enter {
                    close = true;
                }
            }
        });
        if close {
            self.palette_open = false;
        }
        if let Some(id) = run {
            self.palette_open = false;
            let ctx = ui.ctx().clone();
            self.run_hotkey(&ctx, &id);
        }
    }

    /// 「把布局存为配置文件」的命名框（Tabby 的 app:save-layout + splitLayoutProfiles）。
    fn layout_panel(&mut self, ui: &mut Ui, skin: &Skin) {
        let pal = skin.pal.clone();
        let rect = Rect::from_center_size(self.screen.center(), (egui::vec2(420.0, 150.0)).min((self.screen.size() - vec2(24.0, 16.0)).max(vec2(320.0, 140.0))));
        chrome::panel_opaque(ui, rect, skin);
        let inner = rect.shrink(18.0);
        let mut ok = false;
        let mut cancel = false;
        in_rect(ui, "ui17:layout", inner, |ui| {
            ui.label(WidgetText::from("保存布局为配置文件").size(prism::text::TITLE3).color(pal.text_strong));
            ui.add_space(8.0);
            let r = ui
                .add(egui::TextEdit::singleline(&mut self.layout_draft).desired_width(inner.width()).hint_text("配置文件名"))
                .request_focus();
            let _ = r;
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chrome::button(ui, "取消", &UiButton::new().ghost(), skin).clicked() {
                    cancel = true;
                }
                if chrome::button(ui, "保存", &UiButton::new().accent(), skin).clicked() {
                    ok = true;
                }
                if ui.input(|x| x.key_pressed(egui::Key::Enter)) {
                    ok = true;
                }
            });
        });
        if cancel {
            self.layout_naming = false;
            return;
        }
        if ok {
            self.layout_naming = false;
            let name = self.layout_draft.trim().to_string();
            if self.save_layout_as_profile(&name) {
                self.toast("已把当前分屏布局存为配置文件");
            } else {
                self.toast("当前标签没有分屏，先拆几刀再存");
            }
        }
    }

    /// 关闭已连接标签的确认框（Tabby 的 warnOnClose message box）。
    fn close_confirm_panel(&mut self, ui: &mut Ui, skin: &Skin) {
        let Some(idx) = self.close_confirm else { return };
        let pal = skin.pal.clone();
        let rect = Rect::from_center_size(self.screen.center(), (egui::vec2(480.0, 190.0)).min((self.screen.size() - vec2(24.0, 16.0)).max(vec2(340.0, 180.0))));
        chrome::panel_opaque(ui, rect, skin);
        let inner = rect.shrink(18.0);
        let mut close_it = false;
        let mut cancel = false;
        in_rect(ui, "ui18:close", inner, |ui| {
            ui.label(WidgetText::from("这个标签还在连接中").size(prism::text::TITLE3).color(pal.text_strong));
            ui.add_space(6.0);
            let desc = self
                .tabs
                .get(idx)
                .map(|t| format!("{}（{}:{}）", t.session.display(), t.session.user, t.session.port))
                .unwrap_or_default();
            ui.label(WidgetText::from(format!("关闭会立即断开 {desc}。确定要关闭吗？")).color(pal.warn).size(prism::text::FOOTNOTE));
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chrome::button(ui, "取消", &UiButton::new().ghost(), skin).clicked() {
                    cancel = true;
                }
                if chrome::button(ui, "关闭并断开", &UiButton::new().danger(), skin).clicked() {
                    close_it = true;
                }
            });
        });
        let ctx = ui.ctx().clone();
        if close_it {
            self.close_confirm = None;
            // 已经确认过，这里直接关，不再走 request_close_tab 的确认分支
            self.close_tab(&ctx, idx);
        }
        if cancel {
            self.close_confirm = None;
        }
    }

    /// 多行粘贴确认（Tabby 的 warnOnMultilinePaste 提示框）。
    fn paste_confirm_panel(&mut self, ui: &mut Ui, skin: &Skin) {
        let Some((tab, text)) = self.paste_confirm.clone() else { return };
        let pal = skin.pal.clone();
        let rect = Rect::from_center_size(self.screen.center(), (egui::vec2(520.0, 250.0)).min((self.screen.size() - vec2(24.0, 16.0)).max(vec2(360.0, 200.0))));
        chrome::panel_opaque(ui, rect, skin);
        let inner = rect.shrink(18.0);
        let mut ok = false;
        let mut cancel = false;
        let lines = text.lines().count().max(1);
        let preview: String = text.chars().take(240).collect();
        in_rect(ui, "ui17:paste", inner, |ui| {
            ui.label(WidgetText::from("要粘贴多行文本吗？").size(prism::text::TITLE3).color(pal.text_strong));
            ui.add_space(6.0);
            ui.label(
                WidgetText::from(format!(
                    "共 {lines} 行、{} 个字符；远端程序可能把每一行当作命令立即执行。",
                    text.chars().count()
                ))
                .color(pal.warn)
                .size(prism::text::FOOTNOTE),
            );
            ui.add_space(6.0);
            ui.label(WidgetText::from(preview).color(pal.text_dim).size(prism::text::CAPTION2).monospace());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chrome::button(ui, "取消", &UiButton::new().ghost(), skin).clicked() {
                    cancel = true;
                }
                if chrome::button(ui, "粘贴", &UiButton::new().accent(), skin).clicked() {
                    ok = true;
                }
            });
        });
        if ok {
            self.confirm_paste();
        }
        if cancel {
            self.cancel_paste();
        }
        let _ = tab;
    }

    /// 标签“…”菜单（Tabby 的 tab context menu）。
    fn tab_menu_panel(&mut self, ui: &mut Ui, skin: &Skin) {
        let Some(i) = self.tab_menu else { return };
        let pal = skin.pal.clone();
        let anchor = self.tab_menu_anchor.unwrap_or_else(|| {
            let p = ui.input(|i| i.pointer.interact_pos()).unwrap_or(Pos2::new(120.0, 44.0));
            Rect::from_min_size(p, vec2(120.0, 30.0))
        });
        // 项目数量会随功能增加，菜单高度必须自适应并保证不溢出屏幕：
        // 超出可用空间时内部滚动，贴近视口底部时向上收。
        let want_h: f32 = 17.0 * 24.0 + 4.0 * 9.0 + 112.0;
        let max_h = (self.screen.height() - 16.0).max(200.0);
        let size = vec2(232.0, want_h.min(max_h));
        let top = (anchor.bottom() + 2.0).min(self.screen.bottom() - size.y - 4.0).max(self.screen.top() + 4.0);
        let rect = Rect::from_min_size(
            Pos2::new(anchor.left().min(self.screen.right() - size.x).max(self.screen.left() + 4.0), top),
            size,
        );
        chrome::menu_panel(ui, rect, skin);
        let inner = rect.shrink(6.0);
        self.menu_rect = Some(rect);
        self.menu_item_rects.clear();
        let mut pick: Option<TabAct> = None;
        let mut close_menu = false;
        in_rect(ui, "ui15:menu", inner, |ui| {
            // 屏幕矮时菜单内容改为内部滚动，避免选项画到框外点不到
            egui::ScrollArea::vertical().id_salt("tab-menu").auto_shrink([false, false]).show(ui, |ui| {
            let items: Vec<(&str, TabAct)> = vec![
                ("重命名标签", TabAct::Rename),
                ("复制标签", TabAct::Duplicate),
                ("固定标签", TabAct::Pin),
                ("关闭其他标签", TabAct::CloseOthers),
                ("关闭左侧标签", TabAct::CloseLeft),
                ("关闭右侧标签", TabAct::CloseRight),
                ("断开连接", TabAct::Disconnect),
                ("重新连接", TabAct::Reconnect),
                ("拆到右边 (Ctrl-Shift-S)", TabAct::SplitRight),
                ("拆到下面 (Ctrl-Shift-D)", TabAct::SplitBottom),
                ("拆到左边", TabAct::SplitLeft),
                ("拆到上面", TabAct::SplitTop),
                ("最大化面板 (Ctrl-Alt-Enter)", TabAct::MaximizePane),
                ("等分面板", TabAct::EqualizePanes),
                ("关闭当前面板", TabAct::ClosePane),
                ("把布局存为配置文件", TabAct::SaveLayout),
                ("在新窗口打开该标签", TabAct::DetachWindow),
            ];
            let mut chosen: Option<usize> = None;
            for (n, (text, _)) in items.iter().enumerate() {
                let mb = ui.add(egui::Button::new(WidgetText::from(*text).color(pal.text)).min_size(vec2(ui.available_width(), 24.0)));
                self.menu_item_rects.push((text.to_string(), mb.rect));
                if mb.clicked() {
                    chosen = Some(n);
                }
                if n == 1 || n == 4 || n == 8 || n == 12 {
                    ui.separator();
                }
            }
            if let Some(n) = chosen {
                pick = Some(items[n].1);
            }
            ui.label(WidgetText::from("标签颜色").color(pal.text_faint).size(prism::text::CAPTION2));
            let colors: [(&str, TabAct); 7] = [
                ("无", TabAct::NoColor),
                ("蓝", TabAct::Blue),
                ("绿", TabAct::Green),
                ("橙", TabAct::Orange),
                ("紫", TabAct::Purple),
                ("红", TabAct::Red),
                ("黄", TabAct::Yellow),
            ];
            let mut col: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                for (m, (t, _)) in colors.iter().enumerate() {
                    if ui.selectable_label(false, *t).clicked() {
                        col = Some(m);
                    }
                }
            });
            if let Some(m) = col {
                pick = Some(colors[m].1);
            }
            ui.separator();
            if ui.add(egui::Button::new("取消").min_size(vec2(inner.width(), 22.0))).clicked() {
                close_menu = true;
            }
            });
        });
        // 点菜单外面关掉；但开启菜单的那一帧不算
        if self.tab_menu_fresh > 0 {
            self.tab_menu_fresh -= 1;
        } else if ui.input(|x| x.pointer.button_clicked(egui::PointerButton::Primary))
            && !ui.input(|x| x.pointer.latest_pos().map(|p| rect.contains(p)).unwrap_or(false))
        {
            close_menu = true;
        }
        if let Some(a) = pick {
            // tab_action 自己会关掉菜单；这里提前清掉会让它取不到目标标签
            self.tab_action(&ui.ctx().clone(), a);
        }
        if close_menu {
            self.tab_menu = None;
        }
        let _ = i;
    }

    /// 重命名标签的小弹窗（Tabby 用 PromptModal）。
    fn rename_panel(&mut self, ui: &mut Ui, skin: &Skin) {
        let Some(i) = self.renaming else { return };
        let pal = skin.pal.clone();
        let rect = Rect::from_center_size(self.screen.center(), (egui::vec2(420.0, 150.0)).min((self.screen.size() - vec2(24.0, 16.0)).max(vec2(320.0, 140.0))));
        chrome::panel_opaque(ui, rect, skin);
        let inner = rect.shrink(18.0);
        let mut ok = false;
        let mut cancel = false;
        in_rect(ui, "ui16:rename", inner, |ui| {
            ui.label(WidgetText::from("重命名标签").size(prism::text::TITLE3).color(pal.text_strong));
            ui.add_space(8.0);
            let r = ui.add(egui::TextEdit::singleline(&mut self.rename_draft).desired_width(inner.width()).hint_text("标签名"));
            r.request_focus();
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chrome::button(ui, "取消", &UiButton::new().ghost(), skin).clicked() {
                    cancel = true;
                }
                if chrome::button(ui, "确定", &UiButton::new().accent(), skin).clicked() {
                    ok = true;
                }
                if ui.input(|x| x.key_pressed(egui::Key::Enter)) {
                    ok = true;
                }
            });
        });
        if ok {
            let name = self.rename_draft.trim().to_string();
            if let Some(t) = self.tabs.get_mut(i) {
                t.custom_title = if name.is_empty() { None } else { Some(name) };
            }
            self.renaming = None;
            self.focus_terminal();
        }
        if cancel {
            self.renaming = None;
            self.focus_terminal();
        }
    }

    fn prompt_layer(&mut self, ui: &mut Ui, skin: &Skin) {
        let rect = self.screen;
        // 主机密钥确认期间背景必须完全不可点：否则误点终端就可能绕过指纹核对。
        // 遮罩带命中区后，Esc 等价于「拒绝并断开」。
        let keep: Vec<Rect> = match &self.prompt {
            Some(Prompt::HostKey { .. }) => vec![Rect::from_center_size(rect.center(), (egui::vec2(620.0, 320.0)).min((rect.size() - vec2(24.0, 16.0)).max(vec2(320.0, 200.0))))],
            Some(Prompt::Ask { .. }) => vec![Rect::from_center_size(rect.center(), (egui::vec2(480.0, 250.0)).min((rect.size() - vec2(24.0, 16.0)).max(vec2(320.0, 200.0))))],
            None => Vec::new(),
        };
        let esc = self.modal_scrim(ui, skin, &keep, "prompt", false);
        let taken = self.prompt.take();
        let fit = |want: Vec2| want.min((rect.size() - vec2(24.0, 16.0)).max(vec2(320.0, 200.0)));
        match taken {
            Some(Prompt::HostKey { host, port, algo, fingerprint, line, changed, respond }) => {
                if esc {
                    if let Some(tx) = respond {
                        let _ = tx.send(HostKeyAnswer::Reject);
                    }
                    self.toast("已取消：未接受该主机密钥");
                    self.focus_terminal();
                    return;
                }
                let panel = Rect::from_center_size(rect.center(), fit(vec2(620.0, 320.0)));
                chrome::panel_opaque(ui, panel, skin);
                let inner = panel.shrink(22.0);
                let pal = skin.pal.clone();
                let mono = FontSel::mono(ui);
                let body = FontSel::body(ui);
                let head = FontSel::heading(ui);
                let p = ui.painter();
                p.text(inner.min, Align2::LEFT_TOP, if changed { "主机密钥已变更！" } else { "确认服务器身份" }, head.clone(), if changed { pal.err } else { pal.text_strong });
                let y0 = inner.top() + 34.0;
                p.text(Pos2::new(inner.left(), y0), Align2::LEFT_TOP, format!("{host}:{port}"), body.clone(), pal.text);
                p.text(Pos2::new(inner.left(), y0 + 26.0), Align2::LEFT_TOP, format!("密钥类型：{algo}"), body.clone(), pal.text_dim);
                p.text(Pos2::new(inner.left(), y0 + 54.0), Align2::LEFT_TOP, "SHA256 指纹", FontSel::small(ui), pal.text_faint);
                p.text(Pos2::new(inner.left(), y0 + 74.0), Align2::LEFT_TOP, fingerprint.as_str(), body.clone(), pal.accent);
                p.text(Pos2::new(inner.left(), y0 + 102.0), Align2::LEFT_TOP, "公钥", FontSel::small(ui), pal.text_faint);
                let kg = chrome::fit_text(ui, truncate(&line, 96).as_str(), mono, pal.text_dim, inner.width().max(60.0));
                p.galley(Pos2::new(inner.left(), y0 + 120.0), kg, pal.text_dim);
                let wg = p.layout(
                    "若指纹与服务器管理员提供的不一致，可能存在中间人攻击风险。".to_string(),
                    FontSel::small(ui),
                    pal.warn,
                    inner.width().max(60.0),
                );
                p.galley(Pos2::new(inner.left(), y0 + 150.0), wg, pal.warn);
                let queued = self.prompt_queue.len();
                if queued > 0 {
                    p.text(
                        Pos2::new(inner.left(), y0 + 178.0),
                        Align2::LEFT_TOP,
                        format!("队列中还有 {queued} 个待处理的确认"),
                        FontSel::small(ui),
                        pal.text_faint,
                    );
                }
                let btns = Rect::from_min_max(Pos2::new(inner.left(), panel.bottom() - 54.0), Pos2::new(inner.right(), panel.bottom() - 18.0));
                let mut ans = None;
                crate::ui::in_rect(ui, "ui9:btns", btns, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if chrome::button(ui, "断开连接", &UiButton::new().danger(), skin).clicked() {
                            ans = Some(HostKeyAnswer::Reject);
                        }
                        if chrome::button(ui, "仅本次接受", &UiButton::new(), skin).clicked() {
                            ans = Some(HostKeyAnswer::AcceptOnce);
                        }
                        if chrome::button(ui, "接受并保存密钥", &UiButton::new().accent(), skin).clicked() {
                            ans = Some(HostKeyAnswer::AcceptAndSave);
                        }
                    });
                });
                match ans {
                    Some(answer) => {
                        if let Some(tx) = respond {
                            let _ = tx.send(answer);
                        }
                        self.focus_terminal();
                    }
                    // 还没决定：原样放回（必须带上 respond 通道），下一帧继续等用户点
                    None => {
                        self.prompt = Some(Prompt::HostKey { host, port, algo, fingerprint, line, changed, respond });
                        ui.ctx().request_repaint();
                    }
                }
            }
            Some(Prompt::Ask { title, prompt, echo, respond, value }) => {
                if esc {
                    if let Some(tx) = respond {
                        let _ = tx.send(String::new());
                    }
                    self.focus_terminal();
                    return;
                }
                let panel = Rect::from_center_size(rect.center(), fit(vec2(480.0, 250.0)));
                chrome::panel_opaque(ui, panel, skin);
                let inner = panel.shrink(22.0);
                let pal = skin.pal.clone();
                let head = FontSel::heading(ui);
                let body = FontSel::body(ui);
                let mono = FontSel::mono(ui);
                let p = ui.painter();
                p.text(inner.min, Align2::LEFT_TOP, title.clone(), head, pal.text_strong);
                let mut y = inner.top() + 34.0;
                for line in prompt.lines() {
                    p.text(Pos2::new(inner.left(), y), Align2::LEFT_TOP, line, body.clone(), pal.text_dim);
                    y += 20.0;
                }
                let mut value = value;
                let mut commit = false;
                let mut cancel = false;
                let field = Rect::from_min_max(Pos2::new(inner.left(), y + 14.0), Pos2::new(inner.right(), y + 48.0));
                let queued = self.prompt_queue.len();
                if queued > 0 {
                    p.text(
                        Pos2::new(inner.left(), (field.bottom() + 8.0).min(panel.bottom() - 76.0)),
                        Align2::LEFT_TOP,
                        format!("队列中还有 {queued} 个待处理的确认"),
                        FontSel::small(ui),
                        pal.text_faint,
                    );
                }
                crate::ui::in_rect(ui, "ui10:field", field, |ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut value)
                            .desired_width(field.width())
                            .password(!echo)
                            .font(egui::FontSelection::from(TextStyle::Monospace)),
                    );
                    input_frame(ui, &r, skin);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        commit = true;
                    }
                });
                let btns = Rect::from_min_max(Pos2::new(inner.left(), panel.bottom() - 54.0), Pos2::new(inner.right(), panel.bottom() - 18.0));
                crate::ui::in_rect(ui, "ui11:btns", btns, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if chrome::button(ui, "取消", &UiButton::new(), skin).clicked() {
                            cancel = true;
                        }
                        if chrome::button(ui, "确定", &UiButton::new().accent().width(96.0), skin).clicked() {
                            commit = true;
                        }
                    });
                });
                let _ = mono;
                if commit || cancel {
                    if let Some(tx) = respond {
                        let _ = tx.send(if commit { value } else { String::new() });
                    }
                    self.focus_terminal();
                } else {
                    self.prompt = Some(Prompt::Ask { title, prompt, echo, value, respond });
                }
                ui.ctx().request_repaint();
            }
            None => {}
        }
    }

    fn toast_layer(&mut self, ui: &mut Ui, skin: &Skin, now: f64) {
        if self.status.is_empty() {
            return;
        }
        let rect = self.screen;
        let body = FontSel::body(ui);
        let p = ui.painter();
        let status = self.status.clone();
        let mut y = rect.bottom() - 74.0;
        // 从最新一条往上叠：单槽会让后一条直接顶掉前一条，用户看不到真正失败的原因。
        for (msg, at) in status.iter().rev() {
            let life = (((now - at) / 3.4).clamp(0.0, 1.0)) as f32;
            let fade = if life > 0.82 { 1.0 - (life - 0.82) / 0.18 } else { 1.0 };
            let galley = p.layout(msg.clone(), body.clone(), skin.pal.text, (rect.width() - 260.0).max(160.0));
            let size = galley.size() + vec2(36.0, 22.0);
            let r = Rect::from_center_size(
                Pos2::new(rect.center().x, y - size.y / 2.0),
                size,
            );
            let mut g = skin.glass_banner();
            g.tint = with_alpha(g.tint, g.tint.a() as f32 / 255.0 * fade);
            chrome::plate(ui, r, skin.r_pill(), &g, true);
            p.galley(r.min + vec2(18.0, 11.0), galley, with_alpha(skin.pal.text, fade));
            y = r.top() - 8.0;
        }
    }

    /// 打开选择器（Tabby 的 core:profile-selector，Ctrl-Shift-E）。
    pub fn open_selector(&mut self) {
        self.selector_query.clear();
        self.selector_selected = 0;
        self.overlay = Overlay::Selector;
    }

    fn selector_panel(&mut self, ui: &mut Ui, panel: Rect, skin: &Skin) {
        self.selector_panel_rect = Some(panel);
        use egui::Key;
        chrome::panel_opaque(ui, panel, skin);
        let pal = skin.pal.clone();
        let inner = panel.shrink(18.0);
        let entries = self.selector_entries();

        let head = Rect::from_min_max(inner.min, Pos2::new(inner.right(), inner.top() + 66.0));
        let mut activate: Option<usize> = None;
        let mut close = false;
        in_rect(ui, "ui14:head", head, |ui| {
            ui.label(WidgetText::from("选择配置文件或输入地址").size(prism::text::TITLE3).color(pal.text_strong));
            ui.add_space(6.0);
            let mut q = self.selector_query.clone();
            let r = ui.add(
                egui::TextEdit::singleline(&mut q)
                    .hint_text("root@10.0.0.1:22 或 ssh root@host -p 2222")
                    .desired_width(inner.width() - 8.0)
                    .font(FontSel::mono(ui)),
            );
            r.request_focus();
            if r.changed() && q != self.selector_query {
                self.selector_query = q.clone();
                self.selector_selected = 0;
            }
            let n = entries.len().max(1);
            let ui_input = |k: Key| ui.input(|i| i.key_pressed(k));
            if ui_input(Key::ArrowDown) {
                self.selector_selected = (self.selector_selected + 1).min(n - 1);
            }
            if ui_input(Key::ArrowUp) {
                self.selector_selected = self.selector_selected.saturating_sub(1);
            }
            if ui_input(Key::PageDown) {
                self.selector_selected = (self.selector_selected + 10).min(n - 1);
            }
            if ui_input(Key::PageUp) {
                self.selector_selected = self.selector_selected.saturating_sub(10);
            }
            if ui_input(Key::Escape) {
                close = true;
            }
            // Tabby：列表未被过滤时按退格，把选中项的等价写法回填到输入框
            if ui_input(Key::Backspace) && self.selector_query.is_empty() {
                if let Some(e) = entries.get(self.selector_selected) {
                    if !e.free_input.is_empty() {
                        self.selector_query = e.free_input.clone();
                    }
                }
            }
            if ui_input(Key::Enter) {
                activate = Some(self.selector_selected.min(entries.len().saturating_sub(1)));
            }
        });

        let list = Rect::from_min_max(Pos2::new(inner.left(), head.bottom() + 4.0), Pos2::new(inner.right(), inner.bottom() - 4.0));
        let mut hover_pick: Option<usize> = None;
        in_rect(ui, "ui14:list", list, |ui| {
            ScrollArea::vertical().id_salt("selector").auto_shrink([false, false]).show(ui, |ui| {
                let mut shown_group = String::from("\u{1}");
                for (i, e) in entries.iter().enumerate() {
                    if e.group != shown_group {
                        shown_group = e.group.clone();
                        ui.add_space(8.0);
                        ui.label(WidgetText::from(shown_group.clone()).color(pal.text_faint).size(prism::text::CAPTION2));
                    }
                    let selected = i == self.selector_selected;
                    let (rect, resp) = ui.allocate_at_least(vec2(list.width(), 34.0), egui::Sense::click());
                    let p = ui.painter();
                    let a = if selected {
                        prism::state::SELECTED + prism::state::FOCUSED * 0.5
                    } else if resp.hovered() {
                        prism::state::HOVER
                    } else {
                        0.0
                    };
                    if a > 0.0 {
                        p.rect_filled(rect.shrink2(vec2(2.0, 1.0)), skin.r_row(), with_alpha(pal.text, a));
                    }
                    let ink_x = rect.left() + 10.0;
                    if selected {
                        p.rect_filled(
                            Rect::from_min_size(Pos2::new(rect.left() + 3.0, rect.center().y - 8.0), vec2(3.0, 16.0)),
                            CornerRadius::same(2),
                            pal.accent,
                        );
                    }
                    p.text(
                        Pos2::new(ink_x, rect.center().y - if e.sub.is_empty() { 0.0 } else { 7.0 }),
                        egui::Align2::LEFT_CENTER,
                        e.label.clone(),
                        FontSel::body(ui),
                        pal.text_strong,
                    );
                    if !e.sub.is_empty() {
                        p.text(
                            Pos2::new(ink_x, rect.center().y + 8.0),
                            egui::Align2::LEFT_CENTER,
                            e.sub.clone(),
                            FontSel::small(ui),
                            pal.text_dim,
                        );
                    }
                    if resp.clicked() {
                        hover_pick = Some(i);
                    }
                }
                if entries.is_empty() {
                    ui.label(WidgetText::from("没有匹配的配置文件").color(pal.text_dim));
                }
            });
        });

        if close {
            self.overlay = Overlay::None;
            self.focus_terminal();
        }
        if let Some(i) = activate.or(hover_pick) {
            self.selector_activate(i);
        }
        ui.ctx().request_repaint();
    }

    fn session_form(&mut self, ui: &mut Ui, panel: Rect, skin: &Skin) {
        chrome::panel_opaque(ui, panel, skin);
        self.session_panel_rect = Some(panel);
        let pal = &skin.pal;
        let inner = panel.shrink(22.0);
        let btn_band = 58.0;
        let form_rect = Rect::from_min_max(inner.min, pos2(inner.right(), inner.bottom() - btn_band));
        let mut save = false;
        let mut connect = false;
        let mut cancel = false;
        let mut delete = false;
        let mut fields: Vec<(String, Rect)> = Vec::new();
        let mut acts: Vec<(String, Rect)> = Vec::new();
        let px = skin.ui_px(ui);
        let field_h = chrome::field_h(px);

        // 表单直接绑定 self.editing：它就是打开对话框时拷出来的草稿。
        in_rect(ui, "ui12:inner", form_rect, |ui| {
            // id 带 form_epoch：每次重新打开表单都是一块全新的滚动状态，
            // 否则上一轮的滚动位置会把标题顶出视野（字段加了底色后行高变高，更容易撞上）。
            ScrollArea::vertical().id_salt(("form", self.form_epoch)).auto_shrink([false, false]).show(ui, |ui| {
                let full = ui.available_width();
                ui.label(
                    WidgetText::from(if self.edit_target.is_some() { "编辑会话" } else { "新建会话" })
                        .size(prism::text::TITLE3)
                        .color(pal.text_strong),
                );
                ui.add_space(2.0);
                ui.label(
                    WidgetText::from("填好主机、端口、用户名和密码就能直接连，其余都在「高级选项」里。")
                        .color(pal.text_faint)
                        .size(prism::text::CAPTION),
                );

                // ─────────────── 连接 ───────────────
                fsection(ui, pal, "连接", "地址与账号");
                let (rr, _) = ftext(ui, skin, "名称", &mut self.editing.name, full, false, field_h);
                fields.push(("name".into(), rr));
                let (rh, _) = ftext(ui, skin, "主机地址", &mut self.editing.host, full, true, field_h);
                fields.push(("host".into(), rh));
                // 端口与用户名：等宽两列，左右两端都与整行字段对齐
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(12.0, 0.0);
                    let col = (full - 12.0) * 0.5;
                    ui.vertical(|ui| {
                        // 端口走与「用户名」完全相同的那一个 ftext 调用路径
                        // （标签也由 ftext 画，别再自己加一遍，否则字段会被顶下去 16px）。
                        // 之前用 DragValue 自己铺底，同一个 field_h 算出来的实际高度
                        // 差 6.6px（36.7 vs 43.3），两个并排的框一眼就不一样高。
                        if self.port_draft_for != self.editing.id {
                            self.port_draft_for = self.editing.id.clone();
                            self.port_draft = self.editing.port.to_string();
                        }
                        let (rp, ch) = ftext(ui, skin, "端口", &mut self.port_draft, col, true, field_h);
                        if ch {
                            let digits: String = self.port_draft.chars().filter(|c| c.is_ascii_digit()).take(5).collect();
                            if let Ok(v) = digits.parse::<u16>() {
                                if v >= 1 {
                                    self.editing.port = v;
                                }
                            }
                            self.port_draft = digits;
                        }
                        fields.push(("port".into(), rp));
                    });
                    ui.vertical(|ui| {
                        let (ru, _) = ftext(ui, skin, "用户名", &mut self.editing.user, col, true, field_h);
                        fields.push(("user".into(), ru));
                    });
                });

                // ─────────────── 认证 ───────────────
                fsection(ui, pal, "认证", "认证方式与密码");
                ui.label(WidgetText::from("认证方式").color(pal.text_dim).size(prism::text::CAPTION));
                {
                    let mut auth_label = self.editing.auth.label().to_string();
                    egui::ComboBox::from_id_salt("pf-auth")
                        .width(180.0)
                        .selected_text(auth_label.clone())
                        .show_ui(ui, |ui| {
                            for a in AuthMethod::all() {
                                ui.selectable_value(&mut auth_label, a.label().to_string(), a.label());
                            }
                        });
                    if let Some(a) = AuthMethod::all().iter().find(|a| a.label() == auth_label) {
                        self.editing.auth = *a;
                    }
                }
                ui.add_space(6.0);
                ui.label(WidgetText::from("密码").color(pal.text_dim).size(prism::text::CAPTION));
                let mut pw = self.editing_password.clone();
                let r = ui.add(
                    egui::TextEdit::singleline(&mut pw)
                        .password(!self.show_editing_password)
                        .desired_width(full)
                        .min_size(vec2(full, field_h - 18.0))
                        .align(egui::Align2::LEFT_CENTER)
                        .frame(chrome::field_frame(skin))
                        .hint_text("键盘交互式 / 密码认证时使用"),
                );
                fields.push(("password".into(), r.rect));
                if r.changed() {
                    self.editing_password = pw;
                }
                if r.has_focus() {
                    input_frame(ui, &r, skin);
                }
                // 显隐密码压在输入框右端内侧（iOS 做法）；以前它单独占一行挂在左边，
                // 看上去像个跟密码框无关的孤立图标。
                {
                    let side = 26.0f32;
                    let eye_rect = Rect::from_center_size(
                        Pos2::new(r.rect.right() - side * 0.5 - 8.0, r.rect.center().y),
                        Vec2::splat(side),
                    );
                    let eye = ui
                        .interact(eye_rect, egui::Id::unique("pf-pw-eye"), Sense::click())
                        .on_hover_text("显示 / 隐藏密码");
                    let glyph = if self.show_editing_password { "\u{1f441}" } else { "\u{1f441}\u{200d}\u{1f5e8}" };
                    let g = ui.painter().layout_no_wrap(glyph.to_string(), FontId::proportional(px * 0.78), pal.text_dim);
                    ui.painter().galley(
                        Pos2::new(eye_rect.center().x - g.size().x / 2.0, eye_rect.center().y - g.size().y / 2.0),
                        g,
                        pal.text_dim,
                    );
                    if eye.clicked() {
                        self.show_editing_password = !self.show_editing_password;
                    }
                }
                ui.add_space(2.0);
                fcheck(ui, &mut self.editing.save_password, "记住密码 / 私钥口令（DPAPI 加密保存在本机）", px);
                ui.label(
                    WidgetText::from(crate::win::secret_backend_label())
                        .color(pal.text_faint)
                        .size(prism::text::CAPTION2),
                );

                // ─────────────── 高级选项 ───────────────
                let set_count = self.advanced_fields_in_use();
                ui.add_space(prism::m::SECTION_GAP);
                let arrow = if self.form_advanced { "\u{25be}" } else { "\u{25b8}" };
                let adv_label = if set_count > 0 {
                    format!("{arrow} 高级选项（已设置 {set_count} 项）")
                } else {
                    format!("{arrow} 高级选项")
                };
                let adv = chrome::button(
                    ui,
                    &adv_label,
                    &UiButton::new().ghost().height((field_h * 0.74).max(28.0)),
                    skin,
                )
                .on_hover_text("分组、私钥、跳板机、代理、端口转发、启动命令、算法偏好等");
                if adv.clicked() {
                    self.form_advanced = !self.form_advanced;
                }

                if self.form_advanced {
                    ui.add_space(6.0);
                    // 分组名只更新到草稿，不立即建组（否则每敲一个字就建一个组）
                    let gname = crate::config::group_title(&self.cfg.groups, &self.editing.group);
                    let mut draft_group = gname;
                    let (gr, gr_changed) = ftext(ui, skin, "分组", &mut draft_group, full, false, field_h);
                    fields.push(("group".into(), gr));
                    if gr_changed {
                        self.editing.group = draft_group.clone();
                    }

                    fsub(ui, pal, "私钥");
                    let (rp, _) = ftext(ui, skin, "私钥口令", &mut self.editing_passphrase, full, false, field_h);
                    fields.push(("passphrase".into(), rp));
                    ui.add_space(4.0);
                    ui.label(WidgetText::from("私钥路径（可选，按顺序尝试）").color(pal.text_dim).size(prism::text::CAPTION));
                    let mut del_key: Option<usize> = None;
                    let nkeys = self.editing.private_keys.len();
                    for ki in 0..nkeys {
                        let mut path = self.editing.private_keys[ki].clone();
                        let (kr, _) = ftext(ui, skin, &format!("私钥 {}", ki + 1), &mut path, full - 84.0, true, field_h);
                        fields.push((format!("key{ki}"), kr));
                        self.editing.private_keys[ki] = path;
                        let db = chrome::button(ui, "删除", &UiButton::new().ghost().height(field_h * 0.66), skin);
                        acts.push((format!("key_del{ki}"), db.rect));
                        if db.clicked() {
                            del_key = Some(ki);
                        }
                    }
                    let ab = chrome::button(ui, "添加私钥", &UiButton::new().icon(skin.icons.add()), skin);
                    acts.push(("key_add".into(), ab.rect));
                    if ab.clicked() {
                        self.editing.private_keys.push(String::new());
                    }
                    if let Some(ki) = del_key {
                        self.editing.private_keys.remove(ki);
                    }

                    fsub(ui, pal, "外观");
                    let mut draft = self.editing.icon.clone();
                    let (ri, _) = ftext(ui, skin, "图标名", &mut draft, 200.0, true, field_h);
                    fields.push(("icon".into(), ri));
                    // 图标画廊单独一行：以前塞在 ui.horizontal 里，一整排圆形按钮
                    // 会顶到面板右边缘之外被裁掉。
                    self.icon_browser(ui, &mut draft, skin);
                    self.editing.icon = draft;
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
                        ui.label(WidgetText::from("选择器权重").color(pal.text_dim).size(prism::text::CAPTION));
                        let mut wt = self.editing.weight;
                        let slot = field_slot(ui, skin, 96.0, field_h);
                        let wr = ui.put(slot, egui::DragValue::new(&mut wt).range(-100..=100));
                        if wr.has_focus() {
                            input_frame(ui, &wr, skin);
                        }
                        self.editing.weight = wt;
                        fields.push(("weight".into(), slot));
                        let mut tpl = self.editing.is_template;
                        if fcheck(ui, &mut tpl, "作为模板（不在列表里显示）", px) {
                            self.editing.is_template = tpl;
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(WidgetText::from("连接标签颜色").color(pal.text_dim).size(prism::text::CAPTION));
                    ui.horizontal(|ui| {
                        let swatches = [0x0000_0000u32, 0x61af_ef, 0x98c3_79, 0xe5c0_7b, 0xe06c_75, 0xc678_dd, 0x56b6_c2];
                        for c in swatches {
                            let (r2, resp) = ui.allocate_at_least(Vec2::splat(22.0), Sense::click());
                            let on = self.editing.color == c;
                            ui.painter().rect(
                                r2.shrink(3.0),
                                99u8,
                                if c == 0 { with_alpha(pal.text, 0.25) } else { hex(c) },
                                if on { Stroke::new(2.0, pal.accent) } else { Stroke::new(1.0, pal.border) },
                                StrokeKind::Middle,
                            );
                            if resp.clicked() {
                                self.editing.color = c;
                            }
                        }
                        if self.editing.color == 0 {
                            ui.label(WidgetText::from("默认").color(pal.text_faint).size(prism::text::CAPTION2));
                        }
                    });

                    fsub(ui, pal, "跳板、代理与端口转发");
                    ui.label(
                        WidgetText::from("优先级：跳板机 > ProxyCommand > SOCKS5 > HTTP > 直连")
                            .color(pal.text_faint)
                            .size(prism::text::CAPTION2),
                    );
                    let (rj, _) = ftext(ui, skin, "跳板机（配置文件名 / user@host:port）", &mut self.editing.jump_host, full, true, field_h);
                    fields.push(("jump".into(), rj));
                    let (rx, _) = ftext(ui, skin, "ProxyCommand（如 ssh -W %h:%p gateway）", &mut self.editing.proxy_command, full, true, field_h);
                    fields.push(("proxy".into(), rx));
                    let socks_port0 = self.editing.socks_proxy_port;
                    let http_port0 = self.editing.http_proxy_port;
                    let mut socks_edit: Option<u16> = None;
                    let mut http_edit: Option<u16> = None;
                    let mut socks_host = self.editing.socks_proxy_host.clone();
                    let mut http_host = self.editing.http_proxy_host.clone();
                    let mut sp_text = socks_port0.to_string();
                    let mut hp_text = http_port0.to_string();
                    for (tag, host, port_text, ph, key) in [
                        ("SOCKS5 代理", &mut socks_host, &mut sp_text, "1080", "socks_host"),
                        ("HTTP 代理", &mut http_host, &mut hp_text, "8080", "http_host"),
                    ] {
                        ui.label(WidgetText::from(tag).color(pal.text_dim).size(prism::text::CAPTION));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                            let col = (full - 10.0) * 0.74;
                            let rh2 = ui.add(
                                egui::TextEdit::singleline(host)
                                    .desired_width(col)
                                    .min_size(vec2(col, field_h - 18.0))
                                    .align(egui::Align2::LEFT_CENTER)
                                    .frame(chrome::field_frame(skin))
                                    .hint_text("127.0.0.1"),
                            );
                            fields.push((key.into(), rh2.rect));
                            let pw2 = (full - col - 10.0).max(48.0);
                            let rp2 = ui.add(
                                egui::TextEdit::singleline(port_text)
                                    .desired_width(pw2)
                                    .min_size(vec2(pw2, field_h - 18.0))
                                    .align(egui::Align2::LEFT_CENTER)
                                    .frame(chrome::field_frame(skin))
                                    .hint_text(ph),
                            );
                            if rp2.changed() {
                                let v = port_text.trim().parse::<u16>().unwrap_or(0);
                                if tag.starts_with("SOCKS") {
                                    socks_edit = Some(v);
                                } else {
                                    http_edit = Some(v);
                                }
                            }
                        });
                    }
                    self.editing.socks_proxy_host = socks_host;
                    self.editing.http_proxy_host = http_host;
                    if let Some(v) = socks_edit {
                        self.editing.socks_proxy_port = v;
                    }
                    if let Some(v) = http_edit {
                        self.editing.http_proxy_port = v;
                    }

                    ui.add_space(6.0);
                    ui.label(
                        WidgetText::from("端口转发（OpenSSH 写法，如 -L 8080:10.0.0.5:80）")
                            .color(pal.text_dim)
                            .size(prism::text::CAPTION),
                    );
                    let mut del_fwd: Option<usize> = None;
                    let nfwd = self.fwd_specs.len();
                    for fi in 0..nfwd {
                        let mut spec = self.fwd_specs[fi].clone();
                        let (fr, _) = ftext(ui, skin, &format!("转发 {}", fi + 1), &mut spec, full - 84.0, true, field_h);
                        fields.push((format!("fwd{fi}"), fr));
                        self.fwd_specs[fi] = spec;
                        let db = chrome::button(ui, "删除", &UiButton::new().ghost().height(field_h * 0.66), skin);
                        acts.push((format!("fwd_del{fi}"), db.rect));
                        if db.clicked() {
                            del_fwd = Some(fi);
                        }
                    }
                    let ab = chrome::button(ui, "添加转发", &UiButton::new().icon(skin.icons.add()), skin);
                    acts.push(("fwd_add".into(), ab.rect));
                    if ab.clicked() {
                        self.add_forwarding_spec();
                    }
                    if let Some(fi) = del_fwd {
                        self.fwd_specs.remove(fi);
                    }
                    let invalid_fwd = self.sync_fwd_specs();
                    if invalid_fwd > 0 {
                        ui.label(
                            WidgetText::from(format!("{invalid_fwd} 条转发写法无效，保存时会被忽略"))
                                .color(pal.err)
                                .size(prism::text::CAPTION2),
                        );
                    }

                    fsub(ui, pal, "会话行为");
                    let (rc, _) = ftext(ui, skin, "起始目录（可选）", &mut self.editing.cwd, full, true, field_h);
                    fields.push(("cwd".into(), rc));
                    fcheck(ui, &mut self.editing.remember_cwd, "记住远端上报的当前目录", px);
                    fcheck(ui, &mut self.editing.skip_banner, "不显示服务器 banner", px);
                    fcheck(ui, &mut self.editing.disable_dynamic_title, "始终显示配置文件名（忽略远端动态标题）", px);
                    ui.add_space(4.0);
                    ui.label(WidgetText::from("连接后自动执行（可选）").color(pal.text_dim).size(prism::text::CAPTION));
                    let rs = ui.add(
                        egui::TextEdit::multiline(&mut self.editing.startup_command)
                            .desired_width(full)
                            .desired_rows(2)
                            .frame(chrome::field_frame(skin))
                            .font(FontSel::mono(ui)),
                    );
                    fields.push(("startup".into(), rs.rect));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
                        ui.label(WidgetText::from("会话结束时").color(pal.text_dim).size(prism::text::CAPTION));
                        let mut end_label = self.editing.behavior_on_end.label().to_string();
                        egui::ComboBox::from_id_salt("pf-end")
                            .selected_text(end_label.clone())
                            .show_ui(ui, |ui| {
                                for b in SessionEnd::all() {
                                    ui.selectable_value(&mut end_label, b.label().to_string(), b.label());
                                }
                            });
                        if let Some(b) = SessionEnd::all().iter().find(|b| b.label() == end_label) {
                            self.editing.behavior_on_end = *b;
                        }
                        ui.add_space(12.0);
                        ui.label(WidgetText::from("关闭前确认").color(pal.text_dim).size(prism::text::CAPTION));
                        let cur = match self.editing.warn_on_close {
                            None => 0,
                            Some(true) => 1,
                            Some(false) => 2,
                        };
                        if let Some(i) =
                            chrome::segmented(ui, egui::Id::unique("pf-warn-close"), &["跟随全局", "是", "否"], cur, skin)
                        {
                            self.editing.warn_on_close = match i {
                                1 => Some(true),
                                2 => Some(false),
                                _ => None,
                            };
                        }
                    });
                    ui.add_space(2.0);
                    fcheck(ui, &mut self.editing.x11_forwarding, "X11 转发", px);
                    fcheck(ui, &mut self.editing.agent_forwarding, "SSH agent 转发", px);
                    fcheck(ui, &mut self.editing.reuse_session, "复用已有连接（同主机只建一条 SSH 连接）", px);

                    fsub(ui, pal, "连接时序、登录脚本与算法偏好");
                    ui.label(WidgetText::from("连接时序（0 = 用全局设置）").color(pal.text_dim).size(prism::text::CAPTION));
                    // 三个字段各占一行。之前是「标签 + 固定宽度输入框」并排三组塞进
                    // horizontal_wrapped，而 field_slot 用的是固定像素宽度，
                    // 窄面板下 wrapped 不会替我收缩它，最后一个字段整块画到面板外面。
                    // 纵向排列从根上不存在横向溢出。
                    let tw = full.min(240.0);
                    let mut rt = self.editing.ready_timeout_ms as i64;
                    ui.label(WidgetText::from("握手超时 (ms)").color(pal.text_dim).size(prism::text::CAPTION2));
                    let s1 = field_slot(ui, skin, tw, field_h);
                    ui.put(s1, egui::DragValue::new(&mut rt).range(0..=600_000i64).speed(500))
                        .on_hover_text("Tabby: readyTimeout —— 连接与握手等待上限");
                    self.editing.ready_timeout_ms = rt.max(0) as u64;
                    fields.push(("ready_timeout".into(), s1));
                    ui.add_space(4.0);
                    let mut ki = self.editing.keepalive_interval_ms as i64;
                    ui.label(WidgetText::from("保活间隔 (ms)").color(pal.text_dim).size(prism::text::CAPTION2));
                    let s2 = field_slot(ui, skin, tw, field_h);
                    ui.put(s2, egui::DragValue::new(&mut ki).range(0..=3_600_000i64).speed(1000))
                        .on_hover_text("Tabby: keepaliveInterval");
                    self.editing.keepalive_interval_ms = ki.max(0) as u64;
                    fields.push(("keepalive_interval".into(), s2));
                    ui.add_space(4.0);
                    let mut kc = self.editing.keepalive_count_max as i64;
                    ui.label(WidgetText::from("保活失败次数").color(pal.text_dim).size(prism::text::CAPTION2));
                    let s3 = field_slot(ui, skin, tw, field_h);
                    ui.put(s3, egui::DragValue::new(&mut kc).range(0..=100i64))
                        .on_hover_text("Tabby: keepaliveCountMax，0 = 默认 3");
                    self.editing.keepalive_count_max = kc.max(0) as u32;
                    fields.push(("keepalive_count".into(), s3));
                    ui.add_space(8.0);
                    ui.label(WidgetText::from("登录脚本（匹配输出后自动输入）").color(pal.text_dim).size(prism::text::CAPTION));
                    let mut del_script: Option<usize> = None;
                    let nsc = self.editing.login_scripts.len();
                    for si in 0..nsc {
                        let mut expect = self.editing.login_scripts[si].expect.clone();
                        let mut send = self.editing.login_scripts[si].send.clone();
                        let half = (full - 12.0) * 0.5;
                        let (er, _) = ftext(ui, skin, "匹配", &mut expect, half, true, field_h);
                        fields.push((format!("script{si}"), er));
                        self.editing.login_scripts[si].expect = expect;
                        let (sr, _) = ftext(ui, skin, "输入", &mut send, half, true, field_h);
                        self.editing.login_scripts[si].send = send;
                        let _ = sr;
                        ui.horizontal(|ui| {
                            fcheck(ui, &mut self.editing.login_scripts[si].is_regex, "正则", px);
                            fcheck(ui, &mut self.editing.login_scripts[si].optional, "可缺省", px);
                            let db = chrome::button(ui, "删除", &UiButton::new().ghost().height(field_h * 0.66), skin);
                            acts.push((format!("script_del{si}"), db.rect));
                            if db.clicked() {
                                del_script = Some(si);
                            }
                        });
                    }
                    let ab = chrome::button(ui, "添加脚本", &UiButton::new().icon(skin.icons.add()), skin);
                    acts.push(("script_add".into(), ab.rect));
                    if ab.clicked() {
                        self.editing.login_scripts.push(crate::config::LoginScript::default());
                    }
                    if let Some(si) = del_script {
                        self.editing.login_scripts.remove(si);
                    }
                    ui.add_space(8.0);
                    ui.label(WidgetText::from("算法偏好（逗号分隔，留空 = 默认）").color(pal.text_dim).size(prism::text::CAPTION));
                    let split_names = |t: &str| -> Vec<String> {
                        t.split([',', ' ', '\n'])
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect()
                    };
                    for (label, fidx) in [
                        ("密钥交换 kex", 0usize),
                        ("对称加密 cipher", 1),
                        ("消息认证 mac", 2),
                        ("主机密钥 host key", 3),
                        ("压缩 compression", 4),
                    ] {
                        let cur = self.editing.algorithms.list(fidx).join(", ");
                        let mut draft = cur;
                        let (rr2, changed) = ftext(ui, skin, label, &mut draft, full, true, field_h);
                        fields.push((format!("algo{fidx}"), rr2));
                        if changed {
                            self.editing.algorithms.set(fidx, split_names(&draft));
                        }
                    }
                }
                ui.add_space(8.0);
            });
        });

        self.form_fields = keep_last_rects(fields);
        self.form_action_rects = keep_last_rects(acts);
        self.form_panel = Some(panel);
        self.form_viewport = Some(form_rect);
        let btns = Rect::from_min_max(Pos2::new(inner.left(), panel.bottom() - 56.0), Pos2::new(inner.right(), panel.bottom() - 18.0));
        // 按钮条严格等宽平摊：面板变窄时文字截断，绝不把按钮挤出面板
        let n_btn = if self.edit_target.is_some() { 4 } else { 3 };
        let bw = ((btns.width() - 8.0 * (n_btn as f32 - 1.0)) / n_btn as f32).max(52.0);
        self.form_btn_rects.clear();
        in_rect(ui, "ui13:btns", btns, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let b = chrome::button(ui, "取消", &UiButton::new().ghost().exact_width(bw), skin);
                self.form_btn_rects.push(("取消".into(), b.rect));
                if b.clicked() {
                    cancel = true;
                }
                if self.edit_target.is_some() {
                    let b = chrome::button(ui, "删除", &UiButton::new().danger().exact_width(bw), skin);
                    self.form_btn_rects.push(("删除".into(), b.rect));
                    if b.clicked() {
                        delete = true;
                    }
                }
                let b = chrome::button(ui, "保存", &UiButton::new().exact_width(bw), skin);
                self.form_btn_rects.push(("保存".into(), b.rect));
                if b.clicked() {
                    save = true;
                }
                let b = chrome::button(ui, "保存并连接", &UiButton::new().accent().exact_width(bw), skin);
                self.form_btn_rects.push(("保存并连接".into(), b.rect));
                if b.clicked() {
                    save = true;
                    connect = true;
                }
            });
        });

        if save {
            self.save_editing(connect);
        }
        if delete {
            if let Some(i) = self.edit_target {
                self.delete_session(i);
            }
            self.overlay = Overlay::None;
        }
        if cancel {
            self.overlay = Overlay::None;
        }
    }

}

/// ── 会话表单的排版原语 ────────────────────────────────────────────
/// 之前标签一会儿在框上方、一会儿在框左边，控件宽度各写各的，复选框还沿用
/// body 字号（比标签高一大截），整页看着乱。这里收敛成四种固定形态。

/// 一级小节标题。
fn fsection(ui: &mut Ui, pal: &Palette, title: &str, hint: &str) {
    ui.add_space(prism::m::SECTION_GAP);
    ui.label(WidgetText::from(title).color(pal.text_strong).size(prism::text::SUBHEADLINE));
    if !hint.is_empty() {
        ui.label(WidgetText::from(hint).color(pal.text_faint).size(prism::text::CAPTION));
    }
    ui.add_space(4.0);
}

/// 高级选项里的二级小标题，比 fsection 低一级。
fn fsub(ui: &mut Ui, pal: &Palette, title: &str) {
    ui.add_space(prism::m::INFO_SECTION_SPACING);
    ui.label(WidgetText::from(title).color(pal.text_strong).size(prism::text::FOOTNOTE));
    ui.add_space(3.0);
}

/// egui 0.38 的 `DragValue` 与 `ComboBox` **自己不画任何背景**
/// （源码里没有 rect_filled / bg_fill，只画文字和箭头），所以直接放进表单就是「没有边框」。
/// 这里补一层字段底 + 发丝描边，与 `chrome::field_frame` 完全同款。
pub(crate) fn field_plate(ui: &Ui, rect: Rect, skin: &Skin) {
    let g = skin.glass_pill();
    let p = ui.painter();
    p.rect_filled(rect, skin.r_field(), g.tint);
    p.rect_stroke(
        rect,
        skin.r_field(),
        Stroke::new(prism::m::HAIRLINE, with_alpha(g.edge, g.edge_a.max(0.18))),
        StrokeKind::Inside,
    );
}

/// 表单里**唯一**的尺寸来源：占好一块字段矩形、画好底，控件再由调用方放进去。
/// `ftext` 也走这里，这样文本框、数字框的外框尺寸完全一致
/// （之前 TextEdit 自带 Frame 算出来的高度与这里差 6.6px，同一表单里高低不齐）。
pub(crate) fn field_slot(ui: &mut Ui, skin: &Skin, width: f32, height: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(48.0), height.max(24.0)), Sense::hover());
    field_plate(ui, rect, skin);
    rect
}

fn ftext(
    ui: &mut Ui,
    skin: &Skin,
    label: &str,
    value: &mut String,
    width: f32,
    mono: bool,
    h: f32,
) -> (Rect, bool) {
    let pal = &skin.pal;
    ui.label(WidgetText::from(label).color(pal.text_dim).size(prism::text::CAPTION));
    let font = if mono { FontSel::mono(ui) } else { FontSel::body(ui) };
    let rect = field_slot(ui, skin, width, h);
    let r = ui.put(
        rect,
        egui::TextEdit::singleline(value)
            .desired_width((rect.width() - 24.0).max(20.0))
            .align(egui::Align2::LEFT_CENTER)
            .frame(egui::Frame::NONE)
            .font(font),
    );
    if r.has_focus() {
        input_frame(ui, &r, skin);
    }
    (rect, r.changed())
}

/// 字号与标签一致的复选框。
fn fcheck(ui: &mut Ui, v: &mut bool, text: &str, px: f32) -> bool {
    ui.checkbox(v, WidgetText::from(text).size(px * 0.86)).changed()
}

fn human(bytes: u64) -> String {
    const K: u64 = 1024;
    if bytes < K {
        format!("{bytes} B")
    } else if bytes < K * K {
        format!("{:.1} KB", bytes as f64 / K as f64)
    } else {
        format!("{:.1} MB", bytes as f64 / (K as f64 * K as f64))
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}


/// 从样式表里取 FontId（egui 0.38 没有 TextStyle -> FontId 的 From 实现）。
struct FontSel;
impl FontSel {
    fn body(ui: &Ui) -> egui::FontId {
        ui.style().text_styles[&TextStyle::Body].clone()
    }
    fn small(ui: &Ui) -> egui::FontId {
        ui.style().text_styles.get(&TextStyle::Small).cloned().unwrap_or_else(|| Self::body(ui))
    }
    fn heading(ui: &Ui) -> egui::FontId {
        ui.style().text_styles.get(&TextStyle::Heading).cloned().unwrap_or_else(|| Self::body(ui))
    }
    fn mono(ui: &Ui) -> egui::FontId {
        ui.style().text_styles.get(&TextStyle::Monospace).cloned().unwrap_or_else(|| Self::body(ui))
    }
}

/// 起始页上可点的动作。
#[derive(Clone, Copy, PartialEq)]
enum StartAct {
    None,
    Local,
    Selector,
    Palette,
    Settings,
    Close,
    Quick,
    Open(usize),
}
