//! 界面控件绘制层（prism_ui 设计语言：分层表面 + 玻璃描边 + iOS 度量）。
//!
//! 所有绘制入口都是自由函数，接收 `&Skin`（配色 + 圆角档位 + 图标），
//! 这样在 `egui` 面板闭包里既能借用 `Skin`，又能同时可变借用应用状态。

use egui::{
    Color32, CornerRadius, FontFamily, FontId, Id, Pos2, Rect, Response, Sense, Shadow, Stroke,
    StrokeKind, TextStyle, Ui, Vec2,
};

use crate::prism;
use crate::theme::{mix, with_alpha, ChromeTuning, Palette};

// ---------------------------------------------------------------- 图标

/// 优先使用 Segoe Fluent Icons / MDL2（Win11 原生观感），缺失时退回通用 Unicode 符号。
#[derive(Clone, Copy, Debug)]
pub struct Icons {
    pub fluent: bool,
}

impl Icons {
    pub fn detect(fluent: bool) -> Icons {
        Icons { fluent }
    }

    fn g(&self, fluent: char, fallback: char) -> String {
        if self.fluent {
            fluent.to_string()
        } else {
            fallback.to_string()
        }
    }

    pub fn font(&self, size: f32) -> FontId {
        if self.fluent {
            FontId::new(size, FontFamily::Name("gsstb-icons".into()))
        } else {
            FontId::proportional(size * 0.92)
        }
    }

    /// 当前是深色，按钮显示"太阳"表示可切到浅色。
    pub fn sun(&self) -> String {
        self.g('\u{e706}', '☀')
    }

    /// 当前是浅色，按钮显示"月亮"表示可切到深色。
    pub fn moon(&self) -> String {
        self.g('\u{e708}', '☾')
    }

    /// 标签上的“…”选项按钮。
    pub fn more(&self) -> String {
        self.g('\u{e712}', '…')
    }

    pub fn settings(&self) -> String {
        self.g('\u{e713}', '⚙')
    }
    pub fn add(&self) -> String {
        self.g('\u{e710}', '＋')
    }
    pub fn copy(&self) -> String {
        self.g('\u{e8c8}', '⧉')
    }
    pub fn paste(&self) -> String {
        self.g('\u{e77f}', '⎘')
    }
    pub fn connect(&self) -> String {
        self.g('\u{e768}', '▶')
    }
    pub fn close(&self) -> String {
        self.g('\u{e8bb}', '✕')
    }
    pub fn search(&self) -> String {
        self.g('\u{e721}', '⌕')
    }
    pub fn terminal(&self) -> String {
        self.g('\u{e756}', '❯')
    }
    pub fn disconnect(&self) -> String {
        self.g('\u{e8cd}', '⏻')
    }
    pub fn info(&self) -> String {
        self.g('\u{e946}', 'ⓘ')
    }
    pub fn font_icon(&self) -> String {
        self.g('\u{e8d3}', 'A')
    }
    pub fn palette(&self) -> String {
        self.g('\u{e790}', '◐')
    }
    pub fn folder(&self) -> String {
        self.g('\u{e8b7}', '\u{1f5c}')
    }

    /// 图标名 → 字形。配置里存的是名字（Tabby 存 FontAwesome class），渲染时查这份表。
    pub fn by_name(&self, name: &str) -> Option<String> {
        let out = match name {
            "folder" => self.folder(),
            "terminal" => self.terminal(),
            "connect" | "server" => self.connect(),
            "disconnect" => self.disconnect(),
            "settings" => self.settings(),
            "search" => self.search(),
            "info" => self.info(),
            "palette" => self.palette(),
            "font" => self.font_icon(),
            "sidebar" => self.sidebar(),
            "add" => self.add(),
            "copy" => self.copy(),
            "paste" => self.paste(),
            "close" => self.close(),
            "more" => self.more(),
            "sun" => self.sun(),
            "moon" => self.moon(),
            _ => return None,
        };
        Some(out)
    }

    /// 图标浏览器（Tabby 的 Browse icons，这里是内置图标集里全部可选值）。
    pub fn gallery(&self) -> Vec<(&'static str, String)> {
        [
            "folder", "terminal", "connect", "disconnect", "server", "settings", "search", "info",
            "palette", "font", "sidebar", "add", "copy", "paste", "close", "more", "sun", "moon",
        ]
        .iter()
        .map(|n| (*n, self.by_name(n).unwrap_or_default()))
        .collect()
    }

    pub fn sidebar(&self) -> String {
        self.g('\u{e700}', '▦')
    }

    pub fn minimize(&self) -> String {
        self.g('\u{e921}', '–')
    }

    pub fn maximize(&self) -> String {
        self.g('\u{e922}', '□')
    }

    pub fn restore(&self) -> String {
        self.g('\u{e923}', '❐')
    }
}

// ---------------------------------------------------------------- 皮肤

/// 一帧内需要的全部样式数据（可廉价克隆，避免借用冲突）。
#[derive(Clone)]
pub struct Skin {
    pub pal: Palette,
    pub t: ChromeTuning,
    pub icons: Icons,
}

impl Skin {
    pub fn new(pal: Palette, t: ChromeTuning, icons: Icons) -> Skin {
        Skin { pal, t, icons }
    }

    /// 状态动画（hover / pressed / selected / focus 的淡入淡出）。
    /// 设置里的「控件动画」关掉后直接返回目标值：之前这个开关是纯摆设，
    /// 全代码里没有任何地方读它，20 处动画一律照跑。
    pub fn anim(&self, ctx: &egui::Context, id: egui::Id, target: f32, dt: f32) -> f32 {
        if self.t.animation {
            ctx.animate_value_with_time(id, target, dt)
        } else {
            target
        }
    }

    /// 用户设定的圆角档位，收敛到 prism 的刻度上。
    fn tier(&self) -> f32 {
        self.t.corner.clamp(0.0, 28.0)
    }

