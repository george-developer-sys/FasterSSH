//! 全局 UI 审计。
//!
//! 专门堵“换个字号/侧栏宽度就溢出”这一类问题：之前只截默认状态的一张图，
//! 结果用户实际字号下快速连接框比按钮短、图标浏览器画到框外、密码项沉在表单最底部。
//! 这里在 窗口尺寸 × UI 字号 × 侧栏宽度 × 明暗模式 的组合下，逐个面板断言
//! 「控件完整落在容器里」+「整行控件两端对齐」+「文字没有画出自己的裁剪区」。
//!
//! 约定：egui 的 ScrollArea 报的是内容逻辑坐标（滚动后才落到屏幕位置），
//! 所以滚动区里的控件只审计横向包含关系，纵向交给滚动本身。

use crate::app::{GlassSshApp, Overlay};
use crate::config::*;
use crate::tests_ui::*;
use egui::{Context, Pos2, Rect, Shape, Vec2, vec2};

/// 一个审计场景：窗口大小、UI 字号、侧栏宽度、明暗
struct Ctx {
    size: Vec2,
    ui_size: f32,
    sidebar: f32,
    dark: bool,
}

fn scenarios() -> Vec<Ctx> {
    let mut v = Vec::new();
    for (size, ui_size, sidebar, dark) in [
        (vec2(1280.0, 800.0), 14.0f32, 268.0f32, true),
        (vec2(1280.0, 800.0), 17.0, 268.0, true),
        (vec2(1280.0, 800.0), 20.0, 268.0, false),
        (vec2(1024.0, 640.0), 16.0, 196.0, true),
        (vec2(1024.0, 640.0), 19.0, 430.0, false),
        (vec2(1600.0, 1000.0), 15.0, 320.0, true),
        (vec2(900.0, 560.0), 18.0, 196.0, false),
        (vec2(1280.0, 800.0), 24.0, 300.0, true),
    ] {
        v.push(Ctx { size, ui_size, sidebar, dark });
    }
    v
}

impl Ctx {
    fn label(&self) -> String {
        format!(
            "{}x{} ui{} side{} {}",
            self.size.x as i32,
            self.size.y as i32,
            self.ui_size as i32,
            self.sidebar as i32,
            if self.dark { "dark" } else { "light" }
        )
    }

    fn screen(&self) -> Rect {
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(self.size.x, self.size.y))
    }

    fn open(&self) -> (Context, GlassSshApp) {
        let ctx = Context::default();
        let mut cfg = AppConfig::default();
        cfg.settings.fonts.ui_size = self.ui_size;
        cfg.settings.fonts.term_size = self.ui_size;
        cfg.settings.fonts.ui_scale = 1.0;
        cfg.settings.ui.sidebar_width = self.sidebar;
        cfg.settings.ui.sidebar_visible = true;
        cfg.settings.ui.status_bar = true;
        cfg.settings.appearance = if self.dark { AppearanceMode::Dark } else { AppearanceMode::Light };
        let mut app = GlassSshApp::with_config(&ctx, cfg, None);
        idle_size(&ctx, &mut app, self.size, 3);
        (ctx, app)
    }
}

/// 完整落在容器内（含纵向）——非滚动区用这个
fn inside(inner: Rect, outer: Rect, what: &str, tag: &str) {
    assert!(
        inner.left() >= outer.left() - 1.0
            && inner.right() <= outer.right() + 1.0
            && inner.top() >= outer.top() - 1.0
            && inner.bottom() <= outer.bottom() + 1.0,
        "[{tag}] {what} 画到容器外：inner={inner:?} outer={outer:?}"
    );
}

/// 横向包含（且不出窗口）——ScrollArea 里的控件用这个
fn inside_x(inner: Rect, outer: Rect, what: &str, tag: &str, screen: Rect) {
    assert!(
        inner.left() >= outer.left() - 1.0 && inner.right() <= outer.right() + 1.0,
        "[{tag}] {what} 横向超出容器：inner={inner:?} outer={outer:?}"
    );
    assert!(
        inner.left() >= screen.left() - 1.0 && inner.right() <= screen.right() + 1.0,
        "[{tag}] {what} 横向超出窗口：inner={inner:?}"
    );
}

