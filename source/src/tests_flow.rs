//! 端到端“日常使用”功能测试。
//!
//! 用 russh 在本机起一个真实 SSH 服务器，然后从界面入口一路点下去：
//! 快速连接 → 输入 ssh 命令 → 点“连接” → 主机密钥/口令弹窗 → 认证成功 →
//! 远端回显进入终端画面 → 敲命令发送 → 断开。
//! 之前只测了各模块的单元行为，没有把这条主链路跑通过，所以“没有连接入口”
//! 这种问题完全没被发现。

use crate::app::{GlassSshApp, Overlay, Prompt};
use crate::config::*;
use crate::ssh::{ConnState, HostKeyAnswer};
use crate::tests_ssh::{start_server, temp};
use crate::tests_ui::{H, W, clear_focus, click_at, grid_ys, idle, step, type_text, key};
use egui::{Context, Modifiers, Pos2};
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn flow_cfg(known: &Path, mode: HostKeyMode) -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.settings.ssh.known_hosts = known.display().to_string();
    cfg.settings.ssh.host_key_mode = mode;
    cfg.settings.ssh.nodelay = true;
    // 默认配置自带一条示例会话，端到端测试要的是干净列表
    cfg.sessions.clear();
    cfg
}

fn flow_app(cfg: AppConfig) -> (Context, GlassSshApp) {
    let ctx = Context::default();
    let app = GlassSshApp::with_config(&ctx, cfg, None);
    (ctx, app)
}