    // 圆角一律 `.round()`：float→u8 的截断会让 25.6 / 33.6 各差 1px，正好错过刻度的设计意图。
    pub fn radius(&self) -> CornerRadius {
        CornerRadius::same(self.tier().clamp(0.0, 24.0).round() as u8)
    }

    pub fn radius_at(&self, scale: f32) -> CornerRadius {
        CornerRadius::same((self.tier() * scale).clamp(1.0, 24.0).round() as u8)
    }

    /// 面板层：分组卡片用的圆角。
    pub fn r_group(&self) -> CornerRadius {
        CornerRadius::same((self.tier() * 1.6).clamp(6.0, 26.0).round() as u8)
    }

    /// 模态弹窗比抽屉更圆（prism 的 `AppCorner.alert`）。
    pub fn r_alert(&self) -> CornerRadius {
        CornerRadius::same((self.tier() * 2.1).clamp(8.0, 34.0).round() as u8)
    }

    /// 输入框（prism 的 `AppShape.input` = md）。
    pub fn r_field(&self) -> CornerRadius {
        CornerRadius::same(self.tier().clamp(4.0, 16.0).round() as u8)
    }

    /// 列表行高亮胶囊。
    pub fn r_row(&self) -> CornerRadius {
        CornerRadius::same((self.tier() * 0.6).clamp(4.0, 12.0).round() as u8)
    }

    /// 全圆角：按钮、分段控件、搜索框、标签都用它。
    /// epaint 会把半径夹到短边的一半，所以给一个大常量即可。
    pub fn r_pill(&self) -> CornerRadius {
        CornerRadius::same(120)
    }

    /// 按当前档位取一块玻璃配方；关掉玻璃时退回同级实色（仍保留描边与投影，只是不染色）。
    fn glass_of(&self, which: GlassKind) -> prism::Glass {
        let pal = &self.pal;
        if self.t.glass {
            match which {
                GlassKind::Card => pal.glass_card,
                GlassKind::Pill => pal.glass_pill,
                GlassKind::Menu => pal.glass_menu,
                GlassKind::Alert => pal.glass_alert,
                GlassKind::Banner => pal.glass_banner,
            }
        } else {
            let mut g = match which {
                GlassKind::Card => pal.glass_card,
                GlassKind::Pill => pal.glass_pill,
                GlassKind::Menu => pal.glass_menu,
                GlassKind::Alert => pal.glass_alert,
                GlassKind::Banner => pal.glass_banner,
            };
            let solid = match which {
                GlassKind::Card => pal.surface,
                GlassKind::Pill | GlassKind::Banner => pal.surface_raised,
                GlassKind::Menu | GlassKind::Alert => pal.surface_solid,
            };
            g.tint = solid;
            g
        }
    }

    pub fn glass_card(&self) -> prism::Glass {
        self.glass_of(GlassKind::Card)
    }
    pub fn glass_pill(&self) -> prism::Glass {
        self.glass_of(GlassKind::Pill)
    }
    pub fn glass_menu(&self) -> prism::Glass {
        self.glass_of(GlassKind::Menu)
    }
    pub fn glass_alert(&self) -> prism::Glass {
        self.glass_of(GlassKind::Alert)
    }
    pub fn glass_banner(&self) -> prism::Glass {
        self.glass_of(GlassKind::Banner)
    }

    /// 当前 UI 字号（点）：布局要按它算高度，别写死 30/38 这种常量。
    pub fn ui_px(&self, ui: &Ui) -> f32 {
        self.button_font(ui).size
    }

    pub fn button_font(&self, ui: &Ui) -> FontId {
        ui.style()
            .text_styles
            .get(&TextStyle::Button)
            .cloned()
            .unwrap_or_else(|| FontId::proportional(13.5))
    }
}

#[derive(Clone, Copy)]
enum GlassKind {
    Card,
    Pill,
    Menu,
    Alert,
    Banner,
}

/// 胶囊输入框的统一高度。侧栏搜索、快速连接、起始页快速连接共用同一个函数，
/// 否则三处各写一套公式，视觉上就是「上面的框比下面的小一圈」。
pub fn field_h(px: f32) -> f32 {
    (px * 1.62 + 14.0).clamp(34.0, 56.0)
}

/// `field_frame` 的上下内边距之和（`Margin::symmetric(12, 8)`）。

/// 胶囊输入框的统一外观（底色 / 描边 / 圆角 / 内边距）。
///
/// 注意：egui 0.38 的 `TextEdit` 一旦设了 `frame`，`margin()` 就会被忽略，
/// 内边距必须写进 `Frame::inner_margin`。
pub fn pill_frame(s: &Skin) -> egui::Frame {
    let g = s.glass_pill();
    egui::Frame::new()
        .fill(g.tint)
        .stroke(Stroke::new(prism::m::HAIRLINE, with_alpha(g.edge, g.edge_a.max(0.18))))
        .corner_radius(s.r_pill())
        .inner_margin(egui::Margin::symmetric(16, 8))
}

/// 表单输入框的统一外观：prism 的 `AppShape.input` 用 md 圆角而不是胶囊，
/// 因为一列字段上下挨着时，胶囊的半圆端会让行间看起来参差不齐。
pub fn field_frame(s: &Skin) -> egui::Frame {
    let g = s.glass_pill();
    egui::Frame::new()
        .fill(g.tint)
        .stroke(Stroke::new(prism::m::HAIRLINE, with_alpha(g.edge, g.edge_a.max(0.18))))
        .corner_radius(s.r_field())
        .inner_margin(egui::Margin::symmetric(12, 8))
}

