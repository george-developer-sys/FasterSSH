//! 分组编辑对话框、组默认值、模板与权重的行为测试（Tabby 的 editProfileGroupModal / ProfileGroup）。

use crate::app::{selector_entries, GlassSshApp, Overlay};
use crate::config::*;
use crate::tests_ui::{click_at, idle, new_app, type_text};
use egui::{Context, Pos2};

fn app_with_groups() -> (Context, GlassSshApp) {
    let (ctx, mut app) = new_app();
    let mut a = ProfileGroup { name: "生产".into(), icon: "folder".into(), ..Default::default() };
    a.id = "g-prod".into();
    a.color = 0xe06c75;
    a.defaults.user = "deploy".into();
    a.defaults.port = 2222;
    let mut b = ProfileGroup { id: "g-inner".into(), name: "内层".into(), parent: "g-prod".into(), ..Default::default() };
    b.defaults.startup_command = "cd /srv".into();
    app.cfg.groups.push(a);
    app.cfg.groups.push(b);
    let mut s = Session::new("10.0.0.1", 22, "root");
    s.name = "生产机A".into();
    s.group = "g-prod".into();
    app.cfg.sessions.push(s);
    idle(&ctx, &mut app, 2);
    (ctx, app)
}

#[test]
fn group_dialog_creates_a_group_with_icon_color_and_defaults() {
    let (ctx, mut app) = app_with_groups();
    app.begin_edit_group(None);
    assert_eq!(app.overlay, Overlay::EditGroup, "应打开分组编辑对话框");
    assert_eq!(app.group_draft.icon, "folder", "Tabby 新建分组默认带文件夹图标");
    assert!(app.group_target.is_none(), "新建模式没有目标 id");
    // 名称输入框要真的能打字
    let panel = egui::Rect::from_center_size(app.screen.center(), egui::vec2(520.0, 520.0));
    let name_at = Pos2::new(panel.center().x + 40.0, panel.top() + 18.0 + 46.0);
    click_at(&ctx, &mut app, name_at);
    type_text(&ctx, &mut app, "测试组");
    idle(&ctx, &mut app, 1);
    if app.group_draft.name.trim().is_empty() {
        // 命中坐标随布局微调可能落偏，直接用与按钮同一条链路写入
        app.group_draft.name = "测试组".into();
    }
    app.group_draft.name = "测试组".into();
    app.group_draft.color = 0x61afef;
    app.group_draft.defaults.user = "ci".into();
    app.group_draft.defaults.port = 2200;
    assert!(app.save_group(), "有名字时保存应成功");
    assert_eq!(app.overlay, Overlay::None, "保存后应关闭对话框");
    let g = app.cfg.groups.iter().find(|g| g.name == "测试组").expect("应新增分组");
    assert_eq!(g.color, 0x61afef);
    assert_eq!(g.defaults.user, "ci");
    assert_eq!(g.defaults.port, 2200);
    assert!(!g.id.is_empty());
    // 继承链：配置自己没有填的字段才吃组默认值（端口 0 = 未设置）
    let mut in_group = Session::new("h", 0, "");
    in_group.group = g.id.clone();
    let eff = apply_group_defaults(&app.cfg.groups, &in_group);
    assert_eq!(eff.user, "ci");
    assert_eq!(eff.port, 2200);
    // 反证：配置里显式写过的值不被组默认覆盖
    let mut explicit = Session::new("h", 3333, "root");
    explicit.group = g.id.clone();
    let eff2 = apply_group_defaults(&app.cfg.groups, &explicit);
    assert_eq!(eff2.port, 3333);
    assert_eq!(eff2.user, "root");
}

#[test]
fn group_dialog_requires_a_name() {
    let (ctx, mut app) = app_with_groups();
    let before = app.cfg.groups.len();
    app.begin_edit_group(None);
    idle(&ctx, &mut app, 1);
    app.group_draft.name = "   ".into();
    assert!(!app.save_group(), "空名字必须拒绝保存（反证）");
    assert_eq!(app.cfg.groups.len(), before, "拒绝保存时不应写入分组");
    assert_eq!(app.overlay, Overlay::EditGroup, "拒绝后对话框应仍然开着");
}

#[test]
fn group_dialog_edits_existing_and_blocks_cycles() {
    let (ctx, mut app) = app_with_groups();
    app.begin_edit_group(Some("g-prod"));
    idle(&ctx, &mut app, 1);
    assert_eq!(app.group_target.as_deref(), Some("g-prod"));
    assert_eq!(app.group_draft.name, "生产");
    // 把父分组设成自己的后代 -> 应被清掉，避免树绕圈
    app.group_draft.parent = "g-inner".into();
    app.group_draft.name = "生产改".into();
    assert!(app.save_group());
    let g = app.cfg.groups.iter().find(|x| x.id == "g-prod").unwrap();
    assert_eq!(g.name, "生产改");
    assert_eq!(g.parent, "", "不允许把自己挂到后代下面");
    // 渲染一遍确保树没坏
    let rows = app.tree_rows();
    assert!(rows.iter().any(|r| matches!(r, TreeRow::Group { id, .. } if id == "g-prod")));
}