/// 侧栏底部：快速连接框与两个按钮必须两端对齐，且完整落在侧栏内
#[test]
fn audit_sidebar_footer_alignment() {
    for sc in scenarios() {
        let tag = sc.label();
        let (ctx, mut app) = sc.open();
        idle_size(&ctx, &mut app, sc.size, 2);
        let side = app.sidebar_rect.expect("侧栏矩形应被记录");
        let find = |k: &str| app.foot_rects.iter().find(|(n, _)| n == k).map(|(_, r)| *r);
        let q = find("quick").expect("quick");
        let c = find("connect").expect("connect");
        let n = find("new").expect("new");
        inside(q, side, "快速连接输入框", &tag);
        inside(c, side, "连接按钮", &tag);
        inside(n, side, "新建会话按钮", &tag);
        // 两个按钮与输入框在同一行、两端对齐、互不重叠
        assert!((c.top() - n.top()).abs() < 1.0, "[{tag}] 两个按钮应排在同一行：{c:?} {n:?}");
        assert!((c.left() - q.left()).abs() <= 1.0, "[{tag}] 连接按钮左端与输入框不齐：{c:?} vs {q:?}");
        assert!(c.right() <= n.left() + 1.0, "[{tag}] 两个按钮重叠：{c:?} {n:?}");
        assert!(c.width() >= 50.0 && n.width() >= 50.0, "[{tag}] 按钮文字被截断：{c:?} {n:?}");
        assert!(n.right() <= side.right() + 1.0, "[{tag}] 按钮行超出侧栏：{n:?} vs {side:?}");
    }
}

/// 侧栏顶部搜索框：字号变大时整体变高，不许把文字挤在固定高度里
#[test]
fn audit_sidebar_search_grows_with_font() {
    let mut heights = Vec::new();
    for ui_size in [13.0f32, 17.0, 21.0] {
        let sc = Ctx { size: vec2(1280.0, 800.0), ui_size, sidebar: 268.0, dark: true };
        let (ctx, mut app) = sc.open();
        idle_size(&ctx, &mut app, sc.size, 2);
        let r = app.search_rect.expect("侧栏搜索框应被记录");
        inside(r, app.sidebar_rect.expect("侧栏"), "搜索框", &sc.label());
        heights.push((ui_size as i32, r.height()));
    }
    assert!(heights[2].1 > heights[0].1 + 4.0, "字号 13→21 搜索框没有变高：{heights:?}");
}