/// 画一块玻璃/实色面板：宽柔投影 → 染色 → 受光描边。
///
/// 描边按 `_shineBands` 的“光从上方来”衰减：顶边最亮、两侧次之、底边最暗，
/// 再叠一条更细的内圈高光，这是 iOS 玻璃最显眼的特征。
pub fn plate(ui: &Ui, rect: Rect, radius: CornerRadius, g: &prism::Glass, elevate: bool) {
    let p = ui.painter();
    if elevate {
        p.add(Shadow {
            offset: [0, g.shadow_dy],
            blur: g.shadow_blur,
            spread: 0,
            color: g.shadow,
        }
        .as_shape(rect, radius));
        if g.shadow_second_blur > 0 {
            p.add(Shadow {
                offset: [0, 1],
                blur: g.shadow_second_blur,
                spread: 0,
                color: g.shadow_second,
            }
            .as_shape(rect, radius));
        }
    }
    p.rect_filled(rect, radius, g.tint);
    let hl = g.hairline.max(prism::m::HAIRLINE);
    if g.edge_a > 0.001 {
        p.rect_stroke(rect, radius, Stroke::new(hl, with_alpha(g.edge, g.edge_a)), StrokeKind::Middle);
    }
    if g.hairline > 0.001 {
        p.rect_stroke(
            rect.shrink(1.0),
            radius,
            Stroke::new(0.7, with_alpha(g.rim, g.hairline)),
            StrokeKind::Middle,
        );
    }
    // 顶/底边：只在直边段上画，圆角处留给外圈描边。
    // epaint 会把半径夹到短边的一半，高光必须按夹取后的实际圆角让位，
    // 否则胶囊按钮的顶光会被算得过短。
    let eff = (radius.nw as f32).min(rect.width().min(rect.height()) * 0.5);
    let inset = eff.min(rect.width() * 0.35).max(0.0);
    let y_top = rect.top() + hl * 0.5;
    let y_bot = rect.bottom() - hl * 0.5;
    if g.rim_top > g.rim_side && rect.width() > inset * 2.0 + 2.0 {
        p.hline(rect.left() + inset..=rect.right() - inset, y_top, Stroke::new(hl, with_alpha(g.rim, g.rim_top)));
        // 第二圈高光，模拟 shine band 的 depth 1/3 档
        if rect.height() > inset + 6.0 {
            p.hline(
                rect.left() + inset * 1.6..=rect.right() - inset * 1.6,
                y_top + 1.6,
                Stroke::new(1.0, with_alpha(g.rim, g.rim_top * 0.28)),
            );
        }
    }
    if g.rim_bottom > 0.001 && rect.width() > inset * 2.0 + 2.0 {
        p.hline(rect.left() + inset..=rect.right() - inset, y_bot, Stroke::new(hl, with_alpha(g.rim, g.rim_bottom)));
    }
}

/// prism 的焦点环：2px 主色，离控件边缘留 1px 空隙，靠 `t` 做淡入淡出。
/// 所有可聚焦控件共用，避免只有按钮有键盘反馈。
pub fn focus_ring(p: &egui::Painter, rect: Rect, radius: CornerRadius, s: &Skin, t: f32) {
    if t <= 0.01 {
        return;
    }
    let gap = prism::m::FOCUS_RING_GAP;
    p.rect_stroke(
        rect.expand(gap + prism::m::FOCUS_RING * 0.5),
        radius.grow(2),
        Stroke::new(prism::m::FOCUS_RING, mix(s.pal.focused, s.pal.accent, 0.85 * t)),
        StrokeKind::Middle,
    );
}

// -------------------------------------------------------------- 背景层

/// 窗口底色：页面层，带一点强调色的染色（prism 的 tinted 风格会更明显）。
pub fn backdrop(ui: &Ui, rect: Rect, s: &Skin) {
    ui.painter().rect_filled(rect, CornerRadius::ZERO, s.pal.window);
}

/// 一块面板：玻璃染色 + 受光描边，`elevate` 时加 iOS 式宽柔投影。
pub fn panel(ui: &Ui, rect: Rect, s: &Skin, elevate: bool) {
    panel_in(ui, rect, s, s.radius(), elevate);
}

/// 同 `panel`，但由调用方指定圆角（侧栏用分组卡的圆角，弹窗用更圆的）。
pub fn panel_in(ui: &Ui, rect: Rect, s: &Skin, radius: CornerRadius, elevate: bool) {
    plate(ui, rect, radius, &s.glass_card(), elevate);
}

/// 模态对话框等需要与背景明确分层的表面。
pub fn panel_opaque(ui: &Ui, rect: Rect, s: &Skin) {
    plate(ui, rect, s.r_alert(), &s.glass_alert(), true);
}

/// 上下文菜单与命令面板：比弹窗更“厚”的一层玻璃，圆角收一档。
pub fn menu_panel(ui: &Ui, rect: Rect, s: &Skin) {
    plate(ui, rect, s.r_group(), &s.glass_menu(), true);
}

/// 工具条（标签栏、状态栏、侧栏）站的“外壳”层。
pub fn chrome_bar(ui: &Ui, rect: Rect, s: &Skin) {
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, s.pal.chrome_bar);
}

// ------------------------------------------------------------ 按钮

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonVariant {
    Accent,
    Standard,
    Ghost,
    Danger,
}

#[derive(Clone)]
pub struct UiButton {
    pub variant: ButtonVariant,
    pub min_width: f32,
    /// 硬宽度：设置后按钮绝不宽到此值，文字放不下就截断（防止把整行撑出容器）。
    pub max_width: Option<f32>,
    pub height: f32,
    pub icon: Option<String>,
    pub enabled: bool,
    pub fill: Option<Color32>,
}

impl UiButton {
    pub fn new() -> Self {
        Self { variant: ButtonVariant::Standard, min_width: 0.0, max_width: None, height: 30.0, icon: None, enabled: true, fill: None }
    }
    pub fn variant(mut self, v: ButtonVariant) -> Self {
        self.variant = v;
        self
    }
    pub fn accent(mut self) -> Self {
        self.variant = ButtonVariant::Accent;
        self
    }
    pub fn ghost(mut self) -> Self {
        self.variant = ButtonVariant::Ghost;
        self
    }
    pub fn danger(mut self) -> Self {
        self.variant = ButtonVariant::Danger;
        self
    }
    pub fn icon(mut self, glyph: impl Into<String>) -> Self {
        self.icon = Some(glyph.into());
        self
    }
    /// 只保证最小宽度（内容更宽时会变宽）——布局要严格对齐时别用它，用 exact_width。
    pub fn width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }
    /// 严格等宽：内容放不下时截断文字，绝不撑破所在行/面板。
    /// 自定义行高（默认 30，列表行内的紧凑按钮用 24）。
    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }
    pub fn exact_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self.max_width = Some(w);
        self
    }
}