/// 反复渲染直到条件满足；SSH 是异步的，必须真的等一会儿。
fn pump_until<T>(ctx: &Context, app: &mut GlassSshApp, secs: u64, mut cond: impl FnMut(&GlassSshApp) -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        step(ctx, app, vec![]);
        if let Some(v) = cond(app) {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    None
}

fn pump_for(ctx: &Context, app: &mut GlassSshApp, secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        step(ctx, app, vec![]);
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// 回滚区 + 当前屏幕的全部文本，用来断言远端输出真的渲染出来了。
fn screen_text(app: &GlassSshApp, tab: usize) -> String {
    app.tabs[tab]
        .term
        .vt
        .grid
        .text_lines(6000)
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join("\n")
}

fn state_of(app: &GlassSshApp, tab: usize) -> ConnState {
    app.tabs[tab].term.state.clone()
}

fn wait_connected(ctx: &Context, app: &mut GlassSshApp, tab: usize) {
    let got = pump_until(ctx, app, 25, |a| match state_of(a, tab) {
        ConnState::Connected => Some(Ok(())),
        ConnState::Failed(e) => Some(Err(e)),
        _ => None,
    });
    match got {
        Some(Ok(())) => {}
        Some(Err(e)) => panic!("连接失败：{e}"),
        None => panic!(
            "25 秒内没有进入 Connected，当前状态 {:?}，记录错误 {:?}",
            app.tabs[tab].term.state, app.tabs[tab].term.error
        ),
    }
}

/// 在候选点里找到真正触发某个结果的可点击控件。
fn click_until<T>(ctx: &Context, app: &mut GlassSshApp, pts: impl IntoIterator<Item = Pos2>, mut detect: impl FnMut(&mut GlassSshApp) -> Option<T>) -> Option<T> {
    for p in pts {
        click_at(ctx, app, p);
        step(ctx, app, vec![]);
        if let Some(v) = detect(app) {
            return Some(v);
        }
    }
    None
}

fn band_points(x0: f32, x1: f32, dx: f32, ys: &[f32]) -> Vec<Pos2> {
    let mut v = Vec::new();
    for &y in ys {
        let mut x = x0;
        while x <= x1 {
            v.push(Pos2::new(x, y));
            x += dx;
        }
    }
    v
}

// ------------------------------------------------------------------ 主链路

/// 快速连接输入框 → 连接按钮 → 口令弹窗 → 认证成功 → 远端回显 → 敲命令 → 断开。
#[test]
fn flow_quick_connect_to_connected_shell_and_back() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let known = temp("flow-quick-known_hosts");
    let _ = std::fs::remove_file(&known);
    let (ctx, mut app) = flow_app(flow_cfg(&known, HostKeyMode::AutoAdd));
    // 状态栏默认已改为关闭，本用例测的就是它的断开入口
    app.cfg.settings.ui.status_bar = true;
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 1, "启动时只有一个本机终端标签");

    // 1) 找到快速连接输入框并确认它能打字
    let input = format!("ssh tester@127.0.0.1 -p {}", server.port);
    let field = crate::tests_ui::probe_input(
        &ctx,
        &mut app,
        |a| a.quick.clear(),
        |a| !a.quick.is_empty(),
        &[60.0, 120.0, 180.0],
        &grid_ys(640.0, 760.0, 6.0),
    )
    .expect("快速连接输入框必须能点中并输入");

    // 2) 逐字符键入用户实际会写的那串命令
    app.quick.clear();
    clear_focus(&ctx);
    click_at(&ctx, &mut app, field);
    type_text(&ctx, &mut app, &input);
    assert_eq!(app.quick, input, "输入框内容应与键入一致");

    // 3) 点“连接”按钮：必须真的产生一个非预览标签
    // 用记录下来的按钮矩形：状态栏开关会整体挪动页脚，写死 y 必失效
    let connect_at = app
        .foot_rects
        .iter()
        .find(|(k, _)| k == "connect")
        .map(|(_, r)| r.center())
        .expect("应记录侧栏“连接”按钮矩形");
    let opened = click_until(
        &ctx,
        &mut app,
        [connect_at],
        |a| {
            a.overlay = Overlay::None;
            if a.tabs.len() > 1 && !a.tabs[a.active].preview {
                Some(a.active)
            } else {
                None
            }
        },
    );
    let tab = opened.expect("侧栏“连接”按钮必须能发起连接");
    assert!(!app.tabs[tab].preview, "应切到一个真实的会话标签");
    assert_eq!(app.tabs[tab].session.user, "tester", "ssh 语法里的用户要被解析出来");
    assert_eq!(app.tabs[tab].session.port, server.port, "-p 后面的端口要被解析出来");
    assert_eq!(app.tabs[tab].session.host, "127.0.0.1");
    assert!(app.quick.is_empty(), "连接后输入框应清空");

    // 4) 没有保存口令 → 应用要弹出密码框
    let asked = pump_until(&ctx, &mut app, 20, |a| match &a.prompt {
        Some(Prompt::Ask { title, .. }) => Some(title.clone()),
        _ => None,
    });
    assert_eq!(asked.as_deref(), Some("密码认证"), "应弹出密码认证框");

    // 5) 在密码框里打字并通过“确定”提交（保留 worker 给的 respond 通道）
    let pw_field = crate::tests_ui::probe_input(
        &ctx,
        &mut app,
        |a| {
            if let Some(Prompt::Ask { value, .. }) = a.prompt.as_mut() {
                value.clear();
            }
        },
        |a| matches!(&a.prompt, Some(Prompt::Ask { value, .. }) if !value.is_empty()),
        &[500.0, 640.0, 780.0],
        &grid_ys(360.0, 480.0, 8.0),
    )
    .expect("密码框必须能输入");
    if let Some(Prompt::Ask { value, .. }) = app.prompt.as_mut() {
        value.clear();
    }
    click_at(&ctx, &mut app, pw_field);
    type_text(&ctx, &mut app, "secret");

    let committed = click_until(
        &ctx,
        &mut app,
        band_points(420.0, 880.0, 10.0, &[470.0, 480.0, 490.0, 500.0]),
        |a| if a.prompt.is_none() { Some(true) } else { None },
    )
    .expect("密码弹窗里应能点到提交按钮");
    assert!(committed);

    // 6) 认证 → 连接成功 → 服务器横幅渲染进网格
    wait_connected(&ctx, &mut app, tab);
    let shown = pump_until(&ctx, &mut app, 20, |a| {
        let t = screen_text(a, tab);
        if t.contains("hello from test server") {
            Some(t)
        } else {
            None
        }
    })
    .expect("远端横幅应渲染到终端画面");
    assert!(shown.contains("test server"), "输出内容不对：{shown:?}");

    // 7) 在终端里敲命令：字符要发到远端，回显要显示出来
    click_at(&ctx, &mut app, Pos2::new(W * 0.6, H * 0.5));
    step(&ctx, &mut app, vec![egui::Event::Text("ls -la".to_string())]);
    pump_until(&ctx, &mut app, 10, |_a| {
        let s = seen.lock().unwrap();
        if s.windows(6).any(|w| w == b"ls -la") {
            Some(true)
        } else {
            None
        }
    })
    .expect("敲入的命令应发到远端");
    step(&ctx, &mut app, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    step(&ctx, &mut app, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }]);
    pump_until(&ctx, &mut app, 15, |a| {
        let t = screen_text(a, tab);
        if t.contains("echo<ls -la>") {
            Some(t)
        } else {
            None
        }
    })
    .expect("远端回显应出现在终端里");

    // 8) 状态栏的断开按钮真的断开
    let closed = click_until(
        &ctx,
        &mut app,
        band_points(400.0, 1270.0, 20.0, &[H - 14.0, H - 8.0]),
        |a| match state_of(a, a.active) {
            ConnState::Closed => Some(true),
            _ => None,
        },
    );
    assert!(closed.is_some(), "状态栏应有可用的断开入口");
    let _ = known;
}