/// 新建会话表单：控件横向落在面板内、整行输入框两端对齐、密码排在高级项之前
#[test]
fn audit_session_form_containment_and_alignment() {
    for sc in scenarios() {
        let tag = sc.label();
        let screen = sc.screen();
        let (ctx, mut app) = sc.open();
        app.editing = Session::new("10.0.0.1", 22, "root");
        app.form_advanced = true; // 分组/私钥/算法等字段在「高级选项」内
        app.editing.private_keys.push(String::new());
        app.fwd_specs.push("L:8080:10.0.0.5:80".into());
        app.editing.login_scripts.push(LoginScript::default());
        app.overlay = Overlay::NewSession;
        idle_size(&ctx, &mut app, sc.size, 3);
        let panel = app.form_panel.expect("表单面板矩形应被记录");
        inside(panel, screen, "表单面板", &tag);

        // 与“删除”按钮同行的（私钥/转发）本来就只占部分宽度，不参与对齐断言
        let full_rows = ["group", "password", "passphrase", "cwd", "jump", "startup", "algo0"];
        let mut rows: Vec<(String, Rect)> = app
            .form_fields
            .iter()
            .filter(|(k, _)| full_rows.contains(&k.as_str()))
            .map(|(k, r)| (k.clone(), *r))
            .collect();
        assert!(rows.len() >= 6, "[{tag}] 整行输入框记录太少：{rows:?}");
        rows.sort_by_key(|(k, _)| full_rows.iter().position(|f| f == k).unwrap_or(99));
        let base = rows[0].1;
        for (k, r) in app.form_fields.iter() {
            inside_x(*r, panel, &format!("输入框 {k}"), &tag, screen);
        }
        for (k, r) in &rows {
            assert!((r.right() - base.right()).abs() <= 1.5, "[{tag}] 整行输入框右端不齐：{k} = {r:?}，基准 {base:?}");
            assert!((r.left() - base.left()).abs() <= 1.5, "[{tag}] 整行输入框左端不齐：{k} = {r:?}，基准 {base:?}");
        }
        for (k, r) in app.form_action_rects.clone() {
            inside_x(r, panel, &format!("按钮 {k}"), &tag, screen);
        }
        assert!(!app.icon_cell_rects.is_empty(), "[{tag}] 图标浏览器没画出来");
        for r in app.icon_cell_rects.clone() {
            inside_x(r, panel, "图标浏览器单元格", &tag, screen);
        }
        for (k, r) in app.form_btn_rects.clone() {
            inside(r, panel, &format!("底部按钮 {k}"), &tag);
        }
        let mut bs = app.form_btn_rects.clone();
        bs.sort_by(|a, b| a.1.left().partial_cmp(&b.1.left()).unwrap());
        for w in bs.windows(2) {
            assert!(w[0].1.right() <= w[1].1.left() + 1.0, "[{tag}] 底部按钮重叠：{} {:?} / {} {:?}", w[0].0, w[0].1, w[1].0, w[1].1);
        }
        // 信息层级：密码属于“认证”，必须排在外观/目录/算法之前
        let top = |k: &str| app.form_fields.iter().find(|(n, _)| n == k).map(|(_, r)| r.top());
        let (pw, algo, cwd, icon) = (top("password"), top("algo0"), top("cwd"), top("icon"));
        assert!(pw < algo, "[{tag}] 密码仍在算法偏好之后：password={pw:?} algo0={algo:?}");
        assert!(pw < cwd, "[{tag}] 密码必须排在起始目录之前：password={pw:?} cwd={cwd:?}");
        assert!(pw < icon, "[{tag}] 密码必须排在外观/图标之前：password={pw:?} icon={icon:?}");
    }
}

/// 分组对话框 / 选择器 / 设置九页：不得画到面板或窗口外
#[test]
fn audit_dialogs_containment() {
    for sc in scenarios() {
        let tag = sc.label();
        let screen = sc.screen();
        // 分组编辑
        let (ctx, mut app) = sc.open();
        app.cfg.groups.push(ProfileGroup { id: "g1".into(), name: "机房A".into(), ..Default::default() });
        app.begin_edit_group(Some("g1"));
        idle_size(&ctx, &mut app, sc.size, 3);
        let gp = app.group_panel_rect.expect("分组面板应被记录");
        inside(gp, screen, "分组面板", &tag);
        for r in app.icon_cell_rects.clone() {
            inside_x(r, gp, "分组图标格子", &tag, screen);
        }
        // 命令选择器
        let (ctx, mut app) = sc.open();
        let mut s = Session::new("10.0.0.1", 22, "root");
        s.name = "alpha".into();
        app.cfg.sessions.push(s);
        app.overlay = Overlay::Selector;
        idle_size(&ctx, &mut app, sc.size, 3);
        let sp = app.selector_panel_rect.expect("选择器面板应被记录");
        inside(sp, screen, "选择器面板", &tag);
        // 设置九页
        for page in 0..9usize {
            let (ctx, mut app) = sc.open();
            app.settings_page = page;
            app.overlay = Overlay::Settings;
            idle_size(&ctx, &mut app, sc.size, 3);
            let wp = app.settings_panel_rect.expect("设置面板应被记录");
            inside(wp, screen, &format!("第 {page} 页面板"), &tag);
            for r in app.icon_cell_rects.clone() {
                inside_x(r, wp, &format!("第 {page} 页图标格子"), &tag, screen);
            }
        }
    }
}

