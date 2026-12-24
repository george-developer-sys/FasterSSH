//! FasterSSH —— 纯 Rust 的 SSH 远程连接工具。
//!
//! 技术栈：russh（SSH 协议）+ vte（终端仿真）+ egui/eframe（界面）。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod fonts;
mod hotkeys;
mod local;
mod chrome;
mod prism;
mod settings;
mod shells;
mod split;
mod ssh;
mod term;
mod theme;
mod ui;
mod win;

#[cfg(test)]
mod tests_cache;
#[cfg(test)]
mod tests_config;
#[cfg(test)]
mod tests_drag;
#[cfg(test)]
mod tests_detach;
#[cfg(test)]
mod tests_audit;
#[cfg(test)]
mod tests_flow;
#[cfg(test)]
mod tests_fonts;
#[cfg(test)]
mod tests_groups;
#[cfg(test)]
mod tests_hotkeys;
#[cfg(test)]
mod tests_local;
#[cfg(test)]
mod tests_input;
#[cfg(test)]
mod tests_layout;
#[cfg(test)]
mod tests_perf;
#[cfg(test)]
mod tests_split;
#[cfg(test)]
mod tests_split_ui;
#[cfg(test)]
mod tests_ssh;
#[cfg(test)]
mod tests_startpage;
#[cfg(test)]
mod tests_term;
#[cfg(test)]
mod tests_theme;
#[cfg(test)]
mod tests_ui;



use app::GlassSshApp;
use config::AppConfig;
use egui::{ViewportBuilder};

fn main() -> eframe::Result<()> {
    crate::app::mark_start();
    install_logging();
    let (cfg, err) = AppConfig::load();
    if let Some(e) = err {
        log::warn!("{e}");
    }
    let settings = cfg.settings.clone();
    let args: Vec<String> = std::env::args().collect();

    // 首屏尺寸不要超过显示器
    let (max_w, max_h) = primary_monitor_size().unwrap_or((1440.0, 900.0));
    let want_w = settings.ui.window_width.min(max_w * 0.82).max(860.0);
    let want_h = settings.ui.window_height.min(max_h * 0.82).max(540.0);

    let viewport = ViewportBuilder::default()
        .with_title("FasterSSH")
        .with_inner_size([want_w, want_h])
        .with_min_inner_size([900.0, 520.0])
        // 经典外观：使用系统标题栏，按钮的排布、尺寸与 Win11 动效都交给系统
        // 自绘标题栏：会话标签、侧栏开关、工具按钮与最小化/最大化/关闭同处一行（见 ui.rs::tab_bar）。
        // 无边框后窗口拖动走 ViewportCommand::StartDrag，缩放走 BeginResize。
        .with_decorations(false)
        .with_transparent(false)
        .with_resizable(true)
        // 任务栏与窗口图标：build.rs 已经把 .ico 编进 PE 资源（管资源管理器与快捷方式），
        // 这里再显式给一份裸 RGBA，避免 winit 拿不到窗口图标时退回 egui 默认图。
        .with_icon(egui::IconData {
            rgba: include_bytes!("../icons/icon64.rgba").to_vec(),
            width: 64,
            height: 64,
        })
        .with_window_level(egui::WindowLevel::Normal);

    let options = eframe::NativeOptions {
        viewport,
        // glow（OpenGL）后端启动约 0.2~0.3s，内存约 120MB，明显轻于 wgpu
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        persist_window: false,
        centered: true,
        system_font_fallback: true,
        ..Default::default()
    };

    eframe::run_native(
        "FasterSSH",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(egui::FontDefinitions::default());
            let mut app = GlassSshApp::new(&cc.egui_ctx, cc.storage);
            for (i, a) in args.iter().enumerate() {
                match a.as_str() {
                    "--settings" => app.overlay = app::Overlay::Settings,
                    "--new" => {
                        app.editing = config::Session::new("", app.cfg.settings.ssh.default_port, &app.cfg.settings.ssh.default_user);
                        app.edit_target = None;
                        app.overlay = app::Overlay::NewSession;
                        app.form_epoch += 1;
                    }
                    "--theme" => {
                        if let Some(id) = args.get(i + 1) {
                            app.apply_theme_id(&cc.egui_ctx, id);
                        }
                    }
                    _ => {}
                }
            }
            app.cfg.settings.ui.window_width = settings.ui.window_width;
            app.cfg.settings.ui.window_height = settings.ui.window_height;
            app.refresh_theme(&cc.egui_ctx);
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            Ok(Box::new(app))
        }),
    )
}

fn install_logging() {
    use std::sync::Once;
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let dir = config::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("fasterssh.log"));
        if let Ok(f) = file {
            // RUST_LOG 可覆盖；默认记录 info 与警告，屏蔽依赖库的噪声
            let _ = env_logger::Builder::from_env(
                env_logger::Env::default().default_filter_or("warn,eframe=warn,egui=warn,fasterssh=info"),
            )
            .target(env_logger::Target::Pipe(Box::new(f)))
            .try_init();
        }
    });
}

fn primary_monitor_size() -> Option<(f32, f32)> {
    #[cfg(windows)]
    {
        extern "system" {
            fn GetSystemMetrics(index: i32) -> i32;
            fn GetDpiForSystem() -> u32;
        }
        const SM_CXSCREEN: i32 = 0;
        const SM_CYSCREEN: i32 = 1;
        unsafe {
            let w = GetSystemMetrics(SM_CXSCREEN) as f32;
            let h = GetSystemMetrics(SM_CYSCREEN) as f32;
            // 进程声明了 per-monitor DPI aware，因此系统度量是物理像素，需要除以缩放。
            let dpi = GetDpiForSystem().max(96) as f32;
            let scale = dpi / 96.0;
            Some((w / scale, h / scale))
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}