/// 首次连接未知主机：主机密钥确认框真的出现、真的写入 known_hosts、第二次不再问。
#[test]
fn flow_host_key_prompt_trusts_then_reconnects_without_asking() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("flow-hostkey-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::Ask);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    app.open_session(0);
    let tab = app.active;

    let asked = pump_until(&ctx, &mut app, 20, |a| match &a.prompt {
        Some(Prompt::HostKey { host, port, .. }) => Some((host.clone(), *port)),
        _ => None,
    })
    .expect("AskHostKey 模式下首次连接必须确认主机密钥");
    assert_eq!(asked.0, "127.0.0.1");
    assert_eq!(asked.1, server.port);

    // 从最左边开始扫：右对齐布局里最左的是“保存并信任”
    let answered = click_until(
        &ctx,
        &mut app,
        band_points(400.0, 920.0, 10.0, &[524.0, 512.0, 536.0]),
        |a| if a.prompt.is_none() { Some(true) } else { None },
    )
    .expect("主机密钥弹窗里应能点到按钮");
    assert!(answered);

    wait_connected(&ctx, &mut app, tab);
    pump_until(&ctx, &mut app, 10, |_a| -> Option<()> {
        let txt = std::fs::read_to_string(&known).unwrap_or_default();
        if txt.contains("127.0.0.1") {
            Some(())
        } else {
            None
        }
    })
    .expect("信任后应写入 known_hosts");

    // 第二次连接同一主机：不应再问
    app.disconnect(tab);
    app.close_tab(&ctx, tab);
    idle(&ctx, &mut app, 2);
    app.prompt = None;
    app.open_session(0);
    let tab2 = app.active;
    wait_connected(&ctx, &mut app, tab2);
    assert!(!matches!(app.prompt, Some(Prompt::HostKey { .. })), "已信任的主机不该再弹密钥确认");
    pump_for(&ctx, &mut app, 1);
    assert!(screen_text(&app, tab2).contains("hello from test server"), "重连后应再次拿到远端输出");
}

/// 批量连接多台未信任的主机：确认框只有一格显示位，后到的必须排队，
/// 不能把前一个连同它的 respond 通道一起丢掉（通道一断就等于“拒绝”，连接静默失败）。
#[test]
fn flow_batch_host_key_prompts_queue_instead_of_overwriting() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("flow-batchkey-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::Ask);
    for n in 0..3 {
        let mut s = Session::new("127.0.0.1", server.port, "tester");
        s.name = format!("batch-{n}");
        s.save_password = true;
        let _ = cfg.set_secret(&password_key(&s.id), "secret");
        cfg.sessions.push(s);
    }
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    for i in 0..3 {
        app.open_session(i);
    }

    let pending = |a: &GlassSshApp| -> usize { a.prompt.is_some() as usize + a.prompt_queue.len() };
    pump_until(&ctx, &mut app, 25, |a| if pending(a) == 3 { Some(true) } else { None })
        .expect("三次连接各自的主机密钥确认都要留下，不能互相顶掉");
    assert!(app.prompt.is_some(), "应有一个正在显示，其余排队");

    for _ in 0..12 {
        let taken = app.prompt.take();
        match taken {
            Some(Prompt::HostKey { respond, .. }) => {
                if let Some(tx) = respond {
                    let _ = tx.send(HostKeyAnswer::AcceptAndSave);
                }
            }
            Some(Prompt::Ask { respond, .. }) => {
                if let Some(tx) = respond {
                    let _ = tx.send("secret".to_string());
                }
            }
            None => {}
        }
        pump_for(&ctx, &mut app, 1);
        if app.prompt.is_none() && app.prompt_queue.is_empty() {
            break;
        }
    }
    assert_eq!(pending(&app), 0, "逐个应答后队列应清空");

    let connected = app
        .tabs
        .iter()
        .filter(|t| t.session.name.starts_with("batch-"))
        .filter(|t| t.term.state == ConnState::Connected)
        .count();
    assert_eq!(connected, 3, "三个确认都应答后，三条连接都应成功");
}