impl Default for UiButton {
    fn default() -> Self {
        Self::new()
    }
}

pub fn button(ui: &mut Ui, text: &str, opts: &UiButton, s: &Skin) -> Response {
    let pal = &s.pal;
    let font = s.button_font(ui);
    let fg_preview = match opts.variant {
        ButtonVariant::Accent => pal.on_accent,
        ButtonVariant::Danger => pal.scheme.on_error,
        _ => pal.text,
    };
    let icon_w = if opts.icon.is_some() { 17.0 } else { 0.0 };
    let pad_h = if opts.icon.is_some() { 12.0 } else { 16.0 };
    let mut label = text.to_string();
    let mut galley = ui.painter().layout_no_wrap(label.clone(), font.clone(), fg_preview);
    if let Some(max_w) = opts.max_width {
        // 放不下就逐步截断，保证 size.x <= max_w。
        // 注意不能靠「删一个字符再补省略号」后的字符串长度收敛：那样字符数恒定，
        // 循环条件永远为真，会直接把进程挂死。这里对原始字符数组单独递减。
        let budget = (max_w - icon_w - pad_h * 2.0).max(8.0);
        let full: Vec<char> = label.chars().collect();
        let mut n = full.len();
        while n > 1 && galley.size().x > budget {
            n -= 1;
            let cut: String = full[..n].iter().collect();
            label = format!("{cut}…");
            galley = ui.painter().layout_no_wrap(label.clone(), font.clone(), fg_preview);
        }
    }
    let natural = galley.size().x + icon_w + pad_h * 2.0;
    let mut size = Vec2::new(natural.max(opts.min_width), opts.height);
    if let Some(max_w) = opts.max_width {
        size.x = size.x.min(max_w);
    }
    let id = ui.scope_id().with(("btn", text, opts.variant as u8, opts.min_width as i32));
    let sense = if opts.enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    let hover = s.anim(ui.ctx(), id.with("h"), if resp.hovered() && opts.enabled { 1.0 } else { 0.0 }, 0.16);
    let press = s.anim(ui.ctx(), id.with("p"), if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }, 0.10);
    let focus = s.anim(ui.ctx(), id.with("f"), if resp.has_focus() { 1.0 } else { 0.0 }, 0.15);

    // iOS 的按压是整体缩一点，不位移。
    let r = rect.shrink(1.2 * press);
    let radius = s.r_pill();
    let p = ui.painter();

    match opts.variant {
        ButtonVariant::Accent => {
            let base = opts.fill.unwrap_or(pal.accent);
            let fill = mix(base, Color32::BLACK, 0.06 * hover + 0.14 * press);
            if hover > 0.01 || press > 0.01 {
                let lift = (0.35 * hover).max(0.18 * press);
                p.add(
                    Shadow { offset: [0, 4], blur: 16, spread: 0, color: with_alpha(pal.accent, 0.34 * lift) }
                        .as_shape(r, radius),
                );
            } else {
                p.add(
                    Shadow { offset: [0, 2], blur: 8, spread: 0, color: with_alpha(pal.shadow, 0.16) }
                        .as_shape(r, radius),
                );
            }
            p.rect_filled(r, radius, if opts.enabled { fill } else { with_alpha(fill, 0.45) });
            // 顶部高光：实心按钮也带一条玻璃质感的上缘
            p.rect_stroke(r, radius, Stroke::new(0.7, with_alpha(Color32::WHITE, 0.10 + 0.10 * hover)), StrokeKind::Inside);
        }
        ButtonVariant::Standard => {
            let g = s.glass_pill();
            plate(ui, r, radius, &g, false);
            p.rect_filled(r, radius, with_alpha(pal.text, prism::state::HOVER * hover + prism::state::PRESSED * press));
        }
        ButtonVariant::Ghost => {
            p.rect_filled(r, radius, with_alpha(pal.text, prism::state::HOVER * hover + prism::state::PRESSED * press));
        }
        ButtonVariant::Danger => {
            // iOS 弹窗里的破坏性动作是 systemRed 实色 + 白字。
            // 之前是「淡红底 + 红字」，浅色下对比度只有 2.2:1，越 hover 越糊。
            let base = opts.fill.unwrap_or(pal.destructive);
            let fill = mix(base, Color32::BLACK, 0.05 * hover + 0.14 * press);
            p.add(
                Shadow { offset: [0, 2], blur: 8, spread: 0, color: with_alpha(pal.shadow, 0.16) }
                    .as_shape(r, radius),
            );
            p.rect_filled(r, radius, if opts.enabled { fill } else { with_alpha(fill, 0.45) });
            p.rect_stroke(r, radius, Stroke::new(0.7, with_alpha(Color32::WHITE, 0.12 + 0.10 * hover)), StrokeKind::Inside);
        }
    }

    focus_ring(p, r, radius, s, focus);

    let fg = match opts.variant {
        ButtonVariant::Accent => pal.on_accent,
        ButtonVariant::Danger => Color32::WHITE,
        _ => mix(pal.text, pal.text_strong, hover * 0.6),
    };
    let color = if opts.enabled { fg } else { with_alpha(fg, prism::state::DISABLED) };
    let mut x = r.center().x - (galley.size().x + icon_w) / 2.0;
    if let Some(glyph) = &opts.icon {
        let ig = p.layout_no_wrap(glyph.clone(), s.icons.font(r.height() * 0.56), color);
        // 图标与文字按各自的基线居中，否则 MDL2 的 ascent 与正文不同源会高出 1–2px
        let gy = r.center().y - ig.size().y / 2.0;
        p.galley(Pos2::new(x + (icon_w - ig.size().x).max(0.0) / 2.0, gy), ig, color);
        x += icon_w;
    }
    p.galley(Pos2::new(x, r.center().y - galley.size().y / 2.0), galley, color);
    resp
}

