//! 性能护栏：单帧渲染成本、大量输出喂入成本、冷启动成本。
//! 只在 release 下断言（debug 慢 10~30 倍，断言没意义），数值两种构建都会打印。

use crate::app::GlassSshApp;
use crate::config::AppConfig;
use egui::{Context, Event, Modifiers, Pos2, RawInput, Rect, Vec2};

const W: f32 = 1280.0;
const H: f32 = 800.0;

thread_local! {
    static CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

fn frame(ctx: &Context, app: &mut GlassSshApp) -> f64 {
    let t = CLOCK.with(|c| {
        let v = c.get();
        c.set(v + 1.0 / 60.0);
        v
    });
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)));
    raw.time = Some(t);
    let started = std::time::Instant::now();
    app.pre_frame(ctx, t);
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    out.textures_delta.clear();
    let _ = Event::PointerMoved(Pos2::ZERO);
    let _ = Modifiers::NONE;
    started.elapsed().as_secs_f64() * 1000.0
}

fn busy_screen() -> Vec<u8> {
    let mut v = Vec::with_capacity(200_000);
    for i in 0..1600 {
        v.extend_from_slice(format!("\x1b[38;5;{}m行 {:05}\x1b[0m  一些中文输出内容与路径 /var/log/app/{i}.log\r\n", i % 255, i).as_bytes());
    }
    v
}

#[test]
fn perf_frame_cost_and_feed_throughput() {
    let ctx = Context::default();
    let app = GlassSshApp::with_config(&ctx, AppConfig::default(), None);
    let mut app = app;
    // 先喂出真实负载：满屏 + 大量回滚
    app.tabs[0].term.vt.feed(&busy_screen());
    for _ in 0..3 {
        frame(&ctx, &mut app);
    }

    const N: usize = 40;
    let mut times = Vec::with_capacity(N);
    for _ in 0..N {
        times.push(frame(&ctx, &mut app));
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = times[N / 2];
    let worst = *times.last().unwrap();

    let bytes = busy_screen();
    let feed_start = std::time::Instant::now();
    for _ in 0..10 {
        app.tabs[0].term.vt.feed(&bytes);
    }
    let feed_ms = feed_start.elapsed().as_secs_f64() * 1000.0 / 10.0;

    let cold_start = std::time::Instant::now();
    let ctx2 = Context::default();
    let mut app2 = GlassSshApp::with_config(&ctx2, AppConfig::default(), None);
    let build_ms = cold_start.elapsed().as_secs_f64() * 1000.0;
    let first_frame = frame(&ctx2, &mut app2);

    println!(
        "PERF  单帧中位 {median:.2} ms（最差 {worst:.2} ms）｜喂入 {} KB {feed_ms:.2} ms｜构造+首帧 {build_ms:.0}+{first_frame:.1} ms",
        bytes.len() / 1024
    );

    if !cfg!(debug_assertions) {
        assert!(median < 8.0, "release 下满屏终端一帧不应超过 8 ms，实测 {median:.2} ms");
        assert!(feed_ms < 12.0, "200 KB VT 输出喂入不应超过 12 ms，实测 {feed_ms:.2} ms");
        assert!(build_ms + first_frame < 900.0, "构造 + 首帧应远快于 1 s，实测 {:.0} ms", build_ms + first_frame);
    }
}

/// 键入到远端回显的往返耗时（本机 loopback + 真实 SSH 加解密），衡量的是
/// 应用自身链路：UI 事件 → 通道写入 → 连接 → 回显 → 网格更新。
#[test]
fn perf_keystroke_roundtrip_over_loopback_ssh() {
    use crate::ssh::{EventReceiver, spawn};
    use crate::tests_ssh::{base_params, settings_for, start_server, temp};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("perf-rt-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);
    let mut params = base_params(server.port, &settings);
    params.reuse_session = false;
    let (tx, rx) = EventReceiver::new();
    let ctrl = spawn(params, tx);

    // 等连接建立
    let connect_deadline = Instant::now() + Duration::from_secs(25);
    let mut connected = false;
    while Instant::now() < connect_deadline {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if let crate::ssh::SshEvent::State(crate::ssh::ConnState::Connected) = ev {
                connected = true;
            }
        }
        if connected {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(connected, "性能测试需要先连上本地 SSH 服务器");
    std::thread::sleep(Duration::from_millis(300));

    let mut samples: Vec<f64> = Vec::new();
    for _ in 0..25 {
        let t0 = Instant::now();
        ctrl.send_bytes(b"q\r");
        let deadline = t0 + Duration::from_secs(5);
        loop {
            let mut sink = Vec::new();
            let mut more = false;
            let _ = rx.poll(&mut sink, 1 << 20, &mut more);
            if !sink.is_empty() {
                samples.push(t0.elapsed().as_secs_f64() * 1000.0);
                break;
            }
            assert!(Instant::now() < deadline, "回显超时");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "PERF  键入往返（loopback SSH，含加解密）中位 {:.2} ms，最小 {:.2} ms，最大 {:.2} ms",
        samples[samples.len() / 2],
        samples[0],
        *samples.last().unwrap()
    );
    if !cfg!(debug_assertions) {
        assert!(samples[samples.len() / 2] < 15.0, "本地往返中位数不应超过 15 ms");
    }
    drop(ctrl);
    drop(server);
}