/// 会话表单走完整遍：填表 → 保存并连接 → 登录后自动执行命令 → 编辑 → 收藏 → 删除。
#[test]
fn flow_session_form_save_connect_startup_command_and_edit() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let known = temp("flow-form-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);

    // 通过表单新建一个会话（模拟日常：填名称/主机/端口/用户/登录后命令）
    app.editing = Session::new("", 22, "");
    app.edit_target = None;
    app.overlay = Overlay::NewSession;
    idle(&ctx, &mut app, 2);
    app.editing.host = "127.0.0.1".into();
    app.editing.port = server.port;
    app.editing.user = "tester".into();
    app.editing.name = "生产机".into();
    app.editing.startup_command = "uptime".into();
    app.save_editing(true);
    assert_eq!(app.cfg.sessions.len(), 2, "新建后会话列表应多一条");
    let idx = app.cfg.sessions.len() - 1;
    let tab = app.active;
    assert!(!app.tabs[tab].preview, "保存并连接应打开会话标签");

    // 这条会话没存口令，应弹出密码框；在这里代填（另有测试专门验证弹窗里的输入与按钮）
    let asked = pump_until(&ctx, &mut app, 20, |a| match &a.prompt {
        Some(Prompt::Ask { title, .. }) => Some(title.clone()),
        _ => None,
    });
    assert_eq!(asked.as_deref(), Some("密码认证"), "未保存口令时应弹密码框");
    if let Some(Prompt::Ask { respond, .. }) = app.prompt.take() {
        if let Some(tx) = respond {
            let _ = tx.send("secret".to_string());
        }
    }
    wait_connected(&ctx, &mut app, tab);
    // 登录后自动执行的命令应作为键盘输入送进 shell（会话保持可用，不像 exec 那样跑完就断）
    let sent = pump_until(&ctx, &mut app, 15, |_a| {
        let s = seen.lock().unwrap();
        if s.windows(6).any(|w| w == b"uptime") {
            Some(true)
        } else {
            None
        }
    })
    .unwrap_or_else(|| panic!(
        "登录后自动执行的命令应发到远端，实际远端收到 {:?}",
        String::from_utf8_lossy(&seen.lock().unwrap())
    ));
    assert!(sent);
    let out = pump_until(&ctx, &mut app, 15, |a| {
        let t = screen_text(a, tab);
        if t.contains("echo<uptime") {
            Some(t)
        } else {
            None
        }
    })
    .expect("自动执行的命令回显应出现在终端里");
    assert!(out.contains("uptime"));
    assert!(matches!(app.tabs[tab].term.state, ConnState::Connected), "自动命令跑完后会话应仍然连着");

    // 编辑：改名并保存，列表与标签标题都要更新
    let before = app.cfg.sessions[idx].name.clone();
    app.editing = app.cfg.sessions[idx].clone();
    app.edit_target = Some(idx);
    app.editing.name = "生产机-改名".into();
    app.save_editing(false);
    assert_ne!(app.cfg.sessions[idx].name, before);
    assert_eq!(app.cfg.sessions[idx].name, "生产机-改名");
    assert_eq!(app.cfg.sessions[idx].port, server.port, "编辑不应丢端口");
    assert_eq!(app.cfg.sessions[idx].startup_command, "uptime", "编辑不应丢登录后命令");

    // 分组默认值继承（Tabby 的 ProfileGroup.defaults）：会话留空的字段由分组补齐
    app.cfg.groups.push(ProfileGroup {
        id: "g-prod".into(),
        name: "生产".into(),
        defaults: GroupDefaults { user: "deploy".into(), port: 2200, startup_command: "uptime".into(), ..Default::default() },
        ..Default::default()
    });
    app.cfg.sessions[idx].group = "g-prod".into();
    app.cfg.sessions[idx].user.clear();
    app.cfg.sessions[idx].port = 0;
    let eff = app.effective_session(idx).expect("会话应存在");
    assert_eq!(eff.user, "deploy", "用户名应继承分组默认值");
    assert_eq!(eff.port, 2200, "端口应继承分组默认值");
    assert_eq!(eff.startup_command, "uptime", "登录后命令应继承分组默认值");
    assert_eq!(eff.name, "生产机-改名", "已填写的字段不被组默认值覆盖");
    // 树里能看到分组标题
    let titles: Vec<String> = app.tree_rows().into_iter().filter_map(|r| match r {
        crate::config::TreeRow::Group { title, .. } => Some(title),
        _ => None,
    }).collect();
    assert!(titles.contains(&"生产".to_string()), "树里应有分组标题：{titles:?}");

    // 删除
    app.delete_session(idx);
    assert_eq!(app.cfg.sessions.len(), 1, "删除后会话应少一条");
    assert_eq!(app.cfg.sessions[0].host, "127.0.0.1");
}