/// 标题栏里的整格高按钮（最小化 / 最大化 / 关闭，以及与它们并排的工具键）。
///
/// 走 Windows 11 的观感而不是复用 `icon_button`：整格高、无圆角胶囊底、
/// 悬停只加一层很淡的灰，关闭键悬停变红且字形转白——用户对这三个键的位置和
/// 反馈是有肌肉记忆的，做成 iOS 圆钮会显得陌生。
/// 标题栏里的整格高按钮。`Tool` 与窗口键同尺寸同反馈，但不带关闭键的红色。
pub enum WinButton {
    Minimize,
    Maximize,
    Close,
    Tool,
}

/// `height` 必须由调用方给出整条标题栏的高度：嵌套 `horizontal` 里
/// `ui.available_height()` 会退化成 0，靠兜底值会让按钮贴着栏顶往下挂。
pub fn win_button(ui: &mut Ui, id: Id, glyph: &str, kind: WinButton, height: f32, s: &Skin) -> Response {
    let pal = &s.pal;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, height.max(30.0)), Sense::click());
    let hover = s.anim(ui.ctx(), id.with("h"), if resp.hovered() { 1.0 } else { 0.0 }, 0.12);
    let press = s.anim(ui.ctx(), id.with("p"), if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }, 0.08);
    let p = ui.painter();
    let close = matches!(kind, WinButton::Close);
    if close {
        if hover > 0.01 {
            p.rect_filled(rect, CornerRadius::ZERO, mix(Color32::TRANSPARENT, rgb_win_red(), hover));
        }
    } else {
        let a = prism::state::HOVER * hover + prism::state::PRESSED * press;
        if a > 0.002 {
            p.rect_filled(rect, CornerRadius::ZERO, with_alpha(pal.text, a));
        }
    }
    let fg = if close && hover > 0.5 { Color32::WHITE } else { pal.text_dim };
    let g = p.layout_no_wrap(glyph.to_string(), s.icons.font(13.0), fg);
    p.galley(Pos2::new(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0), g, fg);
    resp
}

/// Win11 的关闭键红。
fn rgb_win_red() -> Color32 {
    Color32::from_rgb(0xc4, 0x2b, 0x1c)
}

/// 方形图标按钮：圆形命中区 + 状态层。
pub fn icon_button(ui: &mut Ui, id_salt: &str, glyph: &str, size: f32, s: &Skin) -> Response {
    let pal = &s.pal;
    let id = ui.scope_id().with(("iconbtn", id_salt));
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hover = s.anim(ui.ctx(), id, if resp.hovered() { 1.0 } else { 0.0 }, 0.14);
    let press = s.anim(ui.ctx(), id.with("p"), if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }, 0.1);
    let p = ui.painter();
    let r = rect.shrink(1.0 + 1.5 * press);
    let a = prism::state::HOVER * hover + prism::state::PRESSED * press;
    if a > 0.002 {
        p.rect_filled(r, s.r_pill(), with_alpha(pal.text, a));
    }
    let color = mix(pal.text_dim, pal.text_strong, hover.max(press));
    let g = p.layout_no_wrap(glyph.to_string(), s.icons.font(size * 0.46), color);
    p.galley(Pos2::new(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0), g, color);
    let focus = s.anim(ui.ctx(), id.with("f"), if resp.has_focus() { 1.0 } else { 0.0 }, 0.15);
    focus_ring(p, rect, s.r_pill(), s, focus);
    resp
}

