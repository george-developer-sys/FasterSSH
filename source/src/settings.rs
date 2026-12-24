//! 设置窗口：外观、主题、字体、终端、连接、关于。

use egui::text::{LayoutJob, TextFormat};
use egui::{
    pos2, Vec2, vec2, Align, CornerRadius, Id, Layout, Pos2, Rect, Response, ScrollArea, Sense,
    Stroke, StrokeKind, TextStyle, Ui, WidgetText,
};

use crate::app::{GlassSshApp, Overlay};
use crate::config::*;
use crate::chrome::{self, GrowRadius, UiButton, Skin};
use crate::shells::ShellKind;
use crate::prism;
use crate::theme::{hex, to_u32, with_alpha, Palette, ThemeSpec};

const PAGES: &[&str] = &["外观", "主题", "字体", "终端", "连接", "配置文件", "配置原文", "热键", "关于"];

// ------------------------------------------------------------ 小构件

/// 一个 iOS 式分组卡片：标题是页脚字号的说明文字，内容站在圆角更大的色块上。
fn sec<R>(ui: &mut Ui, skin: &Skin, title: &str, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let pal = &skin.pal;
    let g = skin.glass_card();
    ui.add_space(prism::m::SECTION_GAP.mul_add(0.14, prism::m::INFO_SECTION_SPACING) * 0.6);
    ui.label(WidgetText::from(title.to_string()).color(pal.text_dim).size(prism::text::FOOTNOTE));
    ui.add_space(prism::m::HEADER_GAP);
    let inner = egui::Frame::new()
        .fill(g.tint)
        .stroke(Stroke::new(prism::m::HAIRLINE, with_alpha(g.rim, g.rim_side)))
        .corner_radius(skin.r_group())
        .shadow(egui::Shadow { offset: [0, g.shadow_dy], blur: g.shadow_blur, spread: 0, color: g.shadow })
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width((width - 44.0).max(200.0));
            add(ui)
        });
    inner.inner
}

fn sld(
    ui: &mut Ui,
    skin: &Skin,
    label: &str,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    fmt: impl Fn(f32) -> String,
) -> bool {
    let pal = &skin.pal;
    let before = *v;
    ui.horizontal(|ui| {
        ui.label(WidgetText::from(label.to_string()).color(pal.text_dim).size(prism::text::FOOTNOTE));
        let w = (ui.available_width() - 160.0).max(80.0);
        ui.spacing_mut().slider_width = w;
        ui.add(egui::Slider::new(v, range).show_value(false));
        ui.label(WidgetText::from(fmt(*v)).color(pal.text).size(prism::text::CAPTION).monospace());
    });
    before != *v
}

fn chk(ui: &mut Ui, label: &str, v: &mut bool) -> bool {
    ui.checkbox(v, label).changed()
}

/// 输入框的焦点光晕。底色与描边由 egui 自己的 TextEdit frame 画（见 `Palette::apply`），
/// 这里只补 prism 的“离边缘 1px 的 2px 主色环”，避免遮到已排好的文字。
pub fn input_frame(ui: &Ui, r: &Response, skin: &Skin) {
    if !r.has_focus() {
        return;
    }
    let pal = &skin.pal;
    let p = ui.painter();
    let gap = prism::m::FOCUS_RING_GAP;
    p.rect_stroke(
        r.rect.expand(gap + 1.0),
        skin.r_field().grow(2),
        Stroke::new(prism::m::FOCUS_RING, with_alpha(pal.accent, 0.55)),
        StrokeKind::Middle,
    );
}

fn text_row(ui: &mut Ui, skin: &Skin, label: &str, v: &mut String, width: f32, mono: bool) -> bool {
    let pal = &skin.pal;
    ui.label(WidgetText::from(label.to_string()).color(pal.text_dim).size(prism::text::CAPTION));
    let style = if mono { TextStyle::Monospace } else { TextStyle::Body };
    let r = ui.add(egui::TextEdit::singleline(v).desired_width(width.max(60.0)).font(egui::FontSelection::from(style)));
    input_frame(ui, &r, skin);
    r.changed()
}

fn combo(ui: &mut Ui, skin: &Skin, label: &str, value: &mut String, names: &[String], placeholder: &str) -> bool {
    let pal = &skin.pal;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(WidgetText::from(label.to_string()).color(pal.text_dim).size(prism::text::FOOTNOTE));
        let display = if value.is_empty() { placeholder.to_string() } else { value.clone() };
        // ComboBox 的底色走 egui 的 widget 视觉（见 theme.rs 的 weak_bg_fill）
        egui::ComboBox::from_id_salt(Id::unique(label))
            .selected_text(WidgetText::from(display).color(if value.is_empty() { pal.text_faint } else { pal.text }))
            .width(260.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(value.is_empty(), placeholder).clicked() {
                    value.clear();
                    changed = true;
                }
                for n in names {
                    let clean = n.split("  (").next().unwrap_or(n).to_string();
                    if ui.selectable_label(clean == *value, clean.clone()).clicked() {
                        *value = clean;
                        changed = true;
                    }
                }
            });
    });
    changed
}

fn body_font(ui: &Ui) -> egui::FontId {
    ui.style().text_styles.get(&TextStyle::Body).cloned().unwrap_or_else(|| egui::FontId::proportional(13.5))
}

fn small_font(ui: &Ui) -> egui::FontId {
    ui.style().text_styles.get(&TextStyle::Small).cloned().unwrap_or_else(|| body_font(ui))
}

fn preview_palette(spec: &ThemeSpec, force: Option<bool>, style: prism::ColorStyle) -> Palette {
    Palette::from_spec(spec, force, style)
}

// -------------------------------------------------------------- 页面