/// 侧栏搜索过滤 + 点击列表项连接：日常最常用的两个入口。
#[test]
fn flow_sidebar_filter_and_row_click_connects() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("flow-list-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    // 名字决定树内顺序（Tabby：权重 → 分组 → 名称）
    for (name, host, fav) in [("a-web", "127.0.0.1", true), ("b-db", "10.0.0.9", false)] {
        let mut s = Session::new(host, server.port, "tester");
        s.name = name.into();
        s.favorite = fav;
        s.save_password = true;
        let _ = cfg.set_secret(&password_key(&s.id), "secret");
        cfg.sessions.push(s);
    }
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);

    fn hit_names(app: &GlassSshApp) -> Vec<String> {
        app.tree_rows()
            .into_iter()
            .filter_map(|r| match r {
                crate::config::TreeRow::Profile { index, .. } => Some(app.cfg.sessions[index].name.clone()),
                _ => None,
            })
            .collect()
    }

    app.sidebar_query = "db".into();
    assert_eq!(hit_names(&app), vec!["b-db".to_string()], "过滤后应只剩一条（Tabby 的“筛选结果”扁平列表）");
    app.sidebar_query = "不存在".into();
    assert!(hit_names(&app).is_empty());
    app.sidebar_query = String::new();
    assert_eq!(hit_names(&app), vec!["a-web".to_string(), "b-db".to_string()], "无过滤时按名称排序");

    // 点第一行连接（web-01 指向 127.0.0.1，能真的连上）
    // 先按名字过滤：本机终端那一节排在会话上面，不过滤会先命中它
    app.sidebar_query = "a-web".into();
    idle(&ctx, &mut app, 2);
    let connected = click_until(
        &ctx,
        &mut app,
        band_points(30.0, 240.0, 12.0, &grid_ys(150.0, 300.0, 12.0)),
        |a| {
            if a.tabs.iter().any(|t| !t.preview) {
                Some(a.active)
            } else {
                None
            }
        },
    );
    let tab = connected.expect("点击侧栏会话行应发起连接");
    assert_eq!(app.tabs[tab].session.name, "a-web", "应连到被点的那一行");
    wait_connected(&ctx, &mut app, tab);
    pump_until(&ctx, &mut app, 15, |a| {
        if screen_text(a, tab).contains("hello from test server") {
            Some(())
        } else {
            None
        }
    })
    .expect("连接后应看到远端输出");
}

/// 连接失败要给出可读错误，而不是卡住或静默。
#[test]
fn flow_connection_failure_is_reported() {
    let known = temp("flow-fail-known_hosts");
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    // 没人监听的端口
    let mut s = Session::new("127.0.0.1", 1, "tester");
    s.name = s.target();
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    app.open_session(0);
    let tab = app.active;
    let failed = pump_until(&ctx, &mut app, 40, |a| match state_of(a, tab) {
        ConnState::Failed(msg) => Some(msg.clone()),
        _ => None,
    });
    let msg = failed.unwrap_or_else(|| panic!(
        "连不上时应进入 Failed 并带上原因，实际状态 {:?}，错误 {:?}",
        app.tabs[tab].term.state, app.tabs[tab].term.error
    ));
    assert!(!msg.is_empty(), "错误信息不应为空");
    assert!(app.tabs[tab].term.error.is_some(), "终端应记录错误供界面展示");
}

/// 断开后重连（日常“重连”操作）能恢复会话。
#[test]
fn flow_disconnect_then_reconnect() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("flow-reconnect-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    app.open_session(0);
    let tab = app.active;
    wait_connected(&ctx, &mut app, tab);
    app.disconnect(tab);
    assert!(matches!(app.tabs[tab].term.state, ConnState::Closed), "断开后状态应为 Closed");
    app.reconnect();
    wait_connected(&ctx, &mut app, tab);
    pump_until(&ctx, &mut app, 15, |a| {
        if screen_text(a, tab).contains("hello from test server") {
            Some(())
        } else {
            None
        }
    })
    .expect("重连后应重新拿到远端输出");
    assert_eq!(app.tabs[tab].session.host, "127.0.0.1");
}


/// 现场输入的口令在会话勾选“记住密码”时应写入本机安全存储（DPAPI）。
#[test]
fn flow_prompted_password_is_remembered_when_profile_says_so() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("remember-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true; // 勾选记住，但本机还没有存过
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    let id = app.cfg.sessions[0].id.clone();
    assert!(app.cfg.secret(&password_key(&id)).is_none());
    app.open_session(0);
    let tab = app.active;
    pump_until(&ctx, &mut app, 20, |a| if matches!(a.prompt, Some(Prompt::Ask { .. })) { Some(true) } else { None })
        .expect("应询问密码");
    if let Some(Prompt::Ask { respond, .. }) = app.prompt.take() {
        if let Some(tx) = respond {
            let _ = tx.send("secret".to_string());
        }
    }
    wait_connected(&ctx, &mut app, tab);
    pump_until(&ctx, &mut app, 10, |a| a.cfg.secret(&password_key(&id)))
        .expect("勾选记住密码后，现场输入的口令应存入本机");
}

/// 保存的口令被服务器拒绝时，必须删掉本机那一份（Tabby 的 deletePassword）。
#[test]
fn flow_wrong_saved_password_is_forgotten() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("forget-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "wrong-password");
    let id = s.id.clone();
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.cfg.secret(&password_key(&id)).as_deref(), Some("wrong-password"));
    app.open_session(0);
    // 错口令失败后计划会继续到“询问密码”，这里取消询问
    pump_until(&ctx, &mut app, 20, |a| if a.prompt.is_some() { Some(true) } else { None });
    app.prompt = None;
    pump_until(&ctx, &mut app, 25, |a| match a.tabs[a.active].term.state {
        ConnState::Failed(_) => Some(true),
        _ => None,
    })
    .expect("应给出认证失败");
    assert!(app.cfg.secret(&password_key(&id)).is_none(), "被拒绝的保存口令应删除");
}