/// 侧栏导航项 = prism_ui 的 `ListRow`：44 的最小行高、30 的徽标牌、
/// 徽牌到标题 12 的间距、onSurface 状态层，选中时再叠一条 3px 的强调轨。
///
/// `reserve` 是同行右侧还要放按钮时预留给它们的宽度。`ui.horizontal` 不换行，
/// 若这里照旧吃掉 `available_width()`，后面的按钮会被整排推到面板外。
#[allow(clippy::too_many_arguments)]
pub fn nav_item(
    ui: &mut Ui,
    id: Id,
    icon: &str,
    title: &str,
    subtitle: Option<&str>,
    selected: bool,
    trailing: Option<&str>,
    accent: Option<Color32>,
    reserve: f32,
    s: &Skin,
) -> Response {
    let pal = &s.pal;
    let px = s.ui_px(ui);
    // 徽牌固定走规格值（30），只随字号轻微放大；行高下界不得低于 iOS 的 44 命中区。
    let badge = (px * 1.7).clamp(prism::m::BADGE, prism::m::BADGE * 1.5);
    let floor = badge.max(prism::m::ROW_MIN_H);
    let height = if subtitle.is_some() {
        (px * 2.4 + 16.0).clamp(floor + 12.0, (badge + 30.0).max(78.0))
    } else {
        (px * 1.5 + 16.0).clamp(floor, floor.max(56.0))
    };
    let width = (ui.available_width() - reserve).max(60.0);
    let (rect, resp) = ui.allocate_at_least(Vec2::new(width, height), Sense::click());
    let hover = s.anim(ui.ctx(), id.with("h"), if resp.hovered() && !selected { 1.0 } else { 0.0 }, 0.15);
    let sel = s.anim(ui.ctx(), id.with("s"), if selected { 1.0 } else { 0.0 }, 0.22);
    let press = s.anim(ui.ctx(), id.with("p"), if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }, 0.1);
    let focus = s.anim(ui.ctx(), id.with("f"), if resp.has_focus() { 1.0 } else { 0.0 }, 0.15);
    let p = ui.painter();
    let radius = s.r_row();

    let a = prism::state::HOVER * hover + prism::state::SELECTED * sel + prism::state::PRESSED * press;
    if a > 0.002 {
        p.rect_filled(rect, radius, with_alpha(pal.text, a));
    }

    let plate = match accent {
        Some(seed) => pal.scheme.plate_for_seed(seed),
        None => pal.scheme.plate(prism::PlateTone::Settings),
    };
    let text_x = rect.left() + prism::m::LEADING_COMPACT;
    let mut title_x = text_x;
    if !icon.is_empty() {
        let box_side = badge * (1.0 - 0.14 * sel);
        let plate_rect = Rect::from_center_size(
            Pos2::new(text_x + box_side / 2.0, rect.center().y),
            Vec2::splat(box_side),
        );
        let pr = CornerRadius::same((box_side * 0.28).round() as u8);
        p.rect_filled(plate_rect, pr, plate.fill);
        // 牌面顶部一条高光，和面板玻璃同一套语言
        p.rect_stroke(
            plate_rect,
            pr,
            Stroke::new(prism::m::HAIRLINE, with_alpha(Color32::WHITE, if pal.dark { 0.16 } else { 0.4 })),
            StrokeKind::Inside,
        );
        let ig = p.layout_no_wrap(icon.to_string(), s.icons.font(box_side * 0.667), plate.ink);
        p.galley(Pos2::new(plate_rect.center().x - ig.size().x / 2.0, plate_rect.center().y - ig.size().y / 2.0), ig, plate.ink);
        title_x = plate_rect.right() + prism::m::BADGE_TITLE_GAP;
    }
    // 导航列宽度固定，字号再大也只能截断，不能溢出到内容区
    let trailing_w = if trailing.is_some() { 44.0 } else { 10.0 };
    let text_room = rect.right() - title_x - trailing_w;
    let title_color = mix(pal.text_dim, pal.text_strong, sel.max(hover * 0.7));
    let sub_color = mix(pal.text_faint, pal.text_dim, sel);
    if let Some(sub) = subtitle {
        let tg = fit_text(ui, title, FontId::proportional(px), title_color, text_room);
        let sg = fit_text(ui, sub, FontId::proportional(px * 0.82), sub_color, text_room);
        // 行距按实测行高算，写死 px*1.12 在 CJK 下比行高还小，两行会互相压字
        let th = tg.size().y;
        let block = th + sg.size().y + 2.0;
        let top = rect.center().y - block / 2.0;
        p.galley(Pos2::new(title_x, top), tg, title_color);
        p.galley(Pos2::new(title_x, top + th + 2.0), sg, sub_color);
    } else {
        let tg = fit_text(ui, title, FontId::proportional(px), title_color, text_room);
        p.galley(Pos2::new(title_x, rect.center().y - tg.size().y / 2.0), tg, title_color);
    }
    if let Some(tr) = trailing {
        let rg = p.layout_no_wrap(tr.to_string(), FontId::proportional(px * 0.86), sub_color);
        p.galley(Pos2::new(rect.right() - 14.0 - rg.size().x, rect.center().y - rg.size().y / 2.0), rg, sub_color);
    }
    if sel > 0.01 {
        // 选中轨恒用强调色：accent 形参带的是会话状态色，用它会让「未连接的选中行」
        // 显出一条灰轨，和“选中”这个语义脱节。
        let h = rect.height() * 0.46 * sel;
        let bar = Rect::from_min_size(Pos2::new(rect.left() + 3.0, rect.center().y - h / 2.0), Vec2::new(3.0, h));
        p.rect_filled(bar, CornerRadius::same(2), pal.accent);
    }
    focus_ring(p, rect, radius, s, focus);
    resp
}

/// 分段选择控件 = prism_ui 的 `SegmentedControl`：内凹轨道 + 凸起的“镜片”滑块，
/// 两端都是胶囊，滑块用阴影而不是描边把自己从轨道里抬出来。
pub fn segmented(ui: &mut Ui, id: Id, labels: &[&str], selected: usize, s: &Skin) -> Option<usize> {
    let pal = &s.pal;
    let px = s.ui_px(ui);
    let h = (px * 1.5 + 10.0).clamp(prism::m::VIEW_SWITCHER_H * 0.62, prism::m::VIEW_SWITCHER_H);
    let pad = 2.5;
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| ui.painter().layout_no_wrap(l.to_string(), FontId::proportional(px * 0.9), pal.text).size().x + px * 1.4)
        .collect();
    let total: f32 = widths.iter().sum::<f32>();
    let (rect, _) = ui.allocate_at_least(Vec2::new(total + pad * 2.0, h), Sense::hover());
    let p = ui.painter();
    let track = rect;
    p.rect_filled(track, s.r_pill(), pal.window);
    p.rect_stroke(track, s.r_pill(), Stroke::new(prism::m::HAIRLINE, pal.border), StrokeKind::Inside);
    let mut out = None;
    let mut x = track.left() + pad;
    for (i, (label, w)) in labels.iter().zip(widths).enumerate() {
        let r = Rect::from_min_size(Pos2::new(x, track.top() + pad), Vec2::new(w, h - pad * 2.0));
        x += w;
        let resp = ui.interact(r, id.with(i), Sense::click());
        let active = i == selected;
        let t = s.anim(ui.ctx(), id.with(("seg", i)), if active { 1.0 } else { 0.0 }, 0.18);
        let hover = s.anim(ui.ctx(), id.with(("hov", i)), if resp.hovered() && !active { 1.0 } else { 0.0 }, 0.14);
        if t > 0.01 {
            p.add(
                Shadow { offset: [0, 1], blur: 5, spread: 0, color: with_alpha(pal.shadow, 0.22 * t) }
                    .as_shape(r, s.r_pill()),
            );
        }
        let knob = mix(pal.surface_solid, pal.accent, 0.10);
        p.rect_filled(r, s.r_pill(), mix(with_alpha(pal.text, prism::state::HOVER * hover), knob, t));
        let fg = mix(pal.text_dim, pal.text_strong, t.max(hover * 0.6));
        let g = p.layout_no_wrap(label.to_string(), FontId::proportional(px * 0.9), fg);
        p.galley(Pos2::new(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, fg);
        if resp.clicked() {
            out = Some(i);
        }
    }
    out
}