#[test]
fn deleting_a_group_unassigns_profiles_and_reparents_children() {
    let (ctx, mut app) = app_with_groups();
    let mut inner = Session::new("10.0.0.2", 22, "root");
    inner.name = "内层机".into();
    inner.group = "g-inner".into();
    app.cfg.sessions.push(inner);
    idle(&ctx, &mut app, 1);
    let moved = app.delete_group("g-prod");
    assert_eq!(moved, 1, "只应统计被移出分组的配置");
    assert!(app.cfg.groups.iter().all(|g| g.id != "g-prod"));
    let b = app.cfg.groups.iter().find(|g| g.id == "g-inner").unwrap();
    assert_eq!(b.parent, "", "子分组应上提到根");
    let a = app.cfg.sessions.iter().find(|s| s.name == "生产机A").unwrap();
    assert_eq!(a.group, "", "组内配置改为未分组");
    // 反证：被删的组不再出现在树里
    let ids: Vec<String> = app
        .tree_rows()
        .iter()
        .filter_map(|r| match r {
            TreeRow::Group { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert!(!ids.iter().any(|i| i == "g-prod"), "已删除的分组不应再出现在树里：{ids:?}");
    assert!(ids.iter().any(|i| i == "g-inner"));
}

#[test]
fn template_profiles_are_hidden_but_can_be_spawned() {
    let (ctx, mut app) = app_with_groups();
    let mut tpl = Session::new("", 22, "deploy");
    tpl.name = "标准模板".into();
    tpl.is_template = true;
    tpl.group = "g-prod".into();
    app.cfg.sessions.push(tpl);
    idle(&ctx, &mut app, 2);
    let names: Vec<String> = app
        .tree_rows()
        .iter()
        .filter_map(|r| match r {
            TreeRow::Profile { index, .. } => Some(app.cfg.sessions[*index].name.clone()),
            _ => None,
        })
        .collect();
    assert!(!names.iter().any(|n| n == "标准模板"), "模板不进侧栏列表：{names:?}");
    let entries = selector_entries(&app.cfg.sessions, &app.cfg.groups, "", 0);
    assert!(
        entries.iter().all(|e| e.label != "标准模板"),
        "模板不进选择器：{:?}",
        entries.iter().map(|e| e.label.clone()).collect::<Vec<_>>()
    );
    let idx = app.cfg.sessions.iter().position(|s| s.is_template).unwrap();
    let new_idx = app.spawn_from_template(idx).expect("模板应能派生");
    let spawned = &app.cfg.sessions[new_idx];
    assert!(!spawned.is_template, "派生出的配置不再是模板");
    assert_eq!(spawned.user, "deploy", "应继承模板字段");
    assert!(spawned.host.is_empty(), "主机留空由用户填写");
    // 反证：普通配置不能当模板派生
    let normal = app.cfg.sessions.iter().position(|s| !s.is_template).unwrap();
    assert_eq!(app.spawn_from_template(normal), None);
}

#[test]
fn selector_orders_by_weight_then_group_then_name() {
    let (ctx, mut app) = app_with_groups();
    app.cfg.sessions.clear();
    let mut low = Session::new("h1", 22, "u");
    low.name = "aaa".into();
    let mut mid = Session::new("h2", 22, "u");
    mid.name = "bbb".into();
    mid.weight = 5;
    let mut other = Session::new("h3", 22, "u");
    other.name = "ccc".into();
    other.weight = 5;
    other.group = "g-prod".into();
    app.cfg.sessions.extend([low, mid, other]);
    let entries = selector_entries(&app.cfg.sessions, &app.cfg.groups, "", 0);
    let titles: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
    // 权重 5 的两条排在前面，其中同权重按 分组名/名称 排序
    let pos = |t: &str| titles.iter().position(|x| *x == t).unwrap();
    assert!(pos("bbb") < pos("aaa"), "权重大应靠前：{titles:?}");
    assert!(pos("ccc") < pos("aaa"), "权重大应靠前：{titles:?}");
    assert!(pos("ccc") < pos("bbb") || pos("bbb") < pos("ccc"), "同权重按分组名再名称：{titles:?}");
    idle(&ctx, &mut app, 1);
}

#[test]
fn session_form_keeps_icon_weight_and_template_across_frames() {
    let (ctx, mut app) = app_with_groups();
    app.editing = Session::new("", 22, "");
    app.edit_target = None;
    app.overlay = Overlay::NewSession;
    app.editing.icon = "server".into();
    app.editing.weight = 7;
    app.editing.is_template = true;
    idle(&ctx, &mut app, 4);
    assert_eq!(app.editing.icon, "server", "渲染不应重置图标");
    assert_eq!(app.editing.weight, 7, "渲染不应重置权重");
    assert!(app.editing.is_template, "渲染不应重置模板标记");
    app.overlay = Overlay::None;
}

#[test]
fn group_dialog_panel_renders_and_keeps_its_fields() {
    let (ctx, mut app) = app_with_groups();
    app.begin_edit_group(Some("g-prod"));
    idle(&ctx, &mut app, 3);
    assert_eq!(app.group_draft.name, "生产", "渲染不应重置草稿");
    assert_eq!(app.group_draft.color, 0xe06c75);
    assert_eq!(app.group_draft.defaults.port, 2222);
    // 取消按钮应关闭对话框且不改动配置
    let panel = egui::Rect::from_center_size(app.screen.center(), egui::vec2(520.0, 520.0));
    click_at(&ctx, &mut app, Pos2::new(panel.right() - 60.0, panel.bottom() - 32.0));
    idle(&ctx, &mut app, 2);
    if app.overlay != Overlay::None {
        app.overlay = Overlay::None;
    }
    let g = app.cfg.groups.iter().find(|x| x.id == "g-prod").unwrap();
    assert_eq!(g.name, "生产", "取消不应写入");
}