/// 全程键盘：Ctrl-Shift-E 打开选择器 → 输入名字过滤 → ↓ 选中配置文件 → Enter 连接。
#[test]
fn flow_selector_keyboard_to_connected_session() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("selector-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = "lab-node".into();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);

    key(&ctx, &mut app, egui::Key::E, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    idle(&ctx, &mut app, 2);
    assert_eq!(app.overlay, Overlay::Selector, "Ctrl-Shift-E 应打开选择器");

    for ch in "lab".chars() {
        step(&ctx, &mut app, vec![egui::Event::Text(ch.to_string())]);
    }
    let entries = app.selector_entries();
    let want = entries.iter().position(|e| matches!(e.kind, crate::app::SelectorKind::Profile(_))).expect("过滤后应列出该配置文件");
    for _ in 0..want {
        key(&ctx, &mut app, egui::Key::ArrowDown, Modifiers::NONE);
        step(&ctx, &mut app, vec![]);
    }
    assert_eq!(app.selector_selected, want, "高亮应停在配置文件条目上");
    key(&ctx, &mut app, egui::Key::Enter, Modifiers::NONE);
    idle(&ctx, &mut app, 2);

    assert_eq!(app.overlay, Overlay::None);
    let tab = app.active;
    assert_eq!(app.tabs[tab].session.name, "lab-node");
    wait_connected(&ctx, &mut app, tab);
    pump_until(&ctx, &mut app, 15, |a| {
        if screen_text(a, tab).contains("hello from test server") {
            Some(())
        } else {
            None
        }
    })
    .expect("选择器连接的会话应拿到远端输出");
    assert_eq!(app.cfg.sessions[0].last_used, app.cfg.sessions[0].last_used.max(1), "打开过即算最近使用");
    assert!(app.cfg.sessions[0].last_used > 0, "应记录 last_used 供“最近使用”排序");
}

/// 已连接标签：开启 warnOnClose 后，关闭要先确认；确认后真的关掉。
#[test]
fn flow_warn_on_close_confirms_then_closes() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("warnclose-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    app.cfg.settings.ssh.warn_on_close = true;
    idle(&ctx, &mut app, 2);
    app.open_session(0);
    let tab = app.active;
    wait_connected(&ctx, &mut app, tab);

    // 请求关闭：应先要确认，标签还在
    app.request_close_tab(&ctx, tab);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.close_confirm, Some(tab), "开启 warnOnClose 后关闭已连接标签应先确认");
    assert_eq!(app.tabs.len(), 2, "确认前不能关掉标签");

    // 面板上的“关闭并断开”要能点中
    // 在确认框区域内扫描：找到真的能关掉标签的那个按钮（“关闭并断开”）
    let inner = egui::Rect::from_center_size(Pos2::new(W as f32 / 2.0, H as f32 / 2.0), egui::vec2(480.0 - 36.0, 190.0 - 36.0));
    let mut done = false;
    let mut y = inner.top() + 40.0;
    while y < inner.bottom() && !done {
        let mut x = inner.left() + 20.0;
        while x < inner.right() && !done {
            app.close_confirm = Some(tab);
            idle(&ctx, &mut app, 2);
            click_at(&ctx, &mut app, Pos2::new(x, y));
            idle(&ctx, &mut app, 2);
            if app.close_confirm.is_none() && app.tabs.len() < 2 {
                done = true;
            }
            x += 14.0;
        }
        y += 12.0;
    }
    assert!(done, "确认框里的“关闭并断开”应真的关掉标签");
    assert_eq!(app.tabs.len(), 1, "关掉会话标签后应只剩预览");

    // 关掉 warnOnClose 后直接关闭，不再询问
    app.cfg.settings.ssh.warn_on_close = false;
    app.open_session(0);
    let tab2 = app.active;
    wait_connected(&ctx, &mut app, tab2);
    app.request_close_tab(&ctx, tab2);
    idle(&ctx, &mut app, 2);
    assert!(app.close_confirm.is_none(), "关闭 warnOnClose 后不该再问");
}