/// 标签页项。
/// 标签行里的按钮命中结果。
#[derive(Clone, Copy, Debug, Default)]
pub struct TabHit {
    pub close: bool,
    pub options: bool,
}

/// 一个标签：状态点 + 序号 + 标题 + 选项按钮 + 关闭按钮，底部色条来自会话颜色（Tabby 的 tabHeader）。
#[allow(clippy::too_many_arguments)]
pub fn tab_item(
    ui: &mut Ui,
    id: Id,
    title: &str,
    dot: Color32,
    selected: bool,
    closable: bool,
    show_options: bool,
    index: Option<usize>,
    color: Option<Color32>,
    // OSC 9;4 进度（0 无、1 正常、2 错误、3 暂停、5 不确定）
    progress: u8,
    max_width: f32,
    s: &Skin,
) -> (Response, TabHit) {
    let pal = &s.pal;
    // 字号与行高都跟着 UI 字号走，否则界面字号拉到 22 时标签里的字会被 30px 硬框挤出去。
    let px = s.ui_px(ui);
    let h = (px * 1.5 + 8.0).clamp(28.0, 40.0);
    let btn = (h - 6.0).clamp(20.0, 30.0);
    let close_w = if closable { btn } else { 0.0 };
    let opt_w = if show_options { btn } else { 0.0 };
    let lead = if index.is_some() { 46.0 } else { 28.0 };
    let title_font = FontId::proportional(px * 0.92);
    let g = ui.painter().layout_no_wrap(title.to_string(), title_font.clone(), pal.text);
    let w = (g.size().x + lead + close_w + opt_w + 8.0).min(max_width);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
    let hover = s.anim(ui.ctx(), id.with("h"), if resp.hovered() && !selected { 1.0 } else { 0.0 }, 0.15);
    let sel = s.anim(ui.ctx(), id.with("s"), if selected { 1.0 } else { 0.0 }, 0.2);
    let focus = s.anim(ui.ctx(), id.with("f"), if resp.has_focus() { 1.0 } else { 0.0 }, 0.15);
    let p = ui.painter();
    let r = rect.shrink(2.0);
    // 未选中的标签同样要被胶囊框包裹：一层很淡的底 + 发丝描边。
    // 之前只有选中的那一个有形状，其余是裸文字，标签栏看着像没排版。
    // 描边随 sel 动画淡出，选中态由下面的强调色容器接管。
    let idle = 1.0 - sel;
    if idle > 0.01 {
        p.rect_filled(r, s.r_pill(), with_alpha(pal.text, 0.045 * idle));
        p.rect_stroke(
            r,
            s.r_pill(),
            Stroke::new(prism::m::HAIRLINE, with_alpha(pal.border, 0.9 * idle)),
            StrokeKind::Inside,
        );
    }
    // 选中标签是一块浮起来的玻璃胶囊，未选中只有状态层。
    let mut tab_fg = pal.text_dim;
    if sel > 0.01 {
        let g = s.glass_pill();
        p.add(
            Shadow { offset: [0, 2], blur: 10, spread: 0, color: with_alpha(pal.shadow, 0.22 * sel) }
                .as_shape(r, s.r_pill()),
        );
        // 选中态以强调色容器为主，只掺少量玻璃染色，否则浅色下会被近白的 tint 冲成灰色。
        let plate = mix(g.tint, pal.accent_container, 0.78);
        p.rect_filled(r, s.r_pill(), with_alpha(plate, sel.min(1.0)));
        p.rect_stroke(
            r,
            s.r_pill(),
            Stroke::new(prism::m::HAIRLINE, with_alpha(g.edge, g.edge_a.max(0.2) * sel)),
            StrokeKind::Inside,
        );
        tab_fg = mix(pal.text_strong, pal.on_accent_container, sel * 0.7);
    }
    if hover > 0.01 {
        p.rect_filled(r, s.r_pill(), with_alpha(pal.text, prism::state::HOVER * hover));
    }
    focus_ring(p, r, s.r_pill(), s, focus);
    if sel > 0.01 {
        // 参考实现的选中标签：强调色染底 + 左侧一条竖向强调轨，文字取强调色系。
        // 之前是底部居中一小段横轨，视觉上和标签内容脱节。
        let bar_h = r.height() - 12.0;
        let bar = Rect::from_min_size(
            Pos2::new(r.left() + 5.0, r.center().y - bar_h / 2.0),
            Vec2::new(3.0, bar_h),
        );
        p.rect_filled(bar, CornerRadius::same(2), pal.accent);
    }
    // Tabby 的 .progressbar：顶部 3px，不确定状态用动画滚动条
    if progress != 0 {
        let track = Rect::from_min_size(Pos2::new(r.left() + 2.0, r.top()), Vec2::new(r.width() - 4.0, 3.0));
        let tint = match progress {
            2 => pal.err,
            3 => pal.warn,
            _ => pal.accent,
        };
        p.rect_filled(track, CornerRadius::same(2), with_alpha(tint, 0.25));
        if progress == 5 {
            let t = ((ui.input(|i| i.time) * 0.8).fract()) as f32;
            let w = track.width() * 0.3;
            let x = track.left() + (track.width() - w) * t;
            p.rect_filled(Rect::from_min_size(Pos2::new(x, track.top()), Vec2::new(w, 3.0)), CornerRadius::same(2), tint);
        } else {
            p.rect_filled(track, CornerRadius::same(2), tint);
        }
    }
    // 会话颜色色条（Tabby: .colorbar，3px 贴在底部）
    if let Some(c) = color {
        let cb = Rect::from_min_size(Pos2::new(r.left() + 2.0, r.bottom() - 3.0), Vec2::new(r.width() - 4.0, 3.0));
        p.rect_filled(cb, CornerRadius::same(2), c);
    }
    p.circle_filled(Pos2::new(r.left() + 15.0, r.center().y), 3.6, dot);
    let fg = mix(tab_fg, pal.text_strong, hover * 0.6);
    let mut x = r.left() + 24.0;
    if let Some(i) = index {
        let num = p.layout_no_wrap(format!("{i}"), FontId::proportional(px * 0.78), mix(pal.text_faint, pal.text_dim, sel.max(hover)));
        let (nw, nh) = (num.size().x, num.size().y);
        let fg = mix(pal.text_faint, pal.text_dim, sel.max(hover));
        p.galley(Pos2::new(x, r.center().y - nh / 2.0), num, fg);
        x += nw + 6.0;
    }
    let g2 = p.layout_no_wrap(title.to_string(), title_font.clone(), fg);
    let clipped = truncate(ui, g2, r.right() - x - close_w - opt_w - 6.0, title_font.clone(), fg);
    p.galley(Pos2::new(x, r.center().y - clipped.size().y / 2.0), clipped, fg);

    let mut hit = TabHit::default();
    if show_options {
        // 命中区撑满行高：原来只有 20×20 且与关闭按钮相隔 2px，小手指很容易点错。
        let or = Rect::from_min_size(Pos2::new(r.right() - btn - close_w, r.top()), Vec2::new(btn, r.height()));
        let oresp = ui.interact(or, id.with("options"), Sense::click());
        let oh = s.anim(ui.ctx(), id.with("oh"), if oresp.hovered() { 1.0 } else { 0.0 }, 0.12);
        p.rect_filled(or.shrink(btn * 0.18), s.r_pill(), with_alpha(pal.text, prism::state::HOVER * oh + prism::state::PRESSED * oh));
        let og = p.layout_no_wrap(s.icons.more(), s.icons.font(px * 0.85), mix(pal.text_faint, pal.text, oh.max(sel)));
        p.galley(Pos2::new(or.center().x - og.size().x / 2.0, or.center().y - og.size().y / 2.0), og, mix(pal.text_faint, pal.text, oh.max(sel)));
        hit.options = oresp.clicked();
    }
    if closable {
        let cr = Rect::from_min_size(Pos2::new(r.right() - btn, r.top()), Vec2::new(btn, r.height()));
        let cresp = ui.interact(cr, id.with("close"), Sense::click());
        let ch = s.anim(ui.ctx(), id.with("ch"), if cresp.hovered() { 1.0 } else { 0.0 }, 0.12);
        p.rect_filled(cr.shrink(btn * 0.18), s.r_pill(), with_alpha(pal.text, prism::state::HOVER * ch + prism::state::PRESSED * ch));
        let xg = p.layout_no_wrap(s.icons.close(), s.icons.font(px * 0.72), mix(pal.text_faint, pal.text, ch));
        p.galley(Pos2::new(cr.center().x - xg.size().x / 2.0, cr.center().y - xg.size().y / 2.0), xg, mix(pal.text_faint, pal.text, ch));
        hit.close = cresp.clicked();
    }
    (resp, hit)
}