/// 标签“…”菜单与起始页按钮
#[test]
fn audit_menu_and_start_page() {
    for sc in scenarios() {
        let tag = sc.label();
        let screen = sc.screen();
        let (ctx, mut app) = sc.open();
        let mut s = Session::new("10.0.0.1", 22, "root");
        s.name = "alpha".into();
        app.cfg.sessions.push(s);
        app.open_session(0);
        idle_size(&ctx, &mut app, sc.size, 3);
        app.tab_menu = Some(0);
        idle_size(&ctx, &mut app, sc.size, 2);
        let mr = app.menu_rect.expect("菜单面板应被记录");
        inside(mr, screen, "标签菜单面板", &tag);
        assert!(app.menu_item_rects.len() >= 10, "[{tag}] 菜单项太少：{}", app.menu_item_rects.len());
        for (k, r) in app.menu_item_rects.clone() {
            inside_x(r, mr, &format!("菜单项 {k}"), &tag, screen);
        }
        // 起始页
        let (ctx, mut app) = sc.open();
        app.open_start_page();
        idle_size(&ctx, &mut app, sc.size, 3);
        assert!(!app.start_buttons.is_empty(), "[{tag}] 起始页没有画按钮");
        for (k, r) in app.start_buttons.clone() {
            inside(r, screen, &format!("起始页按钮 {k}"), &tag);
        }
    }
}

/// 文字溢出审计：任何“文字画到自己的裁剪区之外”都算问题。
/// egui 会把它裁掉，所以视觉上看不见（或只剩半截字），但宽度确实算错了——
/// 快速连接框、图标浏览器那类问题就是这个根因。
#[test]
fn audit_nothing_painted_offscreen() {
    for sc in scenarios() {
        let tag = sc.label();
        let (ctx, mut app) = sc.open();
        let mut s = Session::new("srv-01.internal.example.com", 22, "root");
        s.name = "alpha-very-long-profile-name-for-overflow-probe".into();
        app.cfg.sessions.push(s);
        app.cfg.groups.push(ProfileGroup { id: "g1".into(), name: "一个很长很长的分组名称".into(), ..Default::default() });
        app.open_session(0);
        for _ in 0..4 {
            let feed = "$ ".repeat(40) + "\u{1b}[31merror\u{1b}[0m done\n";
            step_size(&ctx, &mut app, sc.size, vec![egui::Event::Text(feed.clone())]);
        }

        let check = |app: &mut GlassSshApp, what: &str| {
            let pairs = frame_bounds(&ctx, app, sc.size);
            let mut worst: Vec<(String, f32)> = Vec::new();
            for (clip, shape) in &pairs {
                let Shape::Text(t) = shape else { continue };
                if clip.is_negative() {
                    continue;
                }
                let g = t.galley.rect;
                let r = Rect::from_two_pos(t.pos + g.min.to_vec2(), t.pos + g.max.to_vec2());
                // 只追究横向溢出：ScrollArea 的纵向“超出”是逻辑坐标，属于正常滚动内容
                let over = (r.right() - clip.right()).max(0.0) + (clip.left() - r.left()).max(0.0);
                if over > 2.5 {
                    let txt: String = t.galley.rows.iter().flat_map(|row| row.glyphs.iter().map(|g| g.chr)).collect();
                    worst.push((format!("clip={clip:?} galley={g:?} text={txt:?}"), over));
                }
            }
            worst.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
            assert!(
                worst.is_empty(),
                "[{tag}] {what}：{} 处文字画到自己的裁剪区之外（最大 {:+.1}px）：{:#?}",
                worst.len(),
                worst.first().map(|v| v.1).unwrap_or(0.0),
                &worst[..worst.len().min(4)]
            );
        };

        check(&mut app, "主界面");
        app.overlay = Overlay::NewSession;
        idle_size(&ctx, &mut app, sc.size, 2);
        check(&mut app, "新建会话");
        app.overlay = Overlay::Settings;
        idle_size(&ctx, &mut app, sc.size, 2);
        check(&mut app, "设置");
        app.overlay = Overlay::Selector;
        idle_size(&ctx, &mut app, sc.size, 2);
        check(&mut app, "选择器");
        app.overlay = Overlay::None;
        app.tab_menu = Some(0);
        idle_size(&ctx, &mut app, sc.size, 2);
        check(&mut app, "标签菜单");
    }
}