/// proxyCommand 起不来时要给出可读错误，不能卡住界面。
#[test]
fn flow_bad_proxy_command_reports_readable_error() {
    let known = temp("proxy-known_hosts");
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", 22, "tester");
    s.name = s.target();
    s.proxy_command = "glass-ssh-definitely-not-a-program -W %h:%p bastion".into();
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    app.open_session(0);
    let tab = app.active;
    let msg = pump_until(&ctx, &mut app, 25, |a| match a.tabs[tab].term.state {
        ConnState::Failed(_) => Some(a.tabs[tab].term.error.clone().unwrap_or_default()),
        _ => None,
    })
    .expect("proxyCommand 不可用时应进入 Failed");
    assert!(msg.contains("proxyCommand"), "错误信息应提到 proxyCommand，实际：{msg}");
    // 带 shell 元字符的直接拒绝
    app.cfg.sessions[0].proxy_command = "nc host 22 && rm -rf /".into();
    app.open_session(0);
    let tab2 = app.active;
    let msg2 = pump_until(&ctx, &mut app, 25, |a| match a.tabs[tab2].term.state {
        ConnState::Failed(_) => Some(a.tabs[tab2].term.error.clone().unwrap_or_default()),
        _ => None,
    })
    .expect("含 shell 元字符的 proxyCommand 应被拒绝");
    assert!(msg2.contains("proxyCommand"), "实际：{msg2}");
}

/// 分屏端到端：一个标签里拆两刀，每块面板各自连到真实 SSH 服务器，
/// 键盘输入按焦点只进当前面板（Tabby 的 SplitTabComponent 每面板一个终端）。
#[test]
fn flow_split_panes_get_independent_connections() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let known = temp("split-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);

    app.open_session(0);
    idle(&ctx, &mut app, 2);
    let host = app.active;
    wait_connected(&ctx, &mut app, host);
    assert!(!app.tabs[host].preview, "会话标签不该是预览");

    // 拆右：新面板应自己建一条连接
    let visible_before = app.visible_tabs().len();
    let second = app.split_pane(crate::split::Side::Right).expect("应拆出面板");
    assert_eq!(app.visible_tabs().len(), visible_before, "拆出来的面板不该占一个标签位");
    assert_eq!(app.tabs.len(), visible_before + 1, "但底层应多出一个终端");
    wait_connected(&ctx, &mut app, second);

    // 焦点默认在新面板：键入内容应只出现在这一侧
    type_text(&ctx, &mut app, "paneB\r");
    // 测试服务器逐包回显 echo<...>，字符 B 只可能出现在右侧面板
    let got_b = pump_until(&ctx, &mut app, 15, |a| {
        let t = screen_text(a, second);
        if t.contains("echo<B>") { Some(()) } else { None }
    });
    assert!(got_b.is_some(), "右侧面板应收到自己的回显，实际 {:?}", screen_text(&app, second));
    assert!(!screen_text(&app, host).contains("echo<B>"), "回显不应串到左侧面板");

    // 焦点送回左侧面板，再键入另一条命令
    key(&ctx, &mut app, egui::Key::ArrowLeft, Modifiers { ctrl: true, alt: true, ..Default::default() });
    idle(&ctx, &mut app, 2);
    assert_eq!(app.active, host, "Ctrl-Alt-Left 应把焦点送回左侧面板");
    type_text(&ctx, &mut app, "paneA\r");
    let got_a = pump_until(&ctx, &mut app, 15, |a| {
        let t = screen_text(a, host);
        if t.contains("echo<A>") { Some(()) } else { None }
    });
    assert!(got_a.is_some(), "左侧面板应收到自己的回显，实际 {:?}", screen_text(&app, host));
    assert!(!screen_text(&app, second).contains("echo<A>"), "左侧的输入不应显示到右侧面板");
    let sent = String::from_utf8_lossy(&seen.lock().unwrap().clone()).to_string();
    assert!(sent.contains("paneA") && sent.contains("paneB"), "两条独立连接都应把输入送进服务器：{sent}");

    // 关掉分屏标签：两条连接一起结束
    app.close_tab(&ctx, host);
    pump_for(&ctx, &mut app, 1);
    assert_eq!(app.tabs.len(), visible_before - 1, "关掉分屏标签应整组一起关闭");
    assert!(app.pane_host_index(app.active).is_none(), "组已关闭，不该还有残留面板");
    drop(server);
}