/// 细滚动条；拖拽时返回归一化位置。
pub fn thin_scrollbar(ui: &mut Ui, id: Id, track: Rect, from: f32, to: f32, s: &Skin) -> Option<f32> {
    let pal = &s.pal;
    let width = 6.0;
    let x = track.right() - width - 3.0;
    let thumb = Rect::from_min_max(
        Pos2::new(x, track.top() + track.height() * from),
        Pos2::new(x + width, track.top() + track.height() * to.max(from + 0.04)),
    );
    let resp = ui.interact(thumb.expand(4.0), id.with("scrollbar"), Sense::drag());
    let hover = s.anim(ui.ctx(), id.with("sh"), if resp.hovered() || resp.dragged() { 1.0 } else { 0.0 }, 0.15);
    ui.painter().rect_filled(thumb, CornerRadius::same(99), mix(pal.scrollbar, pal.scrollbar_hover, hover));
    if resp.dragged() {
        resp.interact_pointer_pos().map(|pp| ((pp.y - track.top()) / track.height()).clamp(0.0, 1.0))
    } else {
        None
    }
}

/// 用省略号截断文本（保留原字号）。
fn truncate(ui: &Ui, galley: std::sync::Arc<egui::Galley>, max_w: f32, font: FontId, color: Color32) -> std::sync::Arc<egui::Galley> {
    if galley.size().x <= max_w || max_w <= 8.0 {
        return galley;
    }
    let text: String = galley.rows.iter().flat_map(|r| r.glyphs.iter().map(|g| g.chr)).collect();
    let mut cut = text.chars().count();
    while cut > 1 {
        let candidate: String = text.chars().take(cut).collect::<String>() + "…";
        let g = ui.painter().layout_no_wrap(candidate, font.clone(), color);
        if g.size().x <= max_w {
            return g;
        }
        cut -= 1;
    }
    ui.painter().layout_no_wrap("…".to_string(), font, color)
}

/// 单行文本 + 硬宽度：绝不允许画到所在容器外面（大字号/长名字的唯一防线）。
pub fn fit_text(ui: &Ui, text: &str, font: FontId, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let g = ui.painter().layout_no_wrap(text.to_string(), font.clone(), color);
    truncate(ui, g, max_w, font, color)
}

pub(crate) trait GrowRadius {
    fn grow(&self, by: u8) -> CornerRadius;
}

impl GrowRadius for CornerRadius {
    fn grow(&self, by: u8) -> CornerRadius {
        CornerRadius {
            nw: self.nw.saturating_add(by).min(24),
            ne: self.ne.saturating_add(by).min(24),
            sw: self.sw.saturating_add(by).min(24),
            se: self.se.saturating_add(by).min(24),
        }
    }
}