impl GlassSshApp {
    pub fn settings_panel(&mut self, ui: &mut Ui, panel: Rect, skin: &Skin) {
        self.settings_panel_rect = Some(panel);
        let pal = skin.pal.clone();
        let icons = skin.icons;
        let inner = panel.shrink(18.0);

        chrome::panel_opaque(ui, panel, skin);

        let head = Rect::from_min_max(inner.min, pos2(inner.right(), inner.top() + 32.0));
        let mut close = false;
        crate::ui::in_rect(ui, "set14:head", head, |ui| {
            ui.horizontal(|ui| {
                ui.label(WidgetText::from("设置").size(prism::text::TITLE2).color(pal.text_strong));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chrome::icon_button(ui, "set-close", &icons.close(), 30.0, skin).clicked() {
                        close = true;
                    }
                });
            });
        });
        if close {
            self.overlay = Overlay::None;
            return;
        }

        let body = Rect::from_min_max(pos2(inner.left(), head.bottom() + 6.0), inner.max);
        // 导航列宽度跟着字号走：写死 116 时，18 号字下「配置文件」只剩 3 个字的空间。
        // 要容得下「配置原文」这类四个汉字的标签：徽牌 30 + 间距 12 + 前导 16 + 正文 + 余量
        let nav_w = (skin.ui_px(ui) * 6.8 + 44.0).clamp(156.0, 232.0);
        let nav = Rect::from_min_max(body.min, pos2(body.left() + nav_w, body.bottom()));
        let content = Rect::from_min_max(pos2(nav.right() + 12.0, body.top()), body.max);

        let mut page = self.settings_page;
        let glyphs = [
            icons.palette(),
            icons.font_icon(),
            icons.font_icon(),
            icons.terminal(),
            icons.connect(),
            icons.terminal(),
            icons.settings(),
            icons.settings(),
            icons.info(),
        ];
        crate::ui::in_rect(ui, "set15:nav", nav, |ui| {
            ScrollArea::vertical().id_salt("set-nav").auto_shrink([false, false]).show(ui, |ui| {
                for (i, name) in PAGES.iter().enumerate() {
                    let resp = chrome::nav_item(ui, Id::unique(("set-nav", i)), &glyphs[i], name, None, i == page, None, None, 0.0, skin);
                    if resp.clicked() {
                        page = i;
                    }
                }
            });
        });
        self.settings_page = page;

        let cw = content.width();
        crate::ui::in_rect(ui, "set16:content", content, |ui| {
            ScrollArea::vertical().id_salt("set-body").auto_shrink([false, false]).show(ui, |ui| match page {
                0 => self.page_appearance(ui, skin, cw),
                1 => self.page_themes(ui, skin, cw),
                2 => self.page_fonts(ui, skin, cw),
                3 => self.page_terminal(ui, skin, cw),
                4 => self.page_ssh(ui, skin, cw),
                5 => self.page_profiles(ui, skin, cw),
                6 => self.page_config_text(ui, skin, cw),
                7 => self.page_hotkeys(ui, skin, cw),
                _ => self.page_about(ui, skin, cw),
            });
        });
    }

    // ---------------------------------------------------- 热键
    //
    // Tabby 的 hotkeys 段：动作 id → 按键序列列表。序列用空格分隔，
    // 因此 "Ctrl-Alt-T Ctrl-Alt-C" 就是一条两键序列。

    fn page_hotkeys(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let icons = skin.icons;
        let pal = skin.pal.clone();
        let mut capture: Option<(String, Option<usize>)> = None;
        let mut remove: Option<(String, usize)> = None;
        let mut reset_one: Option<String> = None;
        let mut add: Option<String> = None;
        let mut reset_all = false;
        let defaults = crate::hotkeys::defaults_map();
        let editing = self.hotkey_capture.clone();

        sec(ui, skin, "热键", w, |ui| {
            ui.label(
                WidgetText::from("与 Tabby 的 hotkeys 配置一致：点“录入”后按下新组合即可改键；一条动作可以绑多个组合，也可以用空格串成多键序列。")
                    .color(pal.text_faint)
                    .size(prism::text::CAPTION),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if chrome::button(ui, "全部恢复默认", &UiButton::new().ghost().icon(icons.settings()), skin).clicked() {
                    reset_all = true;
                }
                if let Some((id, _)) = &editing {
                    ui.label(WidgetText::from(format!("正在录入：{id} —— 按 Esc 取消")).color(pal.accent).size(prism::text::CAPTION));
                }
            });
        });

        for (id, label, _) in crate::hotkeys::DEFAULTS {
            let list = crate::hotkeys::bindings_of(&self.hotkeys, id);
            let dflt = crate::hotkeys::bindings_of(&defaults, id);
            let changed = list != dflt;
            sec(ui, skin, &format!("{label}    {id}"), w, |ui| {
                if list.is_empty() {
                    ui.label(WidgetText::from("（未绑定）").color(pal.text_faint).size(prism::text::CAPTION));
                }
                for (n, ks) in list.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let capturing = editing.as_ref().map(|(i, s)| i == id && *s == Some(n)).unwrap_or(false);
                        let shown = if capturing { "<等待按键…>".to_string() } else { ks.clone() };
                        let mut draft = shown.clone();
                        // 写错按键名要立刻看得见（Tabby 的录入框同样会拒绝无效组合）
                        let bad = draft.split_whitespace().any(|k| crate::hotkeys::parse_keystroke(k).is_none());
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut draft)
                                .desired_width((w * 0.42).max(160.0))
                                .interactive(!capturing)
                                .text_color(if bad { hex(0xe06c75) } else { pal.text }),
                        );
                        if resp.lost_focus() && !capturing && draft != *ks && !draft.trim().is_empty() {
                            self.set_hotkey(id, Some(n), draft.trim().to_string());
                        }
                        if chrome::button(ui, if capturing { "取消" } else { "录入" }, &UiButton::new().ghost(), skin).clicked() {
                            capture = if capturing { Some((id.to_string(), None)) } else { Some((id.to_string(), Some(n))) };
                        }
                        if chrome::button(ui, "删除", &UiButton::new().ghost(), skin).clicked() {
                            remove = Some((id.to_string(), n));
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if chrome::button(ui, "加一条绑定", &UiButton::new().ghost().icon(icons.add()), skin).clicked() {
                        add = Some(id.to_string());
                    }
                    if changed
                        && chrome::button(ui, "恢复此项默认", &UiButton::new().ghost(), skin).clicked()
                    {
                        reset_one = Some(id.to_string());
                    }
                });
            });
        }

        if reset_all {
            self.reset_all_hotkeys();
            self.toast("热键已恢复默认");
        }
        if let Some(id) = reset_one {
            self.reset_hotkey(&id);
        }
        if let Some((id, n)) = remove {
            self.remove_hotkey(&id, n);
        }
        if let Some((id, n)) = capture {
            self.hotkey_capture = if self.hotkey_capture.as_ref().map(|(i, _)| i == &id).unwrap_or(false) {
                None
            } else {
                Some((id, n))
            };
        }
        if let Some(id) = add {
            self.hotkey_capture = Some((id, None));
        }
    }

    // ---------------------------------------------------- 配置文件管理

    /// 配置文件列表（Tabby 的 profiles 设置页：新建 / 编辑 / 复制 / 删除）。
    fn page_profiles(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let icons = skin.icons;
        let mut new_one = false;
        let mut edit: Option<usize> = None;
        let mut dup: Option<usize> = None;
        let mut del: Option<usize> = None;
        let mut from_template: Option<usize> = None;
        sec(ui, skin, &format!("配置文件（{}）", self.cfg.sessions.len()), w, |ui| {
            if chrome::button(ui, "新建配置文件", &UiButton::new().icon(icons.add()), skin).clicked() {
                new_one = true;
            }
            ui.add_space(6.0);
            let list = self.cfg.sessions.clone();
            for (i, sess) in list.iter().enumerate() {
                let group = crate::config::group_title(&self.cfg.groups, &sess.group);
                let sub = if sess.host.is_empty() {
                    match crate::shells::ShellKind::from_id(&sess.local_shell) {
                        Some(k) => format!("本机 · {}", k.label()),
                        None => "本机 · 默认 shell".to_string(),
                    }
                } else {
                    format!("{}:{} · {}", sess.user, sess.port, sess.host)
                };
                // nav_item 会吃掉整行宽度，`ui.horizontal` 又不换行，四个按钮会被整排推到
                // 面板外（实测超出 420–540px）。这里先按按钮数预留，再用 wrapped 行兜底。
                let n_btn = if sess.is_template { 4 } else { 3 };
                let row_reserve = (skin.ui_px(ui) * 2.6 + 34.0) * n_btn as f32 + 8.0 * n_btn as f32;
                ui.horizontal_wrapped(|ui| {
                    // 图标名字换字形，没设置就用默认的终端图标（Tabby 的 profile.icon）
                    let glyph = icons.by_name(&sess.icon).unwrap_or_else(|| icons.terminal());
                    let resp = chrome::nav_item(ui, Id::unique(("prof-row", i)), &glyph, &sess.display(), Some(&sub), false, None, None, row_reserve, skin);
                    let _ = resp.on_hover_text(if group.is_empty() { "未分组" } else { &group });
                    if chrome::button(ui, "编辑", &UiButton::new().ghost(), skin).clicked() {
                        edit = Some(i);
                    }
                    if sess.is_template
                        && chrome::button(ui, "以此模板新建", &UiButton::new().ghost(), skin).clicked()
                    {
                        from_template = Some(i);
                    }
                    if chrome::button(ui, "复制", &UiButton::new().ghost(), skin).clicked() {
                        dup = Some(i);
                    }
                    if chrome::button(ui, "删除", &UiButton::new().danger(), skin).clicked() {
                        del = Some(i);
                    }
                });
            }
            if list.is_empty() {
                ui.label(WidgetText::from("还没有配置文件").color(skin.pal.text_dim));
            }
        });
        if new_one {
            let (port, user) = {
                let ssh = &self.cfg.settings.ssh;
                (ssh.default_port, ssh.default_user.clone())
            };
            self.begin_edit(Session::new("", port, &user), None, String::new(), String::new());
        }
        if let Some(i) = edit {
            let sess = self.cfg.sessions[i].clone();
            let pw = self.cfg.secret(&password_key(&sess.id)).unwrap_or_default();
            let ph = self.cfg.secret(&passphrase_key(&sess.id)).unwrap_or_default();
            self.begin_edit(sess, Some(i), pw, ph);
        }
        if let Some(i) = dup {
            let mut copy = self.cfg.sessions[i].clone();
            copy.id = format!("s{}", crate::app::now_secs() << 8 | (copy.port as u64 % 251));
            copy.name = format!("{} 副本", self.cfg.sessions[i].name);
            copy.last_used = 0;
            self.cfg.sessions.push(copy);
            self.mark_dirty();
            self.toast("已复制配置文件");
        }
        if let Some(i) = del {
            self.delete_session(i);
            self.toast("已删除配置文件");
        }
        if let Some(i) = from_template {
            if let Some(n) = self.spawn_from_template(i) {
                let _ = n;
                self.toast("已从模板新建配置文件");
            }
        }
        self.group_section(ui, skin, w);
    }

    /// 分组管理区（Tabby profiles 设置页里的 profile groups：新建 / 编辑 / 删除）。
    fn group_section(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let icons = skin.icons;
        let pal = skin.pal.clone();
        let mut new_one = false;
        let mut edit: Option<String> = None;
        let groups = self.cfg.groups.clone();
        let counts: Vec<(String, usize)> = groups
            .iter()
            .map(|g| {
                (
                    g.id.clone(),
                    self.cfg.sessions.iter().filter(|s| s.group == g.id && !s.is_template).count(),
                )
            })
            .collect();
        sec(ui, skin, &format!("分组（{}）", groups.len()), w, |ui| {
            ui.label(
                WidgetText::from("分组可嵌套，组内配置继承下面的默认值（Tabby 的 ProfileGroup.defaults）。")
                    .color(pal.text_faint)
                    .size(prism::text::CAPTION),
            );
            ui.add_space(6.0);
            if chrome::button(ui, "新建分组", &UiButton::new().accent().icon(icons.add()), skin).clicked() {
                new_one = true;
            }
            for (id, n) in &counts {
                let g = match groups.iter().find(|x| &x.id == id) {
                    Some(g) => g,
                    None => continue,
                };
                ui.horizontal(|ui| {
                    if let Some(glyph) = icons.by_name(&g.icon) {
                        ui.label(WidgetText::from(glyph).color(pal.accent));
                    }
                    let indent = if g.parent.is_empty() {
                        String::new()
                    } else {
                        format!("└ {} / ", crate::config::group_title(&groups, &g.parent))
                    };
                    ui.label(WidgetText::from(format!("{indent}{}（{n} 个配置）", g.name)).color(pal.text));
                    if g.color != 0 {
                        let (r, _) = ui.allocate_at_least(Vec2::splat(12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, hex(g.color));
                    }
                    if chrome::button(ui, "编辑", &UiButton::new().ghost(), skin).clicked() {
                        edit = Some(id.clone());
                    }
                });
            }
        });
        if new_one {
            self.begin_edit_group(None);
        }
        if let Some(id) = edit {
            self.begin_edit_group(Some(&id));
        }
    }

    // ---------------------------------------------------- 原始配置文件

    /// 原始配置文本编辑（Tabby 的 Config file 页：载入 / 默认值 / 保存并应用 / 打开位置）。
    fn page_config_text(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        if self.config_text.is_empty() {
            self.load_config_text();
        }
        let mut load = false;
        let mut defaults = false;
        let mut apply = false;
        let mut reveal = false;
        sec(ui, skin, "配置原文", w, |ui| {
            ui.label(WidgetText::from("路径：").color(skin.pal.text_faint).size(prism::text::CAPTION2));
            ui.label(WidgetText::from(config_path().display().to_string()).color(skin.pal.text_dim).size(prism::text::CAPTION2).monospace());
            ui.add_space(6.0);
            let mut text = self.config_text.clone();
            let err_color = self.config_error.is_some();
            let r = ui.add(
                egui::TextEdit::multiline(&mut text)
                    .desired_rows(16)
                    .desired_width(w - 16.0)
                    .font(egui::FontSelection::from(TextStyle::Monospace))
                    .text_color(if err_color { skin.pal.err } else { skin.pal.text }),
            );
            if r.changed() {
                self.config_text = text;
                self.config_error = None;
            }
            if let Some(e) = &self.config_error {
                ui.label(WidgetText::from(format!("解析失败：{e}")).color(skin.pal.err).size(prism::text::CAPTION));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if chrome::button(ui, "保存并应用", &UiButton::new().accent(), skin).clicked() {
                    apply = true;
                }
                if chrome::button(ui, "载入当前配置", &UiButton::new(), skin).clicked() {
                    load = true;
                }
                if chrome::button(ui, "显示默认值", &UiButton::new(), skin).clicked() {
                    defaults = true;
                }
                if chrome::button(ui, "打开所在文件夹", &UiButton::new().ghost(), skin).clicked() {
                    reveal = true;
                }
            });
        });
        if apply {
            self.apply_config_text(&ui.ctx().clone());
        }
        if load {
            self.load_config_text();
        }
        if defaults {
            self.load_default_config_text();
        }
        if reveal {
            // 只在用户主动点击时才动外壳，测试里不会走到这里
            let path = config_path();
            #[cfg(windows)]
            {
                let _ = std::process::Command::new("explorer").arg("/select,").arg(path.display().to_string()).spawn();
            }
            #[cfg(not(windows))]
            {
                let _ = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(std::path::Path::new("."))).spawn();
            }
        }
    }

    // ---------------------------------------------------------- 外观

    fn page_appearance(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let mut c = self.cfg.settings.chrome;
        let mut u = self.cfg.settings.ui.clone();
        let mut mode = self.cfg.settings.appearance;

        let changed = sec(ui, skin, "配色模式", w, |ui| {
            let names = ["跟随主题", "深色", "浅色"];
            let cur = match mode {
                AppearanceMode::Auto => 0,
                AppearanceMode::Dark => 1,
                AppearanceMode::Light => 2,
            };
            let mut ch = false;
            if let Some(i) = chrome::segmented(ui, Id::unique("appearance-mode"), &names, cur, skin) {
                mode = match i {
                    0 => AppearanceMode::Auto,
                    1 => AppearanceMode::Dark,
                    _ => AppearanceMode::Light,
                };
                ch = true;
            }
            ui.label(
                WidgetText::from(
                    "“跟随主题”时界面明暗由所选主题决定；强制深色/浅色时，若该主题有对应明暗版本会自动切换（例如 One Dark Pro ↔ One Light）。",
                )
                .color(skin.pal.text_faint)
                .size(prism::text::CAPTION2),
            );
            ch
        });

        let mut style = c.style;
        let changed2 = sec(ui, skin, "色彩风格", w, |ui| {
            ui.label(
                WidgetText::from("界面色全部由主题的强调色派生，换风格等于换一整套角色色。")
                    .color(skin.pal.text_faint)
                    .size(prism::text::CAPTION),
            );
            ui.add_space(4.0);
            let names: Vec<&str> = prism::ColorStyle::ALL.iter().map(|s| s.label()).collect();
            let cur = prism::ColorStyle::ALL.iter().position(|s| *s == style).unwrap_or(0);
            let mut ch = false;
            if let Some(i) = chrome::segmented(ui, Id::unique("color-style"), names.as_slice(), cur, skin) {
                style = prism::ColorStyle::ALL[i];
                ch = true;
            }
            ui.add_space(2.0);
            ui.label(WidgetText::from(style.hint()).color(skin.pal.text_dim).size(prism::text::CAPTION));
            c.style = style;
            ch
        });

        let changed5 = sec(ui, skin, "界面质感", w, |ui| {
            let mut ch = chk(ui, "玻璃质感面板（染色 + 受光描边 + 柔影）", &mut c.glass);
            ch |= sld(ui, skin, "圆角半径", &mut c.corner, 0.0..=28.0, |v| format!("{v:.0} px"));
            ch |= chk(ui, "控件动画", &mut c.animation);
            ui.label(
                WidgetText::from("标题栏使用系统原生按钮，最小化 / 最大化 / 关闭的排布与动画跟随 Windows 11。")
                    .color(skin.pal.text_faint)
                    .size(prism::text::CAPTION),
            );
            ch
        });

        let changed3 = sec(ui, skin, "界面布局", w, |ui| {
            let mut ch = chk(ui, "显示左侧会话栏", &mut u.sidebar_visible);
            ch |= sld(ui, skin, "会话栏宽度", &mut u.sidebar_width, 190.0..=430.0, |v| format!("{v:.0} px"));
            ch |= chk(ui, "显示底部状态栏", &mut u.status_bar);
            ch |= chk(ui, "标签显示关闭按钮", &mut u.show_tab_close);
            ch |= chk(ui, "标签显示“…”选项按钮", &mut u.show_tab_options);
            ch |= chk(ui, "标签均分整条标签栏", &mut u.flex_tabs);
            ch |= chk(ui, "关掉最后一个标签时退出程序", &mut u.last_tab_closes_window);
            ch |= chk(ui, "Ctrl-Tab 到头绕回", &mut u.cycle_tabs);
            ch |= chk(ui, "全屏时也显示标签栏 (Tabby: tabsInFullscreen)", &mut u.tabs_in_fullscreen);
            ch |= chk(ui, "启动时打开起始页 (Tabby: start-page)", &mut u.start_page);
            let mut recent = u.show_recent_profiles as f32;
            ch |= sld(ui, skin, "起始页 / 选择器显示最近使用", &mut recent, 0.0..=20.0, |v| format!("{v:.0} 条"));
            u.show_recent_profiles = recent.round() as usize;
            ui.label(WidgetText::from("启动时直接连接的配置文件（留空 = 按上一条决定）").color(skin.pal.text_dim).size(prism::text::CAPTION));
            {
                // 存 id 而不是显示名：用户改会话名之后自动连接不会悄悄失效。
                let pool: Vec<(String, String)> = self
                    .cfg
                    .sessions
                    .iter()
                    .filter(|x| !x.is_template)
                    .map(|x| (x.id.clone(), x.display()))
                    .collect();
                let names: Vec<String> = pool.iter().map(|(_, d)| d.clone()).collect();
                let mut cur = pool
                    .iter()
                    .find(|(id, _)| *id == u.startup_session)
                    .map(|(_, d)| d.clone())
                    .unwrap_or_default();
                if combo(ui, skin, "启动时自动连接", &mut cur, &names, "不自动连接") {
                    u.startup_session = pool
                        .iter()
                        .find(|(_, d)| *d == cur)
                        .map(|(id, _)| id.clone())
                        .unwrap_or_default();
                    ch = true;
                }
            }
            ui.label(WidgetText::from("标签栏位置").color(skin.pal.text_dim).size(prism::text::CAPTION));
            let mut loc = u.tabs_location.label().to_string();
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("set-tabs-loc")
                    .selected_text(loc.clone())
                    .show_ui(ui, |ui| {
                        for l in TabsLocation::all() {
                            ui.selectable_value(&mut loc, l.label().to_string(), l.label());
                        }
                    });
            });
            if let Some(l) = TabsLocation::all().iter().find(|l| l.label() == loc) {
                if *l != u.tabs_location {
                    u.tabs_location = *l;
                    ch |= true;
                }
            }
            ch
        });

        if changed || changed2 || changed3 || changed5 {
            self.cfg.settings.chrome = c;
            self.cfg.settings.ui = u;
            self.cfg.settings.appearance = mode;
            self.mark_dirty();
            let ctx = ui.ctx().clone();
            if changed {
                self.set_appearance(&ctx, mode);
            } else {
                self.refresh_theme(&ctx);
            }
        }
    }

    // ---------------------------------------------------------- 主题

    fn page_themes(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let pal = skin.pal.clone();
        let ctx = ui.ctx().clone();
        let current = self.cfg.settings.theme.clone();
        let specs = self.theme_list();

        let mut chosen: Option<String> = None;
        let mut shown = 0usize;
        let mut filter = self.theme_filter.clone();
        sec(ui, skin, &format!("主题库（{} 套）", specs.len()), w, |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut filter).hint_text("搜索主题名 / 分组").desired_width(w - 44.0));
            input_frame(ui, &r, skin);
            let q = filter.to_lowercase();
            let cols = ((w - 30.0) / 200.0).floor().max(1.0) as usize;
            let card_w = (w - 30.0 - 8.0 * (cols as f32 - 1.0)) / cols as f32;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for spec in specs.iter() {
                    if !q.is_empty() && !spec.name.to_lowercase().contains(&q) && !spec.group.to_lowercase().contains(&q) {
                        continue;
                    }
                    shown += 1;
                    let (rect, resp) = ui.allocate_at_least(vec2(card_w, 64.0), Sense::click());
                    let selected = spec.id == current;
                    let p = ui.painter();
                    p.rect_filled(rect, skin.radius_at(0.6), with_alpha(hex(spec.bg), 0.97));
                    p.rect_stroke(
                        rect,
                        skin.radius_at(0.6),
                        Stroke::new(if selected { 1.8 } else { 1.0 }, if selected { pal.accent } else { pal.border }),
                        StrokeKind::Middle,
                    );
                    p.text(rect.min + vec2(10.0, 8.0), egui::Align2::LEFT_TOP, spec.name.clone(), body_font(ui), hex(spec.fg));
                    p.text(rect.min + vec2(10.0, 27.0), egui::Align2::LEFT_TOP, spec.group.clone(), small_font(ui), with_alpha(hex(spec.fg), 0.65));
                    for (k, c) in spec.ansi.iter().take(8).enumerate() {
                        let sw = Rect::from_min_size(pos2(rect.left() + 10.0 + k as f32 * 16.0, rect.bottom() - 18.0), vec2(13.0, 11.0));
                        p.rect_filled(sw, CornerRadius::same(2), hex(*c));
                    }
                    if resp.clicked() {
                        chosen = Some(spec.id.clone());
                    }
                }
            });
            if shown == 0 {
                ui.label(WidgetText::from("没有匹配的主题").color(pal.text_faint));
            }
        });
        self.theme_filter = filter;
        if let Some(id) = chosen {
            self.apply_theme_id(&ctx, &id);
        }

        // ---- 编辑器
        let mut draft = self.theme_draft.clone();
        let mut dirty = false;
        sec(ui, skin, "自定义主题", w, |ui| {
            ui.label(WidgetText::from("改色即时生效；保存后出现在主题库的“自定义”分组。").color(pal.text_faint).size(prism::text::CAPTION2));
            ui.add_space(4.0);
            let mut swatch = |ui: &mut Ui, label: &str, v: &mut u32| {
                let mut c = hex(*v);
                ui.horizontal(|ui| {
                    ui.label(WidgetText::from(label.to_string()).color(pal.text_dim).size(prism::text::CAPTION));
                    if ui.color_edit_button_srgba(&mut c).changed() {
                        *v = to_u32(c);
                        dirty = true;
                    }
                });
            };
            ui.horizontal_wrapped(|ui| {
                swatch(ui, "背景", &mut draft.bg);
                swatch(ui, "前景", &mut draft.fg);
                swatch(ui, "强调", &mut draft.accent);
                swatch(ui, "光标", &mut draft.cursor);
                swatch(ui, "选区", &mut draft.selection);
            });
            ui.label(WidgetText::from("ANSI 0-15").color(pal.text_dim).size(prism::text::CAPTION));
            ui.horizontal_wrapped(|ui| {
                for i in 0..16 {
                    let mut c = hex(draft.ansi[i]);
                    if ui.color_edit_button_srgba(&mut c).changed() {
                        draft.ansi[i] = to_u32(c);
                        dirty = true;
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(WidgetText::from("名称").color(pal.text_dim).size(prism::text::CAPTION));
                let r = ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(120.0));
                input_frame(ui, &r, skin);
                if r.changed() {
                    dirty = true;
                }
                ui.label(WidgetText::from("分组").color(pal.text_dim).size(prism::text::CAPTION));
                let r2 = ui.add(egui::TextEdit::singleline(&mut draft.group).desired_width(100.0));
                input_frame(ui, &r2, skin);
                if r2.changed() {
                    dirty = true;
                }
            });
        });

        if dirty {
            self.theme_draft = draft.clone();
            self.skin.pal = preview_palette(
                &ThemeSpec { id: "live-preview".into(), ..draft.clone() },
                Some(skin.pal.dark),
                skin.t.style,
            );
            for t in &mut self.tabs {
                t.term.invalidate();
            }
            self.pending_invalidate = true;
            self.tuning_apply(ui.ctx());
            ui.ctx().request_repaint();
        }

        ui.horizontal(|ui| {
            if chrome::button(ui, "应用预览", &UiButton::new(), skin).clicked() {
                self.skin.pal = preview_palette(
                    &ThemeSpec { id: "live-preview".into(), ..self.theme_draft.clone() },
                    Some(self.skin.pal.dark),
                    skin.t.style,
                );
                self.tuning_apply(ui.ctx());
                for t in &mut self.tabs {
                    t.term.invalidate();
                }
                self.pending_invalidate = true;
            }
            if chrome::button(ui, "保存为新主题", &UiButton::new().accent(), skin).clicked() {
                self.save_custom_theme(&ctx);
            }
        });
        if !self.cfg.custom_themes.is_empty() {
            let list = self.cfg.custom_themes.clone();
            let mut del: Option<String> = None;
            egui::ComboBox::from_id_salt("del-theme")
                .selected_text("删除自定义主题…")
                .show_ui(ui, |ui| {
                    for t in list.iter() {
                        if ui.selectable_label(false, &t.name).clicked() {
                            del = Some(t.id.clone());
                        }
                    }
                });
            if let Some(id) = del {
                self.delete_custom_theme(&ctx, &id);
            }
        }

        sec(ui, skin, "导入 / 导出", w, |ui| {
            let mut text = self.theme_io.clone();
            let r = ui.add(
                egui::TextEdit::multiline(&mut text)
                    .desired_rows(5)
                    .desired_width(w - 46.0)
                    .font(egui::FontSelection::from(TextStyle::Monospace)),
            );
            input_frame(ui, &r, skin);
            if r.changed() {
                self.theme_io = text.clone();
            }
            ui.horizontal(|ui| {
                if chrome::button(ui, "导入上方文本", &UiButton::new(), skin).clicked() {
                    match toml::from_str::<ThemeSpec>(&self.theme_io) {
                        Ok(mut spec) => {
                            spec.custom = true;
                            if spec.group.is_empty() {
                                spec.group = "自定义".into();
                            }
                            if spec.name.is_empty() {
                                spec.name = "导入主题".into();
                            }
                            if spec.id.is_empty() {
                                spec.id = format!("import-{}", spec.name.replace(' ', "-").to_lowercase());
                            }
                            self.cfg.custom_themes.retain(|t| t.id != spec.id);
                            self.cfg.custom_themes.push(spec);
                            self.mark_dirty();
                            self.toast("主题已导入");
                        }
                        Err(e) => self.toast(format!("解析失败：{e}")),
                    }
                }
                if chrome::button(ui, "导出当前主题", &UiButton::new(), skin).clicked() {
                    let spec = crate::app::pick_spec_pub(&self.cfg, &self.cfg.settings.theme);
                    self.theme_io = toml::to_string_pretty(&spec).unwrap_or_default();
                }
            });
        });
    }

    // ---------------------------------------------------------- 字体

    fn page_fonts(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let pal = skin.pal.clone();
        let ctx = ui.ctx().clone();
        let mut f = self.cfg.settings.fonts.clone();

        let mut changed = sec(ui, skin, "界面字体", w, |ui| {
            let names = self.fonts.catalog.picker_names(false);
            let mut c = combo(ui, skin, "界面字体", &mut f.ui_family, &names, "自动（系统 UI 字体）");
            c |= sld(ui, skin, "界面字号", &mut f.ui_size, 11.0..=22.0, |v| format!("{v:.1} px"));
            c |= sld(ui, skin, "界面整体缩放", &mut f.ui_scale, 0.8..=2.0, |v| format!("{v:.2}×"));
            ui.label(
                WidgetText::from("缩放会同时放大字号与控件尺寸；高分屏上系统缩放之外还想再大一点时用这个。")
                    .color(pal.text_faint)
                    .size(prism::text::CAPTION2),
            );
            ui.label(WidgetText::from(self.fonts.catalog.describe(&f.ui_family)).color(pal.text_faint).size(prism::text::CAPTION2));
            c
        });

        changed |= sec(ui, skin, "终端字体", w, |ui| {
            let mono = self.fonts.catalog.picker_names(true);
            let mut c = combo(ui, skin, "终端字体", &mut f.term_family, &mono, "自动（Cascadia / JetBrains / Consolas）");
            c |= sld(ui, skin, "字号", &mut f.term_size, 9.0..=40.0, |v| format!("{v:.1} px"));
            c |= sld(ui, skin, "行高倍数", &mut f.line_height, 1.0..=2.0, |v| format!("{v:.2}×"));
            c |= sld(ui, skin, "字距", &mut f.letter_spacing, -1.0..=6.0, |v| format!("{v:.1} px"));
            let names = self.fonts.catalog.picker_names(false);
            c |= combo(ui, skin, "中日韩回退", &mut f.cjk_fallback, &names, "系统自动补齐");
            c
        });

        if changed {
            self.cfg.settings.fonts = f.clone();
            self.mark_dirty();
            self.fonts.apply(&ctx, &f);
            self.fonts.refresh(&ctx, &f);
            for t in &mut self.tabs {
                t.term.invalidate();
            }
        }

        sec(ui, skin, "效果预览", w, |ui| {
            let m = self.fonts.metrics;
            let (rect, _) = ui.allocate_at_least(vec2(w - 44.0, m.cell_h * 6.0 + 18.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, skin.radius_at(0.6), pal.term_bg_solid);
            p.rect_stroke(rect, skin.radius_at(0.6), Stroke::new(1.0, pal.border), StrokeKind::Middle);
            let lines = [
                "01 Il|_ 中文宽度：汉字测试 ─│─",
                "fn render(&mut self, ui: &mut Ui) -> Response",
                "The quick brown fox 0123456789",
                "┌─┬─┐ │中│文│ │ └─┴─┘ ▉▊▋░▒▓",
                "粗体 Bold  斜体 Italic  下划线",
                "{} [] () <> ;: = -> => != <=",
            ];
            for (i, text) in lines.iter().enumerate() {
                let mut job = LayoutJob::default();
                job.break_on_newline = false;
                job.append(
                    *text,
                    0.0,
                    TextFormat {
                        font_id: if i % 2 == 0 { self.fonts.mono.clone() } else { self.fonts.mono_bold.clone() },
                        color: if i == 0 { pal.ok } else if i == 4 { pal.warn } else { pal.term_fg },
                        extra_letter_spacing: f.letter_spacing,
                        line_height: Some(m.cell_h),
                        ..Default::default()
                    },
                );
                let g = p.layout_job(job);
                p.galley(pos2(rect.left() + 10.0, rect.top() + 8.0 + i as f32 * m.cell_h), g, pal.term_fg);
            }
            let active = if self.fonts.active_term_family.is_empty() { "系统回退".to_string() } else { self.fonts.active_term_family.clone() };
            ui.label(
                WidgetText::from(format!(
                    "{} · 单元格 {:.2}×{:.2} px · 当前 {} 列 × {} 行",
                    active,
                    m.advance,
                    m.cell_h,
                    self.tabs.get(self.active).map(|t| t.term.cols()).unwrap_or(0),
                    self.tabs.get(self.active).map(|t| t.term.rows()).unwrap_or(0)
                ))
                .color(pal.text_faint)
                .size(prism::text::CAPTION2),
            );
        });
    }

    // ---------------------------------------------------------- 终端

    fn page_terminal(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let pal = skin.pal.clone();
        let mut t = self.cfg.settings.terminal.clone();

        let mut changed = sec(ui, skin, "缓冲区与光标", w, |ui| {
            let mut sb = t.scrollback as f32;
            let mut c = sld(ui, skin, "回滚行数", &mut sb, 200.0..=100_000.0, |v| format!("{:.0}", v));
            t.scrollback = sb as usize;
            let names = ["方块", "竖线", "下划线", "空心"];
            let cur = match t.cursor_shape {
                CursorShape::Block => 0,
                CursorShape::Beam => 1,
                CursorShape::Underline => 2,
                CursorShape::Hollow => 3,
            };
            if let Some(i) = chrome::segmented(ui, Id::unique("cs"), &names, cur, skin) {
                t.cursor_shape = match i {
                    0 => CursorShape::Block,
                    1 => CursorShape::Beam,
                    2 => CursorShape::Underline,
                    _ => CursorShape::Hollow,
                };
                c = true;
            }
            c |= chk(ui, "光标闪烁", &mut t.cursor_blink);
            let mut b = t.blink_ms as f32;
            c |= sld(ui, skin, "闪烁间隔", &mut b, 200.0..=2000.0, |v| format!("{v:.0} ms"));
            t.blink_ms = b as u32;
            c |= sld(ui, skin, "内边距", &mut t.padding, 0.0..=30.0, |v| format!("{v:.0} px"));
            c
        });

        changed |= sec(ui, skin, "行为", w, |ui| {
            let names = ["关闭", "视觉", "提示音"];
            let cur = match t.bell {
                BellMode::Off => 0,
                BellMode::Visual => 1,
                BellMode::Audible => 2,
            };
            let mut c = false;
            if let Some(i) = chrome::segmented(ui, Id::unique("bell"), &names, cur, skin) {
                t.bell = match i {
                    0 => BellMode::Off,
                    1 => BellMode::Visual,
                    _ => BellMode::Audible,
                };
                c = true;
            }
            c |= chk(ui, "选中即复制到剪贴板", &mut t.copy_on_select);
            c |= chk(ui, "三击选中整行", &mut t.triple_click_line);
            c |= chk(ui, "输出时自动贴底", &mut t.auto_scroll);
            c |= chk(ui, "隐藏滚动条", &mut t.hide_scrollbar);
            c |= text_row(ui, skin, "双击选词的断词字符", &mut t.word_chars, w - 70.0, true);
            c
        });

        changed |= sec(ui, skin, "鼠标与键盘映射", w, |ui| {
            let mut c = false;
            let names = ["弹出菜单", "直接粘贴剪贴板"];
            let cur = match t.right_click {
                RightClickAction::Menu => 0,
                RightClickAction::Clipboard => 1,
            };
            if let Some(i) = chrome::segmented(ui, Id::unique("right-click"), &names, cur, skin) {
                t.right_click = if i == 0 { RightClickAction::Menu } else { RightClickAction::Clipboard };
                c = true;
            }
            ui.label(
                WidgetText::from("右键在终端里既常用又危险：Windows 版 Tabby 默认直接粘贴。")
                    .color(pal.text_faint)
                    .size(prism::text::CAPTION2),
            );
            c |= chk(ui, "中键粘贴剪贴板", &mut t.paste_on_middle_click);
            c |= chk(ui, "有输入时自动回到最新一行", &mut t.scroll_on_input);
            c |= chk(ui, "鼠标悬停即把焦点交给终端", &mut t.focus_follows_mouse);
            let mut lp = t.line_padding;
            c |= sld(ui, skin, "行距附加像素", &mut lp, 0.0..=8.0, |v| format!("{v:.1} px"));
            t.line_padding = lp;
            let mut pr = t.pane_resize_step;
            c |= sld(ui, skin, "分屏键盘缩放步长", &mut pr, 0.02..=0.5, |v| format!("{:.0}%", v * 100.0));
            t.pane_resize_step = pr;
            c
        });

        changed |= sec(ui, skin, "粘贴安全", w, |ui| {
            let mut c = chk(ui, "粘贴多行前先确认（防止每行被当成命令执行）", &mut t.warn_on_multiline_paste);
            c |= chk(ui, "粘贴时去掉行尾空白", &mut t.trim_whitespace_on_paste);
            c |= chk(ui, "粘贴时把换行替换成空格", &mut t.replace_newlines_with_spaces_on_paste);
            ui.label(
                WidgetText::from("「替换成空格」适合把多行命令粘成一行执行；与上一条同时开启时先替换再裁剪。")
                    .color(pal.text_faint)
                    .size(prism::text::CAPTION2),
            );
            c
        });

        changed |= sec(ui, skin, "通知与铃声", w, |ui| {
            let mut c = chk(ui, "后台标签有新输出时发系统通知", &mut t.desktop_notifications);
            c |= chk(ui, "响铃时闪烁窗口边框", &mut t.bell_flash_frame);
            c |= chk(ui, "Alt 作为 Meta（Alt+字母发高位字节，而非 ESC 前缀）", &mut t.alt_is_meta);
            ui.label(
                WidgetText::from("某些终端程序（如 Emacs 的 M-x）期望 Alt 直接置高位；关闭时走 ESC 前缀。")
                    .color(pal.text_faint)
                    .size(prism::text::CAPTION2),
            );
            c
        });

        // ── 本机终端（ConPTY）──────────────────────────────────────────
        let mut local = self.cfg.settings.local.clone();
        let shells = self.local_shells.clone();
        let mut rescan = false;
        let local_changed = sec(ui, skin, "本机终端（ConPTY）", w, |ui| {
            let mut c = false;
            ui.label(WidgetText::from("新标签与启动页使用的默认 shell").color(pal.text_dim).size(prism::text::CAPTION));
            let names: Vec<String> = std::iter::once("自动（最新版 PowerShell）".to_string())
                .chain(shells.iter().map(|s| s.label()))
                .collect();
            let names_ref: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            let cur = match ShellKind::from_id(&local.default_shell).and_then(|k| shells.iter().position(|s| s.kind == k)) {
                Some(p) => p + 1,
                None => 0,
            };
            if let Some(i) = chrome::segmented(ui, Id::unique("local-shell"), &names_ref, cur.min(names_ref.len() - 1), skin) {
                local.default_shell = if i == 0 { String::new() } else { shells[i - 1].kind.id().to_string() };
                c = true;
            }
            ui.add_space(4.0);
            if shells.is_empty() {
                ui.label(
                    WidgetText::from("没有检测到 PowerShell / cmd / Git Bash，本机终端标签会提示启动失败。")
                        .color(pal.err)
                        .size(prism::text::CAPTION2),
                );
            } else {
                for s in &shells {
                    ui.label(
                        egui::RichText::new(s.path.to_string_lossy().to_string())
                            .color(pal.text_faint)
                            .size(prism::text::CAPTION2)
                            .monospace(),
                    );
                }
            }
            ui.add_space(8.0);
            c |= text_row(ui, skin, "新标签起始目录（留空 = 用户主目录）", &mut local.cwd, (w - 44.0).max(200.0), true);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if chrome::button(ui, "重新检测", &UiButton::new(), skin).clicked() {
                    rescan = true;
                }
                ui.label(
                    WidgetText::from("检测会现读注册表里的 PATH，刚装好的 shell 不用重启本软件。")
                        .color(pal.text_faint)
                        .size(prism::text::CAPTION2),
                );
            });
            c
        });
        if rescan {
            self.refresh_local_shells();
        }
        if local_changed {
            self.cfg.settings.local = local.clone();
            self.mark_dirty();
        }

        if changed {
            self.cfg.settings.terminal = t.clone();
            self.mark_dirty();
            for tab in &mut self.tabs {
                tab.term.vt.grid.set_scrollback_limit(t.scrollback);
                // 这些是每帧都要读的，改完立刻同步到已存在的终端，
                // 不用等重开标签才生效。
                tab.term.vt.grid.auto_scroll = t.auto_scroll;
                tab.term.invalidate();
            }
        }
    }

    // ---------------------------------------------------------- 连接

    fn page_ssh(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let pal = skin.pal.clone();
        let mut s = self.cfg.settings.ssh.clone();

        let mut changed = sec(ui, skin, "默认值", w, |ui| {
            let mut c = false;
            ui.horizontal(|ui| {
                ui.label(WidgetText::from("默认端口").color(pal.text_dim).size(prism::text::FOOTNOTE));
                let mut port = s.default_port as i32;
                let slot = crate::ui::field_slot(ui, skin, 110.0, 30.0);
                if ui.put(slot, egui::DragValue::new(&mut port).range(1..=65535)).changed() {
                    s.default_port = port as u16;
                    c = true;
                }
            });
            c |= text_row(ui, skin, "默认用户名", &mut s.default_user, (w - 80.0) * 0.5, true);
            c |= text_row(ui, skin, "TERM", &mut s.term, (w - 80.0) * 0.5, true);
            c |= text_row(ui, skin, "LANG", &mut s.locale, (w - 80.0) * 0.5, true);
            c |= chk(ui, "关闭已连接标签前确认", &mut s.warn_on_close);
            c
        });

        changed |= sec(ui, skin, "性能与保活", w, |ui| {
            let mut c = chk(ui, "关闭 Nagle（命令回显更跟手）", &mut s.nodelay);
            let mut ka = s.keepalive_secs as f32;
            c |= sld(ui, skin, "保活间隔", &mut ka, 0.0..=300.0, |v| if v < 1.0 { "关闭".to_string() } else { format!("{v:.0} s") });
            s.keepalive_secs = ka as u64;
            let mut to = s.connect_timeout_secs as f32;
            c |= sld(ui, skin, "连接超时", &mut to, 3.0..=120.0, |v| format!("{v:.0} s"));
            s.connect_timeout_secs = to as u64;
            ui.label(WidgetText::from("以上设置对新建连接生效。").color(pal.text_faint).size(prism::text::CAPTION2));
            c
        });

        changed |= sec(ui, skin, "主机密钥与凭据", w, |ui| {
            let names = ["首次询问", "自动记录", "严格拒绝"];
            let cur = match s.host_key_mode {
                HostKeyMode::Ask => 0,
                HostKeyMode::AutoAdd => 1,
                HostKeyMode::Strict => 2,
            };
            let mut c = false;
            if let Some(i) = chrome::segmented(ui, Id::unique("hk"), &names, cur, skin) {
                s.host_key_mode = match i {
                    0 => HostKeyMode::Ask,
                    1 => HostKeyMode::AutoAdd,
                    _ => HostKeyMode::Strict,
                };
                c = true;
            }
            c |= text_row(ui, skin, "known_hosts（留空 = ~/.ssh/known_hosts）", &mut s.known_hosts, w - 70.0, true);
            c |= chk(ui, "校验主机密钥（关闭后不再弹指纹确认，仅建议在受控内网使用）", &mut s.verify_host_keys);
            if !s.verify_host_keys {
                // 这个开关会在 check_server_key 最顶端直接 return，
                // 于是上面的「主机密钥模式」整个失效，连「密钥已变更」的中间人告警也不报了。
                // 之前 UI 上毫不提示，用户以为两种设置互相独立。
                ui.label(
                    WidgetText::from("注意：关闭校验后，上面的「主机密钥模式」不再起作用，known_hosts 不查也不写，服务器密钥被替换时不会有任何警告。")
                        .color(pal.err)
                        .size(prism::text::CAPTION2),
                );
            }
            ui.label(
                WidgetText::from(format!(
                    "当前文件：{}  ·  口令存储：{}",
                    default_known_hosts().display(),
                    crate::win::secret_backend_label()
                ))
                .color(pal.text_faint)
                .size(prism::text::CAPTION2),
            );
            c
        });

        if changed {
            self.cfg.settings.ssh = s;
            self.mark_dirty();
        }

        sec(ui, skin, "文件位置", w, |ui| {
            ui.label(WidgetText::from(format!("配置文件：{}", config_path().display())).color(pal.text));
            ui.label(WidgetText::from(format!("日志文件：{}", config_dir().join("fasterssh.log").display())).color(pal.text_dim).size(prism::text::CAPTION2));
        });
    }

    // ---------------------------------------------------------- 关于

    fn page_about(&mut self, ui: &mut Ui, skin: &Skin, w: f32) {
        let pal = skin.pal.clone();
        sec(ui, skin, "关于", w, |ui| {
            ui.label(WidgetText::from(format!("FasterSSH v{}", env!("CARGO_PKG_VERSION"))).size(prism::text::CALLOUT).color(pal.text_strong));
            ui.label(
                WidgetText::from("纯 Rust 实现：russh 负责 SSH 协议与 PTY，vte 负责终端仿真，egui + glow 负责渲染。")
                    .color(pal.text_dim)
                    .size(prism::text::CAPTION),
            );
            ui.add_space(8.0);
            ui.label(WidgetText::from("快捷键").color(pal.text_strong).size(prism::text::FOOTNOTE));
            // 以前这里手写 "Ctrl+T / Ctrl+W"，而真实默认是 Ctrl-Shift-T/-W，
            // 用户照提示按键没反应。改成直接从热键表取，永远不会和实现脱钩。
            let hk = self.hotkeys.clone();
            let show = [
                ("app:new-tab", "新建标签"),
                ("app:close-tab", "关闭标签"),
                ("app:next-tab", "下一个标签"),
                ("app:toggle-sidebar", "显示 / 隐藏会话栏"),
                ("app:search", "终端内搜索"),
                ("app:increase-font", "放大终端字体"),
                ("app:reconnect", "重新连接"),
                ("app:quick-connect", "配置文件选择器"),
                ("app:command-selector", "命令选择器"),
                ("app:split-right", "分屏：拆到右边"),
                ("app:pane-maximize", "最大化当前面板"),
                ("app:preferences", "打开设置"),
            ];
            let mut items: Vec<(String, String)> = Vec::new();
            for (id, label) in show {
                let keys = crate::hotkeys::bindings_of(&hk, id);
                if keys.is_empty() {
                    continue;
                }
                items.push((keys.join("  /  "), label.to_string()));
            }
            items.push(("Ctrl+Shift+C / V".to_string(), "复制 / 粘贴（终端内）".to_string()));
            items.push(("右键".to_string(), "终端上下文菜单".to_string()));
            for (k, v) in &items {
                ui.horizontal(|ui| {
                    ui.label(WidgetText::from(k.clone()).color(pal.accent).size(prism::text::CAPTION).monospace());
                    ui.label(WidgetText::from(v.clone()).color(pal.text_dim).size(prism::text::CAPTION));
                });
            }
            ui.add_space(8.0);
            ui.label(
                WidgetText::from(format!(
                    "界面模式：{}  ·  终端能力：SGR 256/真彩、DECSCUSR、括号粘贴、SGR 鼠标上报、OSC 7/52",
                    if self.skin.pal.dark { "深色" } else { "浅色" }
                ))
                .color(pal.text_faint)
                .size(prism::text::CAPTION2),
            );
        });
    }
}

#[allow(dead_code)]
fn _keep(pos: Pos2) {
    let _ = pos;
}