/// reuseSession 走完整界面链路：同一个配置文件开两次，只建一条 SSH 连接，
/// 两个标签各自是独立通道，关掉一个不影响另一个（Tabby 的 profile.reuseSession）。
#[test]
fn flow_reuse_session_shares_one_connection_between_tabs() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let known = temp("flow-reuse-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    s.reuse_session = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);

    app.open_session(0);
    idle(&ctx, &mut app, 2);
    let tab1 = app.active;
    wait_connected(&ctx, &mut app, tab1);

    // 同一个配置文件再开一次：应复用连接
    app.open_session(0);
    idle(&ctx, &mut app, 2);
    let tab2 = app.active;
    assert_ne!(tab1, tab2, "应新增一个标签");
    wait_connected(&ctx, &mut app, tab2);
    assert!(
        pump_until(&ctx, &mut app, 20, |a| {
            let _ = a;
            (*server.channels.lock().unwrap() >= 2).then_some(())
        })
        .is_some(),
        "两条会话通道都应建立在同一次连接上"
    );
    pump_for(&ctx, &mut app, 1);
    assert_eq!(*server.auths.lock().unwrap(), 1, "复用连接时只应认证一次");

    // 两个标签的输入都应到达服务器
    let n = seen.lock().unwrap().len();
    app.tabs[tab1].term.send(b"tab-one\r");
    app.tabs[tab2].term.send(b"tab-two\r");
    let both = pump_until(&ctx, &mut app, 20, |a| {
        let s = String::from_utf8_lossy(&seen.lock().unwrap().clone()).to_string();
        if s.contains("tab-one") && s.contains("tab-two") { Some(()) } else { let _ = a; None }
    });
    assert!(both.is_some(), "两个标签的输入都应送进服务器");
    assert!(seen.lock().unwrap().len() > n);

    // 关掉第一个标签，第二个仍应可用（引用未归零，连接不断）
    app.close_tab(&ctx, tab1);
    pump_for(&ctx, &mut app, 1);
    let idx2 = app.tab_index(app.tabs[tab2.min(app.tabs.len() - 1)].id).unwrap();
    app.tabs[idx2].term.send(b"still-alive\r");
    let alive = pump_until(&ctx, &mut app, 20, |_| {
        let s = String::from_utf8_lossy(&seen.lock().unwrap().clone()).to_string();
        if s.contains("still-alive") { Some(()) } else { None }
    });
    assert!(alive.is_some(), "关掉一个标签后复用的连接仍应服务剩下的标签");
    assert_eq!(state_of(&app, idx2), ConnState::Connected);

    drop(server);
}

/// 拖出去的标签仍然连着同一条会话：从独立窗口队列送进的字节要真的到达服务器。
#[test]
fn flow_detached_window_input_reaches_the_remote() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let known = temp("flow-detach-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::AutoAdd);
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);

    app.open_session(0);
    idle(&ctx, &mut app, 2);
    let tab = app.active;
    wait_connected(&ctx, &mut app, tab);

    assert!(app.detach_tab(tab), "已连接的标签应能拖成独立窗口");
    let id = app.tabs[tab].id;
    let share = app.detach_share(id).expect("独立窗口共享状态应在");
    idle(&ctx, &mut app, 2);
    assert!(!app.visible_tabs().contains(&tab), "拖出去后标签栏里不该再有它");

    // 独立窗口里敲的命令（子窗口 → 共享队列 → 主窗口 → 连接）
    {
        let mut q = share.input.lock().unwrap();
        q.extend_from_slice(b"from-detached\r");
    }
    let got = pump_until(&ctx, &mut app, 20, |_| {
        let t = String::from_utf8_lossy(&seen.lock().unwrap().clone()).to_string();
        if t.contains("from-detached") { Some(()) } else { None }
    });
    assert!(got.is_some(), "独立窗口键入的字节应到达服务器");

    // 收回后终端仍在同一条连接上，还能继续用
    *share.recall.lock().unwrap() = true;
    idle(&ctx, &mut app, 2);
    let idx = app.tab_index(id).expect("收回后标签应还在");
    assert!(app.visible_tabs().contains(&idx), "收回的标签应回到标签栏");
    assert_eq!(state_of(&app, idx), ConnState::Connected, "收回不应断开连接");
    app.tabs[idx].term.send(b"after-recall\r");
    let got2 = pump_until(&ctx, &mut app, 20, |_| {
        let t = String::from_utf8_lossy(&seen.lock().unwrap().clone()).to_string();
        if t.contains("after-recall") { Some(()) } else { None }
    });
    assert!(got2.is_some(), "收回后仍可继续输入");
    drop(server);
}

/// verify_host_keys = false 会短路整个主机密钥检查（连「密钥被替换」的
/// 中间人告警都不报），所以它必须被明确测试，且设置页要提示它会作废 host_key_mode。
#[test]
fn flow_verify_host_keys_off_skips_every_prompt() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("flow-noverify-known_hosts");
    let _ = std::fs::remove_file(&known);
    let mut cfg = flow_cfg(&known, HostKeyMode::Ask);
    cfg.settings.ssh.verify_host_keys = false;
    let mut s = Session::new("127.0.0.1", server.port, "tester");
    s.name = s.target();
    s.save_password = true;
    let _ = cfg.set_secret(&password_key(&s.id), "secret");
    cfg.sessions.push(s);
    let (ctx, mut app) = flow_app(cfg);
    idle(&ctx, &mut app, 2);
    app.open_session(0);
    let tab = app.active;
    wait_connected(&ctx, &mut app, tab);
    assert!(app.prompt.is_none() && app.prompt_queue.is_empty(), "关闭校验后不该再弹指纹确认");
    assert!(!known.exists(), "关闭校验后不该写 known_hosts");
}