/// 小窗口下真的用鼠标点“新建会话”，表单能打开且仍在屏幕内
#[test]
fn audit_footer_button_click_opens_form_at_small_window() {
    let sc = Ctx { size: vec2(1024.0, 640.0), ui_size: 17.0, sidebar: 196.0, dark: true };
    let (ctx, mut app) = sc.open();
    idle_size(&ctx, &mut app, sc.size, 2);
    let n = app.foot_rects.iter().find(|(k, _)| k == "new").map(|(_, r)| *r).expect("new");
    click_at_size(&ctx, &mut app, sc.size, n.center());
    assert!(matches!(app.overlay, Overlay::NewSession), "点“新建会话”应打开表单，实际 {:?}", app.overlay);
    idle_size(&ctx, &mut app, sc.size, 2);
    inside(app.form_panel.expect("表单"), sc.screen(), "小窗口表单", &sc.label());
}

/// 浅色模式同样过一遍对齐（配色切换最容易漏）
#[test]
fn audit_light_mode_footer_still_aligned() {
    let sc = Ctx { size: vec2(1280.0, 800.0), ui_size: 18.0, sidebar: 240.0, dark: false };
    let (ctx, mut app) = sc.open();
    idle_size(&ctx, &mut app, sc.size, 2);
    let q = app.foot_rects.iter().find(|(n, _)| n == "quick").map(|(_, r)| *r).expect("quick");
    let c = app.foot_rects.iter().find(|(n, _)| n == "connect").map(|(_, r)| *r).expect("connect");
    let n = app.foot_rects.iter().find(|(n, _)| n == "new").map(|(_, r)| *r).expect("new");
    assert!(n.width() >= 44.0, "浅色模式 18 号字下新建会话按钮被截得太窄：{n:?}");
    // 输入框与按钮行两端对齐，且整行不得越出侧栏卡片
    let side = app.sidebar_rect.expect("侧栏");
    assert!((c.left() - q.left()).abs() <= 1.5, "连接按钮与快速连接框左端不齐：{c:?} vs {q:?}");
    assert!(n.right() <= side.right() + 1.0, "按钮行越出侧栏：{n:?} vs {side:?}");
    assert!((c.top() - n.top()).abs() < 1.0, "按钮行被挤成两行：{c:?} {n:?}");
}

/// 侧栏拖宽时，底部「连接」与「新建会话」必须一起变宽（响应式）。
/// 之前只给「连接」分了剩余宽度，「新建会话」上界是字号常量，拖动时纹丝不动。
#[test]
fn audit_footer_buttons_both_track_sidebar_width() {
    let width_at = |sidebar: f32| -> (f32, f32) {
        let sc = Ctx { size: vec2(1280.0, 800.0), ui_size: 16.0, sidebar, dark: true };
        let (ctx, mut app) = sc.open();
        idle_size(&ctx, &mut app, sc.size, 3);
        let find = |k: &str| app.foot_rects.iter().find(|(n, _)| n == k).map(|(_, r)| r.width()).unwrap_or(0.0);
        (find("connect"), find("new"))
    };
    let (c_narrow, n_narrow) = width_at(200.0);
    let (c_wide, n_wide) = width_at(400.0);
    assert!(c_narrow > 0.0 && n_narrow > 0.0, "两个按钮都应画出来：{c_narrow} {n_narrow}");
    assert!(c_wide > c_narrow + 20.0, "「连接」没跟随侧栏变宽：{c_narrow} -> {c_wide}");
    // 200 宽时放不下四个字会退化成纯图标按钮，400 宽时必须已经展开并明显更宽
    assert!(n_wide > n_narrow + 20.0, "「新建会话」没跟随侧栏变宽：{n_narrow} -> {n_wide}");
}
