//! 本机终端：把 ConPTY 桥接成与 SSH 会话同型的 `(SshControl, EventReceiver)`，
//! 于是 `Term`、渲染、搜索、分屏、复制粘贴全都不用改动就能直接驱动一个本地 shell。
//!
//! 伪终端本身交给 `portable-pty`（atlas-terminal 用的也是它，而不是自己写
//! `CreatePseudoConsole`）——ConPTY 的句柄继承与 EOF 语义是出了名的容易写错的地方。

use crate::shells::{self, LocalShell};
use crate::ssh::{ConnState, EventReceiver, SshControl, SshEvent};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

/// 起一个本机 shell。返回的控制对象直接交给 `Term::attach`。
pub fn spawn(shell: &LocalShell, cols: u32, rows: u32, cwd: Option<PathBuf>) -> Result<(SshControl, EventReceiver), String> {
    let cols = cols.clamp(20, 1000);
    let rows = rows.clamp(4, 400);
    let system = native_pty_system();
    let size = PtySize { rows: rows as u16, cols: cols as u16, pixel_width: 0, pixel_height: 0 };
    let pair = system
        .openpty(size)
        .map_err(|e| format!("创建伪终端失败（需要 Windows 10 1809 及以上）：{e}"))?;

    let mut cmd = CommandBuilder::new(&shell.path);
    cmd.args(&shell.args);
    // 中文 Windows 默认 GBK，这两个变量 + 各 shell 的引导参数一起把编码拉回 UTF-8
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("PATH", shells::live_path());
    let dir = cwd.filter(|d| d.is_dir()).unwrap_or_else(shells::start_dir);
    cmd.cwd(&dir);

    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(e) => {
            return Err(format!("启动 {} 失败：{e}", shell.path.display()));
        }
    };
    // slave 不丢掉的话，子进程退出后读端永远等不到 EOF
    drop(pair.slave);

    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    let (resize_tx, mut resize_rx) = tokio::sync::mpsc::channel(4);
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::channel(1);
    let control = SshControl::local(input_tx, resize_tx, shutdown_tx);
    let mut killer = child.clone_killer();
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("接管伪终端输出失败：{e}"))?;
    let mut writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("接管伪终端输入失败：{e}"))?;
    let master = pair.master;

    let _ = ev_tx.send(SshEvent::State(ConnState::Connected));

    // 输出：阻塞读到 EOF，然后取退出码
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if ev_tx.send(SshEvent::Output(buf[..n].to_vec())).is_err() {
                        return;
                    }
                }
            }
        }
        let mut code = None;
        for _ in 0..20 {
            match child.try_wait() {
                Ok(Some(st)) => {
                    code = Some(st.exit_code());
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
        let _ = ev_tx.send(SshEvent::Closed(code));
    });

    // 输入：键盘与粘贴的字节流。发送端全部析构（标签被关掉）时自然退出。
    std::thread::spawn(move || {
        loop {
            match input_rx.blocking_recv() {
                Some(bytes) => {
                    if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
                None => break,
            }
        }
    });

    // 尺寸与关闭。ConPTY 在 shell 刚起来的那一瞬间会拒绝 resize，
    // 所以失败就不更新，等下一次请求自然重试（视图每帧都会按实际行列报一次尺寸）。
    std::thread::spawn(move || {
        loop {
            let mut last = None;
            while let Ok(sz) = resize_rx.try_recv() {
                last = Some(sz);
            }
            if let Some((c, r)) = last {
                let size = PtySize {
                    rows: r.clamp(4, 400) as u16,
                    cols: c.clamp(20, 1000) as u16,
                    pixel_width: 0,
                    pixel_height: 0,
                };
                if let Err(e) = master.resize(size) {
                    log::debug!("[本机] resize {}x{} 失败：{e}", c, r);
                }
            }
            if !matches!(shutdown_rx.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)) {
                break;
            }
            if resize_rx.is_closed() {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        // 杀掉进程 → 输出管道关闭 → 读线程退出，三个线程一起收工
        let _ = killer.kill();
    });

    Ok((control, EventReceiver { rx: ev_rx }))
}
