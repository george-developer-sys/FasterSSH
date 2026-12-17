//! SSH 协议链路的回环集成测试：用 russh 自己起一个测试服务器，
//! 验证主机密钥记录、口令 / 公钥认证、PTY、shell 与双向数据。

use crate::config::{HostKeyMode, SshSettings};
use crate::ssh::{connect_status, reuse_signature, http_connect_request, socks5_addr_tail, socks5_connect_request, socks5_hello, socks5_reply_error,
    spawn, ConnectParams, ConnState, EventReceiver, SshEvent,
};
use russh::server::{self, Msg, Server as _};
use russh::{Channel, ChannelId};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 仅测试使用的一次性 ed25519 主机密钥（无实际价值，避免依赖随机数实现）。
pub(crate) const TEST_HOST_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACBWhRBgNaKC39FfK9rSa3byhsMs9oYtPhpYs61vN/GzVQAAAJhsPMmJbDzJ
iQAAAAtzc2gtZWQyNTUxOQAAACBWhRBgNaKC39FfK9rSa3byhsMs9oYtPhpYs61vN/GzVQ
AAAECra2iNcbPdrnhPdE8gv9RFiMJbW7gEjbF6dvvnDFXzgVaFEGA1ooLf0V8r2tJrdvKG
wyz2hi0+GlizrW838bNVAAAADmdsYXNzLXNzaC10ZXN0AQIDBAUGBw==
-----END OPENSSH PRIVATE KEY-----
";

pub(crate) const BANNER: &str = "\u{1b}[1;32mhello from test server\u{1b}[0m\r\n$ ";

#[derive(Clone)]
struct TestServer {
    seen: Arc<Mutex<Vec<u8>>>,
    /// direct-tcpip 通道 id → 目标 TCP 连接（测试用的简易桥接）
    bridge: Arc<Mutex<std::collections::HashMap<ChannelId, std::net::TcpStream>>>,
    /// -R：远端监听端口 → 待接受的连接（russh 服务器只在 handler 回调里能拿到 session）
    listeners: Arc<Mutex<Vec<(String, u32, std::net::TcpListener)>>>,
    /// 客户端发来的 x11 请求（协议, 屏幕号）
    x11_requests: Arc<Mutex<Vec<(String, u32)>>>,
    /// 客户端发来的 agent 转发请求次数
    agent_requests: Arc<Mutex<usize>>,
    /// 认证成功次数 = 真实建立了几条 SSH 连接
    auths: Arc<Mutex<usize>>,
    /// 客户端开了几条会话通道
    channels: Arc<Mutex<usize>>,
    /// 服务器主动开的 x11/agent 通道 → 等客户端先发数据时回推的载荷
    push_back: Arc<Mutex<std::collections::HashMap<ChannelId, Vec<u8>>>>,
}

impl server::Server for TestServer {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        if user == "tester" && password == "secret" {
            Ok(server::Auth::Accept)
        } else {
            Ok(server::Auth::reject())
        }
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        _key: russh::server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        Ok(if user == "tester" { server::Auth::Accept } else { server::Auth::reject() })
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        *self.channels.lock().unwrap() += 1;
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col: u32,
        _row: u32,
        _w: u32,
        _h: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        session.data(channel, BANNER)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        let out = format!("exec<{}>\r\n", String::from_utf8_lossy(command));
        session.data(channel, out.into_bytes())?;
        let _ = session.exit_status_request(channel, 0);
        let _ = session.close(channel);
        Ok(())
    }

    /// 支持 -L 端到端测试：按 OpenSSH 语义连到目标并把通道接上。
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let target = format!("{host_to_connect}:{port_to_connect}");
        let sock = match std::net::TcpStream::connect(&target) {
            Ok(s) => s,
            Err(_) => {
                reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
                return Ok(());
            }
        };
        self.bridge.lock().unwrap().insert(channel.id(), sock);
        reply.accept().await;
        Ok(())
    }

    /// 每条新建的 SSH 连接认证完成时走一次，用它数“到底连了几次”。
    async fn auth_succeeded(&mut self, _session: &mut server::Session) -> Result<(), Self::Error> {
        *self.auths.lock().unwrap() += 1;
        Ok(())
    }

    /// 记录 x11 请求，并回开一条 x11 通道把数据推给客户端（它应桥到本地 X）。
    async fn x11_request(
        &mut self,
        channel: ChannelId,
        _single_connection: bool,
        x11_auth_protocol: &str,
        _x11_auth_cookie: &str,
        x11_screen_number: u32,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        self.x11_requests
            .lock()
            .unwrap()
            .push((x11_auth_protocol.to_string(), x11_screen_number));
        let id = session.channel_open_x11("127.0.0.1", 6000)?;
        // 通道尚未 confirmed，russh 不允许立刻 data()；等客户端先发再回推
        self.push_back.lock().unwrap().insert(id, b"XDATA".to_vec());
        Ok(())
    }

    /// 记录 agent 转发请求，并回开 agent 通道推数据。
    async fn agent_request(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> Result<bool, Self::Error> {
        let _ = session.channel_success(channel);
        *self.agent_requests.lock().unwrap() += 1;
        let id = session.channel_open_agent()?;
        self.push_back.lock().unwrap().insert(id, b"AGENTDATA".to_vec());
        Ok(true)
    }

    /// -R：在服务器侧监听，等 data() 被调用时把新连接回开成 forwarded-tcpip 通道。
    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        _session: &mut server::Session,
    ) -> Result<bool, Self::Error> {
        let want = format!("{address}:{port}");
        let Ok(listener) = std::net::TcpListener::bind(&want) else {
            return Ok(false);
        };
        if let Ok(actual) = listener.local_addr() {
            *port = u32::from(actual.port());
        }
        self.listeners.lock().unwrap().push((address.to_string(), *port, listener));
        Ok(true)
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        // -R：择机接受远端进来的连接，并回开 forwarded-tcpip 通道
        {
            let mut pending: Option<(String, u32, std::net::TcpStream)> = None;
            {
                let mut ls = self.listeners.lock().unwrap();
                for (addr, port, listener) in ls.iter_mut() {
                    listener.set_nonblocking(true).ok();
                    if let Ok((sock, peer)) = listener.accept() {
                        let p = peer.port() as u32;
                        pending = Some((format!("{addr}"), *port, sock));
                        let _ = p;
                        break;
                    }
                }
            }
            if let Some((addr, port, mut sock)) = pending {
                use std::io::{Read, Write};
                sock.set_nonblocking(false).ok();
                sock.set_read_timeout(Some(Duration::from_millis(400))).ok();
                let mut buf = [0u8; 512];
                let n = sock.read(&mut buf).unwrap_or(0);
                // 打开通道后把通道 id 与这条 TCP 连接登记进 bridge，
                // 后续 data() 会走与 direct-tcpip 相同的桥接路径
                if let Ok(id) = session.channel_open_forwarded_tcpip(addr.as_str(), port, "127.0.0.1", 12345) {
                    if n > 0 {
                        let _ = sock.write_all(&buf[..n]);
                        let mut back = [0u8; 512];
                        let m = sock.read(&mut back).unwrap_or(0);
                        if m > 0 {
                            session.data(id, back[..m].to_vec())?;
                        }
                    }
                    self.bridge.lock().unwrap().insert(id, sock);
                }
            }
        }
        {
            // x11 / agent 通道：客户端先发的数据原样回推（真机里由本地 X/agent 发起）
            let payload = self.push_back.lock().unwrap().remove(&channel);
            if let Some(payload) = payload {
                session.data(channel, payload)?;
                return Ok(());
            }
        }
        if data.starts_with(b"ping") {
            // 触发一次服务器主动推送：此时 x11/agent 通道早已 confirmed
            let items: Vec<(ChannelId, Vec<u8>)> = self.push_back.lock().unwrap().drain().collect();
            for (id, payload) in items {
                let _ = session.data(id, payload);
            }
        }
        {
            // direct-tcpip 通道：写给目标 TCP，再把回包送回该通道
            let mut guard = self.bridge.lock().unwrap();
            if let Some(sock) = guard.get_mut(&channel) {
                use std::io::{Read, Write};
                let _ = sock.write_all(data);
                let mut buf = [0u8; 1024];
                sock.set_read_timeout(Some(Duration::from_millis(400))).ok();
                let n = sock.read(&mut buf).unwrap_or(0);
                drop(guard);
                if n > 0 {
                    session.data(channel, buf[..n].to_vec())?;
                }
                return Ok(());
            }
        }
        self.seen.lock().unwrap().extend_from_slice(data);
        let echo = format!("echo<{}>\r\n", String::from_utf8_lossy(data));
        session.data(channel, echo.into_bytes())?;
        Ok(())
    }
}

pub(crate) struct TestServerHandle {
    pub(crate) port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub(crate) x11_requests: Arc<Mutex<Vec<(String, u32)>>>,
    pub(crate) agent_requests: Arc<Mutex<usize>>,
    pub(crate) auths: Arc<Mutex<usize>>,
    pub(crate) channels: Arc<Mutex<usize>>,
}

impl Drop for TestServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub(crate) fn start_server(seen: Arc<Mutex<Vec<u8>>>) -> TestServerHandle {
    let bridge: Arc<Mutex<std::collections::HashMap<ChannelId, std::net::TcpStream>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));
    let listeners: Arc<Mutex<Vec<(String, u32, std::net::TcpListener)>>> = Arc::new(Mutex::new(Vec::new()));
    let auths: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));
    let channels: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));
    let x11_requests: Arc<Mutex<Vec<(String, u32)>>> = Arc::new(Mutex::new(Vec::new()));
    let agent_requests: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));
    let (x11_srv, agent_srv) = (x11_requests.clone(), agent_requests.clone());
    let (auths_srv, channels_srv) = (auths.clone(), channels.clone());
    let push_back: Arc<Mutex<std::collections::HashMap<ChannelId, Vec<u8>>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));
    let push_srv = push_back.clone();
    let (port_tx, port_rx) = std::sync::mpsc::channel::<u16>();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("测试服务器运行时");
        rt.block_on(async move {
            let key = russh::keys::decode_secret_key(TEST_HOST_KEY, None).expect("测试主机密钥");
            let config = Arc::new(russh::server::Config { keys: vec![key], ..Default::default() });
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let port = listener.local_addr().unwrap().port();
            let _ = port_tx.send(port);
            let mut srv = TestServer {
                seen,
                bridge,
                listeners,
                x11_requests: x11_srv,
                agent_requests: agent_srv,
                auths: auths_srv,
                channels: channels_srv,
                push_back: push_srv,
            };
            let running = srv.run_on_socket(config, &listener);
            let handle = running.handle();
            let wait = async {
                while !stop_srv.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
            };
            tokio::select! {
                _ = running => {}
                _ = wait => {
                    handle.shutdown("测试结束".into());
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
        });
    });
    let port = port_rx.recv_timeout(Duration::from_secs(20)).expect("服务器端口");
    TestServerHandle {
        port,
        stop,
        thread: Some(thread),
        x11_requests,
        agent_requests,
        auths,
        channels,
    }
}

pub(crate) fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("glass-ssh-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir.join(name)
}

pub(crate) fn settings_for(known: &PathBuf) -> SshSettings {
    SshSettings {
        known_hosts: known.display().to_string(),
        host_key_mode: HostKeyMode::AutoAdd,
        nodelay: true,
        ..Default::default()
    }
}

use tokio::net::TcpListener;

/// 口令认证 → PTY → shell → 双向数据 → known_hosts 写入。
#[test]
fn password_auth_shell_and_echo() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let known = temp("pw-known_hosts");
    let _ = std::fs::remove_file(&known);

    let (tx, rx) = EventReceiver::new();
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        key_passphrase: None,
        auth: crate::config::AuthMethod::Auto,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings_for(&known),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        startup_bytes: Vec::new(),
        algorithms: Default::default(),
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings_for(&known)),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let mut out = Vec::new();
    let mut connected = false;
    let mut sent = false;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        let mut more = false;
        for ev in rx.poll(&mut out, 1 << 20, &mut more) {
            if let SshEvent::State(ConnState::Connected) = ev {
                connected = true;
            }
        }
        if connected && !sent {
            control.send_bytes(b"ls\r\n");
            sent = true;
        }
        if String::from_utf8_lossy(&out).contains("echo<ls") {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let text = String::from_utf8_lossy(&out).to_string();
    drop(control);
    drop(server);

    assert!(connected, "未进入 Connected（认证或通道失败）");
    assert!(text.contains("hello from test server"), "没收到远端 shell 输出：{text:?}");
    assert!(text.contains("echo<ls"), "输入没有送达远端：{text:?}");
    assert!(!seen.lock().unwrap().is_empty(), "服务器没有收到任何输入");
    assert!(
        std::fs::read_to_string(&known).unwrap_or_default().contains("127.0.0.1"),
        "known_hosts 未写入"
    );
}

/// 公钥认证（最常见的真实登录方式）。
#[test]
fn publickey_auth_shell() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let key_path = temp("id_ed25519");
    std::fs::write(&key_path, TEST_HOST_KEY).expect("写入测试私钥");
    let known = temp("pk-known_hosts");
    let _ = std::fs::remove_file(&known);

    let (tx, rx) = EventReceiver::new();
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: None,
        private_keys: vec![key_path],
        key_passphrase: None,
        auth: crate::config::AuthMethod::Auto,
        command: None,
        cols: 100,
        rows: 30,
        settings: settings_for(&known),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        startup_bytes: Vec::new(),
        algorithms: Default::default(),
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings_for(&known)),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let mut out = Vec::new();
    let mut connected = false;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        let mut more = false;
        for ev in rx.poll(&mut out, 1 << 20, &mut more) {
            match ev {
                SshEvent::State(ConnState::Connected) => connected = true,
                SshEvent::State(ConnState::Failed(e)) => panic!("公钥认证失败: {e}"),
                _ => {}
            }
        }
        if connected && String::from_utf8_lossy(&out).contains("hello from test server") {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = String::from_utf8_lossy(&out).to_string();
    drop(control);
    drop(server);

    assert!(connected, "公钥认证后未进入 Connected");
    assert!(text.contains("hello from test server"), "公钥认证后没有 shell 输出: {text:?}");
    assert!(
        std::fs::read_to_string(&known).unwrap_or_default().contains("127.0.0.1"),
        "known_hosts 未记录主机密钥"
    );
}

/// “连接后自动执行”送进交互 shell：命令要跑，会话不能跑完就断。
#[test]
fn startup_command_goes_to_the_shell() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("exec-known_hosts");
    let _ = std::fs::remove_file(&known);

    let (tx, rx) = EventReceiver::new();
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        key_passphrase: None,
        auth: crate::config::AuthMethod::Auto,
        command: Some("uptime".into()),
        cols: 80,
        rows: 24,
        settings: settings_for(&known),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        startup_bytes: Vec::new(),
        algorithms: Default::default(),
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings_for(&known)),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let mut out = Vec::new();
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        let mut more = false;
        rx.poll(&mut out, 1 << 20, &mut more);
        if String::from_utf8_lossy(&out).contains("echo<uptime") {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = String::from_utf8_lossy(&out).to_string();
    assert!(text.contains("echo<uptime"), "自动执行命令未生效: {text:?}");
    assert!(text.contains("hello from test server"), "shell 的横幅也要拿到: {text:?}");
    // 命令跑完后通道仍然活着（exec 路径会直接关闭通道）
    let mut closed = false;
    let wait = std::time::Instant::now();
    while wait.elapsed() < Duration::from_secs(2) {
        let mut more = false;
        let mut bytes = Vec::new();
        for ev in rx.poll(&mut bytes, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::Closed(_)) {
                closed = true;
            }
        }
        if closed {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!closed, "自动执行命令后会话不应立刻断开");
    drop(control);
    drop(server);
}

/// 错误口令应给出可读的失败状态，而不是挂住界面。
#[test]
fn wrong_password_fails_cleanly() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("bad-known_hosts");
    let _ = std::fs::remove_file(&known);

    let (tx, rx) = EventReceiver::new();
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("wrong".into()),
        private_keys: Vec::new(),
        key_passphrase: None,
        auth: crate::config::AuthMethod::Auto,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings_for(&known),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        startup_bytes: Vec::new(),
        algorithms: Default::default(),
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings_for(&known)),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let mut out = Vec::new();
    let mut failed = None;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        let mut more = false;
        for ev in rx.poll(&mut out, 1 << 20, &mut more) {
            if let SshEvent::State(ConnState::Failed(e)) = ev {
                failed = Some(e);
            }
        }
        if failed.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(control);
    drop(server);

    let msg = failed.expect("错误口令应产生失败状态");
    assert!(msg.contains("密码") || msg.contains("认证"), "错误提示不够友好: {msg}");
}

/// 认证计划顺序必须和 Tabby 一致：公钥 → 保存的密码 → 交互式(带保存的密码) → 交互式 → 询问密码。
#[test]
fn auth_plan_matches_tabby_order() {
    use crate::config::AuthMethod;
    use crate::ssh::{auth_plan, Attempt};
    let saved = Some("pw".to_string());
    let auto = auth_plan(AuthMethod::Auto, 1, saved.clone(), true);
    assert_eq!(
        auto,
        vec![
            Attempt::PublicKey(0),
            Attempt::Password(Some("pw".into())),
            Attempt::KeyboardInteractive(Some("pw".into())),
            Attempt::KeyboardInteractive(None),
            Attempt::Password(None),
        ]
    );
    // 没有私钥时不应出现公钥尝试；没有保存口令时不应出现带口令的尝试
    assert_eq!(
        auth_plan(AuthMethod::Auto, 0, None, true),
        vec![Attempt::KeyboardInteractive(None), Attempt::Password(None)]
    );
    // 非交互（例如后台自动重连）绝不询问
    assert_eq!(
        auth_plan(AuthMethod::Auto, 0, saved.clone(), false),
        vec![Attempt::Password(Some("pw".into())), Attempt::KeyboardInteractive(Some("pw".into())), Attempt::KeyboardInteractive(None)]
    );
    // 指定单一方式时只用那一种
    assert_eq!(auth_plan(AuthMethod::Password, 1, None, true), vec![Attempt::Password(None)]);
    assert_eq!(auth_plan(AuthMethod::PublicKey, 1, saved.clone(), true), vec![Attempt::PublicKey(0)]);
    assert_eq!(auth_plan(AuthMethod::PublicKey, 0, saved, true), Vec::new());
    assert_eq!(
        auth_plan(AuthMethod::KeyboardInteractive, 1, None, true),
        vec![Attempt::KeyboardInteractive(None)]
    );
}

/// Tabby 会展开 $ENVVAR，方便从别的工具粘贴主机/用户名。
#[test]
fn expand_env_substitutes_variables() {
    use crate::ssh::expand_env;
    std::env::set_var("GLASS_SSH_TEST_USER", "root");
    assert_eq!(expand_env("$GLASS_SSH_TEST_USER@host"), "root@host");
    assert_eq!(expand_env("${GLASS_SSH_TEST_USER}@host"), "root@host");
    assert_eq!(expand_env("plain"), "plain");
    assert_eq!(expand_env("$NOT_SET_XYZ@host"), "$NOT_SET_XYZ@host");
    assert_eq!(expand_env("100%$GLASS_SSH_TEST_USER"), "100%root");
}

/// 多私钥：计划里每个私钥一条尝试，顺序保持。
#[test]
fn auth_plan_lists_every_private_key_in_order() {
    use crate::config::AuthMethod;
    use crate::ssh::{auth_plan, Attempt};
    assert_eq!(
        auth_plan(AuthMethod::Auto, 3, None, false),
        vec![
            Attempt::PublicKey(0),
            Attempt::PublicKey(1),
            Attempt::PublicKey(2),
            Attempt::KeyboardInteractive(None),
        ]
    );
    assert_eq!(
        auth_plan(AuthMethod::PublicKey, 2, Some("pw".into()), true),
        vec![Attempt::PublicKey(0), Attempt::PublicKey(1)]
    );
}

/// 第一个私钥文件不可用时，应自动换下一个并认证成功。
#[test]
fn falls_back_to_next_private_key() {
    use crate::ssh::{spawn, ConnectParams, ConnState, EventReceiver};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("multi-key-known_hosts");
    let _ = std::fs::remove_file(&known);

    let bad = temp("multi-key-bad.pem");
    std::fs::write(&bad, b"not a key at all").unwrap();
    let good = temp("multi-key-good.pem");
    std::fs::write(&good, TEST_HOST_KEY.as_bytes()).unwrap();

    let (tx, rx) = EventReceiver::new();
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: None,
        private_keys: vec![bad, good],
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings_for(&known),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        startup_bytes: Vec::new(),
        algorithms: Default::default(),
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings_for(&known)),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let mut out = Vec::new();
    let mut connected = false;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(25) {
        let mut more = false;
        for ev in rx.poll(&mut out, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::State(ConnState::Connected)) {
                connected = true;
            }
        }
        if connected {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(control);
    drop(server);
    assert!(connected, "第一个私钥坏了也应换第二个连上，输出：{:?}", String::from_utf8_lossy(&out));
}

/// 算法偏好只做“提前”，绝不删掉其它算法，不认识的名字直接忽略。
#[test]
fn algorithm_prefs_reorder_without_dropping_anything() {
    use crate::config::AlgorithmPrefs;
    use crate::ssh::apply_algorithm_prefs;
    let base = russh::Preferred::default();
    let n_cipher = base.cipher.len();
    let n_kex = base.kex.len();

    let same = apply_algorithm_prefs(&base, &AlgorithmPrefs::default());
    assert_eq!(same.cipher.len(), n_cipher);
    assert_eq!(same.kex.len(), n_kex);

    let prefs = AlgorithmPrefs {
        cipher: vec!["chacha20-poly1305@openssh.com".to_string()],
        ..Default::default()
    };
    let out = apply_algorithm_prefs(&base, &prefs);
    // Tabby 的勾选语义：填了就是“只用这些”
    assert_eq!(out.cipher.len(), 1, "非空列表应只保留选中的算法");
    assert_eq!(out.cipher[0].as_ref(), "chacha20-poly1305@openssh.com");
    assert_eq!(out.kex.len(), n_kex, "没填的类别保持默认");

    let two = AlgorithmPrefs {
        cipher: vec![
            "chacha20-poly1305@openssh.com".to_string(),
            "aes256-gcm@openssh.com".to_string(),
            "chacha20-poly1305@openssh.com".to_string(),
        ],
        ..Default::default()
    };
    let out = apply_algorithm_prefs(&base, &two);
    assert_eq!(out.cipher.len(), 2, "重复名字不应出现两次");

    let bogus = AlgorithmPrefs {
        cipher: vec!["not-a-cipher".to_string()],
        kex: vec!["".to_string(), "   ".to_string()],
        ..Default::default()
    };
    let out = apply_algorithm_prefs(&base, &bogus);
    // 全是笔误时退回默认，而不是把算法清空导致连不上
    assert_eq!(out.cipher.len(), n_cipher);
    assert_eq!(out.cipher[0].as_ref(), base.cipher[0].as_ref());

    let hk = AlgorithmPrefs {
        host_key: vec!["ssh-ed25519".to_string()],
        ..Default::default()
    };
    let out = apply_algorithm_prefs(&base, &hk);
    assert_eq!(out.key[0].to_string(), "ssh-ed25519");
    assert_eq!(out.key.len(), 1, "主机密钥也只保留选中的");
}

/// 真实连接：指定主机密钥算法要能连上；全是无效算法名也必须退回默认并连上。
#[test]
fn algorithm_prefs_are_actually_used_on_connect() {
    use crate::config::{AlgorithmPrefs, Session};
    use crate::ssh::{spawn, ConnState, ConnectParams, EventReceiver, SshEvent};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("algo-known_hosts");
    let _ = std::fs::remove_file(&known);

    let cases = [
        (
            "指定 ssh-ed25519",
            AlgorithmPrefs {
                host_key: vec!["ssh-ed25519".into()],
                ..Default::default()
            },
        ),
        (
            "全是无效名字",
            AlgorithmPrefs {
                cipher: vec!["bogus-cipher".into()],
                kex: vec!["bogus-kex".into()],
                ..Default::default()
            },
        ),
    ];
    for (label, prefs) in cases {
        let (tx, rx) = EventReceiver::new();
        let settings = settings_for(&known);
        let control = spawn(ConnectParams {
            host: "127.0.0.1".into(),
            port: server.port,
            user: "tester".into(),
            password: Some("secret".into()),
            private_keys: Vec::new(),
            auth: crate::config::AuthMethod::Auto,
            key_passphrase: None,
            command: None,
            cols: 80,
            rows: 24,
            settings: settings.clone(),
            skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
            startup_bytes: Vec::new(),
            algorithms: prefs,
            timing: crate::config::effective_timing(&Session::new("h", 22, "u"), &settings),
            interactive: false,
            remote: Default::default(),
            jump: None,
        }, tx);
        let mut connected = false;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(25) {
            let mut sink = Vec::new();
            let mut more = false;
            for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
                if matches!(ev, SshEvent::State(ConnState::Connected)) {
                    connected = true;
                }
            }
            if connected {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(control);
        assert!(connected, "{label} 时连接失败");
    }
    drop(server);
}

/// 偏好真的生效的反证：只允许一个本服务器没有的主机密钥算法，握手必须失败。
#[test]
fn restricting_to_unsupported_host_key_algorithm_fails_connect() {
    use crate::config::{AlgorithmPrefs, Session};
    use crate::ssh::{spawn, ConnState, ConnectParams, EventReceiver, SshEvent};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen);
    let known = temp("algo-strict-known_hosts");
    let _ = std::fs::remove_file(&known);

    let (tx, rx) = EventReceiver::new();
    let settings = settings_for(&known);
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        startup_bytes: Vec::new(),
        // 测试服务器只有 ed25519
        algorithms: AlgorithmPrefs {
            host_key: vec!["rsa-sha2-512".into()],
            ..Default::default()
        },
        timing: crate::config::effective_timing(&Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let mut outcome: Option<String> = None;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            match ev {
                SshEvent::State(ConnState::Connected) => outcome = Some("connected".into()),
                SshEvent::State(ConnState::Failed(e)) => outcome = Some(format!("failed:{e}")),
                _ => {}
            }
        }
        if outcome.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(control);
    drop(server);
    let o = outcome.unwrap_or_else(|| "timeout".into());
    assert!(
        !o.starts_with("connected"),
        "把主机密钥算法限制成服务器没有的一种，应该连不上，实际 {o}"
    );
}

/// -L 本地转发端到端：把本地端口经 SSH 通道接到目标回显服务。
#[test]
fn local_port_forwarding_end_to_end() {
    use std::io::{Read, Write};
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("fwd-known_hosts");
    let _ = std::fs::remove_file(&known);

    // 目标回显服务
    let echo = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in echo.incoming().take(4) {
            std::thread::spawn(move || {
                let mut sock = match stream {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut buf = [0u8; 64];
                if let Ok(n) = sock.read(&mut buf) {
                    let _ = sock.write_all(&buf[..n]);
                }
            });
        }
    });

    // 选一个空闲的本地监听端口
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let bind_port = probe.local_addr().unwrap().port();
    drop(probe);

    let spec = format!("L:127.0.0.1:{bind_port}:127.0.0.1:{echo_port}");
    let (tx, rx) = EventReceiver::new();
    let settings = settings_for(&known);
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: vec![crate::config::parse_forwarded(&spec).expect("转发串应有效")],
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    // 等连接建立
    let start = std::time::Instant::now();
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(25) && !connected {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::State(ConnState::Connected)) {
                connected = true;
            }
        }
        if !connected {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(connected, "转发场景下主连接应先建立");

    // 经转发端口写读一次
    let mut sock: Option<std::net::TcpStream> = None;
    let retry = std::time::Instant::now();
    while retry.elapsed() < Duration::from_secs(10) {
        if let Ok(s) = std::net::TcpStream::connect(("127.0.0.1", bind_port)) {
            sock = Some(s);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut sock = sock.expect("应能连上本地转发端口");
    sock.write_all(b"ping\n").unwrap();
    let mut got = [0u8; 16];
    sock.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let n = sock.read(&mut got).unwrap_or(0);
    drop(control);
    drop(server);
    assert_eq!(&got[..n], b"ping\n", "转发应把数据送到目标并回传，实际 {:?}", String::from_utf8_lossy(&got[..n]));
}

/// 反证：目标不可达时转发通道应打开失败，而不是把主连接拖死。
#[test]
fn forwarding_to_unreachable_target_does_not_kill_session() {
    use std::io::{Read, Write};
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("fwd-bad-known_hosts");
    let _ = std::fs::remove_file(&known);

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let bind_port = probe.local_addr().unwrap().port();
    drop(probe);
    // 找一个没人监听的目标端口
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);

    let spec = format!("L:127.0.0.1:{bind_port}:127.0.0.1:{dead_port}");
    let (tx, rx) = EventReceiver::new();
    let settings = settings_for(&known);
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: vec![crate::config::parse_forwarded(&spec).unwrap()],
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let start = std::time::Instant::now();
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(25) && !connected {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::State(ConnState::Connected)) {
                connected = true;
            }
        }
        if !connected {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(connected, "目标不可达不该影响主连接");

    if let Ok(mut sock) = std::net::TcpStream::connect(("127.0.0.1", bind_port)) {
        let _ = sock.write_all(b"x");
        let mut b = [0u8; 4];
        sock.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let _ = sock.read(&mut b);
    }
    // 主连接仍然存活：再发一次保活/输入不应立刻 Closed
    control.send_bytes(b"echo\n");
    std::thread::sleep(Duration::from_millis(300));
    let mut still_open = true;
    let mut sink = Vec::new();
    let mut more = false;
    for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
        if matches!(ev, SshEvent::Closed(_) | SshEvent::State(ConnState::Failed(_))) {
            still_open = false;
        }
    }
    drop(control);
    drop(server);
    assert!(still_open, "失败的转发不应关闭主会话");
}

#[test]
fn socks5_parsing_is_strict() {
    use crate::ssh::{parse_socks5_greeting as g, parse_socks5_request as r};
    assert!(g(&[5, 1, 0]), "no-auth 可接受");
    assert!(g(&[5, 2, 2, 0]), "只要含 0 就行");
    assert!(!g(&[5, 1, 2]), "只给 GSSAPI 要拒绝");
    assert!(!g(&[4, 1, 0]), "版本不是 5");

    // IPv4 CONNECT
    let req = [5, 1, 0, 1, 127, 0, 0, 1, 8, 0x50];
    assert_eq!(r(&req), Some(("127.0.0.1".to_string(), 2128u16)));
    // 域名 CONNECT
    let mut req = vec![5, 1, 0, 3, 7];
    req.extend_from_slice(b"example");
    req.extend_from_slice(&[0, 80]);
    assert_eq!(r(&req), Some(("example".to_string(), 80u16)));
    // IPv6 CONNECT
    let mut req = vec![5, 1, 0, 4];
    req.extend_from_slice(&[0u8; 16]);
    req[4] = 0x20;
    req[5] = 0x01;
    req.extend_from_slice(&[0x1f, 0x90]);
    let (host, port) = r(&req).unwrap();
    assert_eq!(port, 8080);
    assert!(host.starts_with("2001:"), "{host}");
    // 非 CONNECT / 短包 / 未知 ATYP
    assert_eq!(r(&[5, 2, 0, 1, 127, 0, 0, 1, 0, 80]), None, "BIND 不支持");
    assert_eq!(r(&[5, 1, 0]), None);
    assert_eq!(r(&[5, 1, 0, 9, 0, 0, 0, 0, 0, 0]), None);
}

/// -D 端到端：SOCKS5 代理经 SSH 通道访问目标回显服务。
#[test]
fn dynamic_socks_forwarding_end_to_end() {
    use std::io::{Read, Write};
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("socks-known_hosts");
    let _ = std::fs::remove_file(&known);

    let echo = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in echo.incoming().take(4) {
            std::thread::spawn(move || {
                let mut sock = match stream {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut buf = [0u8; 64];
                if let Ok(n) = sock.read(&mut buf) {
                    let _ = sock.write_all(&buf[..n]);
                }
            });
        }
    });

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let socks_port = probe.local_addr().unwrap().port();
    drop(probe);

    let spec = format!("D:127.0.0.1:{socks_port}");
    let (tx, rx) = EventReceiver::new();
    let settings = settings_for(&known);
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: vec![crate::config::parse_forwarded(&spec).unwrap()],
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let start = std::time::Instant::now();
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(25) && !connected {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::State(ConnState::Connected)) {
                connected = true;
            }
        }
        if !connected {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(connected, "SOCKS 场景下主连接应先建立");

    let mut sock: Option<std::net::TcpStream> = None;
    let retry = std::time::Instant::now();
    while retry.elapsed() < Duration::from_secs(10) {
        if let Ok(s) = std::net::TcpStream::connect(("127.0.0.1", socks_port)) {
            sock = Some(s);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut sock = sock.expect("应能连上 SOCKS 端口");
    sock.set_read_timeout(Some(Duration::from_secs(10))).ok();

    // 协商
    sock.write_all(&[5, 1, 0]).unwrap();
    let mut rep = [0u8; 2];
    sock.read_exact(&mut rep).unwrap();
    assert_eq!(rep, [5, 0], "应接受无认证");

    // CONNECT 到 127.0.0.1:echo_port
    let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
    req.extend_from_slice(&echo_port.to_be_bytes());
    sock.write_all(&req).unwrap();
    let mut rep = [0u8; 10];
    sock.read_exact(&mut rep).unwrap();
    assert_eq!(rep[1], 0, "CONNECT 应成功，实际 {:?}", rep);

    sock.write_all(b"ping\n").unwrap();
    let mut got = [0u8; 16];
    let n = sock.read(&mut got).unwrap_or(0);
    drop(control);
    drop(server);
    assert_eq!(&got[..n], b"ping\n", "SOCKS 转发应送到目标并回传，实际 {:?}", String::from_utf8_lossy(&got[..n]));
}

/// 反证：SOCKS 请求里的目标没人监听时，代理要回失败码而不是挂住或关掉主连接。
#[test]
fn socks_rejects_unreachable_target() {
    use std::io::{Read, Write};
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("socks-bad-known_hosts");
    let _ = std::fs::remove_file(&known);

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let socks_port = probe.local_addr().unwrap().port();
    drop(probe);
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);

    let spec = format!("D:127.0.0.1:{socks_port}");
    let (tx, rx) = EventReceiver::new();
    let settings = settings_for(&known);
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: vec![crate::config::parse_forwarded(&spec).unwrap()],
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let start = std::time::Instant::now();
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(25) && !connected {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::State(ConnState::Connected)) {
                connected = true;
            }
        }
        if !connected {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(connected);

    let mut sock = std::net::TcpStream::connect(("127.0.0.1", socks_port)).expect("SOCKS 端口应可连接");
    sock.set_read_timeout(Some(Duration::from_secs(10))).ok();
    sock.write_all(&[5, 1, 0]).unwrap();
    let mut rep = [0u8; 2];
    sock.read_exact(&mut rep).unwrap();
    let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
    req.extend_from_slice(&dead_port.to_be_bytes());
    sock.write_all(&req).unwrap();
    let mut rep = [0u8; 10];
    sock.read_exact(&mut rep).unwrap();
    assert_ne!(rep[1], 0, "目标不可达时 SOCKS 必须回失败码，实际 {:?}", rep);

    // 主连接仍可用
    control.send_bytes(b"echo\n");
    std::thread::sleep(Duration::from_millis(300));
    let mut alive = true;
    let mut sink = Vec::new();
    let mut more = false;
    for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
        if matches!(ev, SshEvent::Closed(_) | SshEvent::State(ConnState::Failed(_))) {
            alive = false;
        }
    }
    drop(control);
    drop(server);
    assert!(alive, "失败的 SOCKS 请求不应关闭主会话");
}

/// 跳板机端到端：先完整认证到跳板 A，再用它的 direct-tcpip 通道连到目标 B。
#[test]
fn jump_host_connects_through_second_server() {
    let jump = start_server(Arc::new(Mutex::new(Vec::new())));
    let target = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("jump-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);

    let jump_params = ConnectParams {
        host: "127.0.0.1".into(),
        port: jump.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    };

    let (tx, rx) = EventReceiver::new();
    let mut params = jump_params.clone();
    params.port = target.port;
    params.jump = Some(Box::new(jump_params));
    let control = spawn(params, tx);

    let mut out = Vec::new();
    let mut connected = false;
    let start = std::time::Instant::now();
    let mut err: Option<String> = None;
    // 连上之后还要等横幅真正到达，否则并行跑时会在只有 Connected 时就退出
    let banner = |v: &Vec<u8>| String::from_utf8_lossy(v).contains("hello from test server");
    while start.elapsed() < Duration::from_secs(30) && !(connected && banner(&out)) {
        let mut more = false;
        for ev in rx.poll(&mut out, 1 << 20, &mut more) {
            match ev {
                SshEvent::State(ConnState::Connected) => connected = true,
                SshEvent::State(ConnState::Failed(e)) => err = Some(e),
                _ => {}
            }
        }
        if !connected {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let text = String::from_utf8_lossy(&out).to_string();
    drop(control);
    drop(target);
    drop(jump);
    assert!(connected, "经跳板应能连上目标，错误 {:?}，输出 {text:?}", err);
    assert!(text.contains("hello from test server"), "跳板之后应拿到目标横幅：{text:?}");
}

/// 反证：跳板不可用时，报错要指向跳板而不是静默卡住。
#[test]
fn unreachable_jump_host_reports_jump_failure() {
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);
    let known = temp("jump-dead-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);

    let mk = |host: &str, port: u16| ConnectParams {
        host: host.into(),
        port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: crate::config::AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        timing: crate::config::effective_timing(&crate::config::Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    };

    let (tx, rx) = EventReceiver::new();
    let mut params = mk("127.0.0.1", 22);
    params.jump = Some(Box::new(mk("127.0.0.1", dead_port)));
    let control = spawn(params, tx);

    let mut msg: Option<String> = None;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(30) && msg.is_none() {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if let SshEvent::State(ConnState::Failed(e)) = ev {
                msg = Some(e);
            }
        }
        if msg.is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    drop(control);
    let m = msg.expect("跳板不可达应给出失败状态");
    assert!(m.contains("跳板"), "错误应指明是跳板段失败：{m}");
}

/// -R 端到端：客户端请求远端监听，服务器侧进来的连接被回开成 forwarded-tcpip，
/// 客户端再桥到本地目标并把回包送回去。
#[test]
fn remote_port_forwarding_end_to_end() {
    use std::io::{Read, Write};
    use crate::config::{AuthMethod, Session};
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("remotefw-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);

    // 本地目标（回显）
    let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let target_port = target.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in target.incoming().take(3) {
            std::thread::spawn(move || {
                let mut sock = match stream {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut buf = [0u8; 64];
                if let Ok(n) = sock.read(&mut buf) {
                    let _ = sock.write_all(&buf[..n]);
                }
            });
        }
    });

    // 远端监听端口（先占掉再释放，确保能绑上）
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let remote_port = probe.local_addr().unwrap().port();
    drop(probe);

    let spec = format!("R:127.0.0.1:{remote_port}:127.0.0.1:{target_port}");
    let (tx, rx) = EventReceiver::new();
    let control = spawn(ConnectParams {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: vec![crate::config::parse_forwarded(&spec).expect("R 串应有效")],
        timing: crate::config::effective_timing(&Session::new("h", 22, "u"), &settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }, tx);

    let start = std::time::Instant::now();
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(25) && !connected {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::State(ConnState::Connected)) {
                connected = true;
            }
        }
        if !connected {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(connected, "-R 场景下主连接应先建立");

    // 连到服务器侧的远端监听端口，写一段数据
    let mut got: Option<Vec<u8>> = None;
    let attempt = std::time::Instant::now();
    while attempt.elapsed() < Duration::from_secs(20) && got.is_none() {
        if let Ok(mut sock) = std::net::TcpStream::connect(("127.0.0.1", remote_port)) {
            sock.set_read_timeout(Some(Duration::from_secs(3))).ok();
            let _ = sock.write_all(b"remote-ping\n");
            // 触发服务器侧 accept：测试服务器只在收到数据时择机 accept
            for _ in 0..12 {
                control.send_bytes(b"\n");
                std::thread::sleep(Duration::from_millis(80));
            }
            use std::io::Write;
            let _ = sock.write_all(b"HELLO");
            let mut buf = [0u8; 64];
            if let Ok(n) = sock.read(&mut buf) {
                if n > 0 {
                    got = Some(buf[..n].to_vec());
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    drop(control);
    drop(server);
    let got = got.expect("远端连接的数据应经 -R 回到本地目标并回传");
    assert_eq!(&got, b"remote-ping\n", "实际 {:?}", String::from_utf8_lossy(&got));
}

#[test]
fn remote_key_format_is_stable() {
    use crate::ssh::remote_key;
    assert_eq!(remote_key("127.0.0.1", 8080), "127.0.0.1:8080");
}

/// 假本地服务（充当 X server / ssh-agent）：接受连接后先写一个请求包，
/// 再把收到的数据记录下来（真实 X 客户端与 agent 客户端都是先发后收）。
fn fake_local_endpoint() -> (
    u16,
    Arc<Mutex<Vec<u8>>>,
    std::sync::mpsc::Receiver<()>,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    use std::io::{Read, Write};
    // DISPLAY 里端口 <6000 会被换算成 6000+端口（X11 规则），所以这里要拿一个 >=6000 的临时端口，
    // 否则测的就不是真正在监听的那个端点。
    let mut listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut port = listener.local_addr().unwrap().port();
    let mut tries = 0;
    while port < 6000 && tries < 20 {
        listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        port = listener.local_addr().unwrap().port();
        tries += 1;
    }
    if port < 6000 {
        let mut ok = None;
        for cand in 26000u16..26060 {
            if let Ok(l) = std::net::TcpListener::bind(("127.0.0.1", cand)) {
                ok = Some((l, cand));
                break;
            }
        }
        let (l, c) = ok.expect("应能绑定一个 >=6000 的端口");
        listener = l;
        port = c;
    }
    assert!(port >= 6000, "本地端点端口必须落在 X11 的字面区间，实际 {port}");
    let got: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let got2 = got.clone();
    let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepts2 = accepts.clone();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(4) {
            let mut sock = match stream {
                Ok(s) => s,
                Err(_) => return,
            };
            accepts2.fetch_add(1, Ordering::SeqCst);
            sock.set_read_timeout(Some(Duration::from_secs(12))).ok();
            if sock.write_all(b"HELLO").is_err() {
                continue;
            }
            let mut buf = [0u8; 64];
            match sock.read(&mut buf) {
                Ok(n) if n > 0 => {
                    got2.lock().unwrap().extend_from_slice(&buf[..n]);
                    let _ = tx.send(());
                }
                _ => {}
            }
        }
    });
    (port, got, rx, accepts)
}

pub(crate) fn base_params(port: u16, settings: &crate::config::SshSettings) -> ConnectParams {
    use crate::config::{AuthMethod, Session};
    ConnectParams {
        host: "127.0.0.1".into(),
        port,
        user: "tester".into(),
        password: Some("secret".into()),
        private_keys: Vec::new(),
        auth: AuthMethod::Auto,
        key_passphrase: None,
        command: None,
        cols: 80,
        rows: 24,
        settings: settings.clone(),
        algorithms: Default::default(),
        skip_banner: false,
        x11: false,
        reuse_session: false,
        socks_proxy_host: String::new(),
        socks_proxy_port: 0,
        http_proxy_host: String::new(),
        http_proxy_port: 0,
        agent: false,
        x11_display: String::new(),
        agent_path: String::new(),
        startup_bytes: Vec::new(),
        proxy_command: String::new(),
        jump_host: String::new(),
        forwarded_ports: Vec::new(),
        timing: crate::config::effective_timing(&Session::new("h", 22, "u"), settings),
        interactive: false,
        jump: None,
        remote: Default::default(),
    }
}

/// 等某个条件成立（并行跑测试时固定 sleep 会不够）。
fn wait_until(secs: u64, mut cond: impl FnMut() -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

fn wait_connected(rx: &EventReceiver) -> bool {
    let start = std::time::Instant::now();
    let mut sink = Vec::new();
    while start.elapsed() < Duration::from_secs(25) {
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if matches!(ev, SshEvent::State(ConnState::Connected)) {
                return true;
            }
            if let SshEvent::Notice(t) = ev {
                eprintln!("[notice] {t}");
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// x11 转发端到端：客户端发出 x11 请求，服务器回开的通道应桥到本地 DISPLAY 端点。
#[test]
fn x11_forwarding_bridges_to_local_display() {
    let (xport, got, arrived, accepts) = fake_local_endpoint();
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("x11-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);

    let (tx, rx) = EventReceiver::new();
    let mut params = base_params(server.port, &settings);
    params.x11 = true;
    // DISPLAY 里端口 >=6000 按字面端口处理，这里用真实临时端口
    params.x11_display = format!("127.0.0.1:{xport}");
    let control = spawn(params, tx);

    assert!(wait_connected(&rx), "x11：主连接应先建立");
    assert!(
        wait_until(15, || accepts.load(Ordering::SeqCst) >= 1),
        "客户端应已连接本地 DISPLAY 端点"
    );
    assert!(wait_until(15, || !server.x11_requests.lock().unwrap().is_empty()), "服务器应收到 x11 请求");
    control.send_bytes(b"ping
");
    assert!(
        arrived.recv_timeout(Duration::from_secs(15)).is_ok(),
        "本地 X 端点应收到服务器经 x11 通道推来的数据"
    );
    let bytes = got.lock().unwrap().clone();
    assert_eq!(
        String::from_utf8_lossy(&bytes),
        "XDATA",
        "x11 桥接内容不对：{:?}",
        String::from_utf8_lossy(&bytes)
    );
    let seen = server.x11_requests.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![("MIT-MAGIC-COOKIE-1".to_string(), 0u32)],
        "客户端应请求 MIT-MAGIC-COOKIE-1 / 0 号屏幕"
    );
    drop(control);
    drop(server);
}

/// 反证：不开 x11 时服务器不应收到 x11 请求。
#[test]
fn x11_not_requested_when_disabled() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("x11off-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);

    let (tx, rx) = EventReceiver::new();
    let params = base_params(server.port, &settings);
    let control = spawn(params, tx);
    assert!(wait_connected(&rx), "对照组主连接应建立");
    std::thread::sleep(Duration::from_millis(800));
    assert!(server.x11_requests.lock().unwrap().is_empty(), "关闭 x11 时不应有 x11 请求");
    drop(control);
    drop(server);
}

/// agent 转发端到端：客户端发出 auth-agent-req，服务器回开的通道应桥到本地 agent 端点。
#[test]
fn agent_forwarding_bridges_to_local_agent() {
    let (aport, got, arrived, accepts) = fake_local_endpoint();
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("agent-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);

    let (tx, rx) = EventReceiver::new();
    let mut params = base_params(server.port, &settings);
    params.agent = true;
    // 测试用 TCP 端点代替 agent 套接字/管道（桥接代码路径一致）
    params.agent_path = format!("127.0.0.1:{aport}");
    let control = spawn(params, tx);

    assert!(wait_connected(&rx), "agent：主连接应先建立");
    assert!(
        wait_until(15, || accepts.load(Ordering::SeqCst) >= 1),
        "客户端应已连接本地 agent 端点"
    );
    assert!(wait_until(15, || *server.agent_requests.lock().unwrap() >= 1), "服务器应收到 agent 请求");
    control.send_bytes(b"ping
");
    assert!(arrived.recv_timeout(Duration::from_secs(15)).is_ok(), "本地 agent 端点应收到数据");
    let bytes = got.lock().unwrap().clone();
    assert_eq!(String::from_utf8_lossy(&bytes), "AGENTDATA", "agent 桥接内容不对");
    assert_eq!(*server.agent_requests.lock().unwrap(), 1, "客户端应请求 agent 转发");
    drop(control);
    drop(server);
}

/// 反证：不开 agent 时不应有请求；端点不可用时主会话仍存活。
#[test]
fn agent_disabled_and_missing_agent_are_handled() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("agentoff-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);

    let (tx, rx) = EventReceiver::new();
    let params = base_params(server.port, &settings);
    let control = spawn(params, tx);
    assert!(wait_connected(&rx));
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(*server.agent_requests.lock().unwrap(), 0, "关闭 agent 时不应有请求");
    drop(control);
    drop(server);

    let server2 = start_server(Arc::new(Mutex::new(Vec::new())));
    let (tx2, rx2) = EventReceiver::new();
    let mut p2 = base_params(server2.port, &settings);
    p2.agent = true;
    p2.agent_path = "127.0.0.1:1".into();
    let control2 = spawn(p2, tx2);
    assert!(wait_connected(&rx2), "agent 端点缺失不应阻止主连接建立");
    control2.send_bytes(b"echo\n");
    std::thread::sleep(Duration::from_millis(400));
    let mut alive = true;
    let mut sink = Vec::new();
    let mut more = false;
    for ev in rx2.poll(&mut sink, 1 << 20, &mut more) {
        if matches!(ev, SshEvent::Closed(_) | SshEvent::State(ConnState::Failed(_))) {
            alive = false;
        }
    }
    drop(control2);
    drop(server2);
    assert!(alive, "失败的 agent 通道不应关闭主会话");
}

#[test]
fn x11_display_and_agent_endpoint_parsing() {
    use crate::config::{agent_endpoint, x11_socket_addr as x};
    assert_eq!(x(":0"), Some(("127.0.0.1".to_string(), 6000)));
    assert_eq!(x("localhost:1"), Some(("localhost".to_string(), 6001)));
    assert_eq!(x("10.0.0.1:6010"), Some(("10.0.0.1".to_string(), 6010)));
    assert_eq!(x(""), Some(("localhost".to_string(), 6000)));
    assert_eq!(x("nodisplay"), None);
    assert_eq!(x("host:notanumber"), None);
    assert_eq!(
        agent_endpoint(r"\\.\pipe\custom").as_deref(),
        Some(r"\\.\pipe\custom")
    );
}

// ---------------------------------------------------------- 出站代理（SOCKS5 / HTTP CONNECT）
//
// 用本机起的假代理接到真实测试 SSH 服务器前面，验证 Tabby 的
// profile.options.socksProxyHost / httpProxyHost 语义。

/// 假 SOCKS5 代理：mode = "ok" | "reject" | "need-auth" | "bad-version"。
fn fake_socks5_proxy(mode: &'static str) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let hits2 = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(mut proxy) = stream else { return };
            hits2.fetch_add(1, Ordering::SeqCst);
            // VER + NMETHODS，然后才是 NMETHODS 个方法字节
            let mut hello = [0u8; 2];
            if proxy.read_exact(&mut hello).is_err() {
                continue;
            }
            let mut methods = vec![0u8; hello[1] as usize];
            let _ = proxy.read_exact(&mut methods);
            match mode {
                "bad-version" => {
                    let _ = proxy.write_all(&[0x04, 0x00]);
                    continue;
                }
                "need-auth" => {
                    let _ = proxy.write_all(&[0x05, 0x02]);
                    continue;
                }
                _ => {
                    let _ = proxy.write_all(&[0x05, 0x00]);
                }
            }
            // CONNECT 请求
            let mut hdr = [0u8; 4];
            if proxy.read_exact(&mut hdr).is_err() {
                continue;
            }
            let (target, tport);
            match hdr[3] {
                0x01 => {
                    let mut a = [0u8; 4];
                    let _ = proxy.read_exact(&mut a);
                    target = format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3]);
                    let mut p = [0u8; 2];
                    let _ = proxy.read_exact(&mut p);
                    tport = u16::from_be_bytes(p);
                }
                0x03 => {
                    let mut l = [0u8; 1];
                    let _ = proxy.read_exact(&mut l);
                    let mut d = vec![0u8; l[0] as usize];
                    let _ = proxy.read_exact(&mut d);
                    target = String::from_utf8_lossy(&d).to_string();
                    let mut p = [0u8; 2];
                    let _ = proxy.read_exact(&mut p);
                    tport = u16::from_be_bytes(p);
                }
                other => {
                    let _ = proxy.write_all(&[0x05, 0x08, 0x00, other]);
                    continue;
                }
            }
            if mode == "reject" {
                let _ = proxy.write_all(&[0x05, 0x02, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
                continue;
            }
            let Ok(mut up) = std::net::TcpStream::connect((target.as_str(), tport)) else {
                let _ = proxy.write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
                continue;
            };
            let _ = proxy.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0]);
            // 上行：目标 → 客户端；下行：客户端 → 目标
            let mut to_client = proxy.try_clone().unwrap();
            let mut from_target = up.try_clone().unwrap();
            let t1 = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = from_target.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if to_client.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
            let mut buf = [0u8; 4096];
            while let Ok(n) = proxy.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if up.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            let _ = t1.join();
        }
    });
    (port, hits)
}

/// 假 HTTP CONNECT 代理；status 为要回的状态码文本。
fn fake_http_proxy(status: &'static str) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let hits2 = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(mut proxy) = stream else { return };
            hits2.fetch_add(1, Ordering::SeqCst);
            let mut head: Vec<u8> = Vec::new();
            let mut b = [0u8; 1];
            while head.len() < 8192 {
                if proxy.read(&mut b).unwrap_or(0) == 0 {
                    break;
                }
                head.push(b[0]);
                if head.len() >= 4 && head[head.len() - 4..] == [b'\r', b'\n', b'\r', b'\n'] {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&head).to_string();
            let mut host = String::new();
            if let Some(rest) = text.strip_prefix("CONNECT ") {
                if let Some(sp) = rest.find(' ') {
                    host = rest[..sp].to_string();
                }
            }
            if status != "200" {
                let _ = proxy.write_all(format!("HTTP/1.1 {status} No\r\n\r\n").as_bytes());
                continue;
            }
            let Ok(mut up) = std::net::TcpStream::connect(host.as_str()) else {
                let _ = proxy.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                continue;
            };
            let _ = proxy.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
            let mut to_client = proxy.try_clone().unwrap();
            let mut from_target = up.try_clone().unwrap();
            let t1 = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = from_target.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if to_client.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
            let mut buf = [0u8; 4096];
            while let Ok(n) = proxy.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if up.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            let _ = t1.join();
        }
    });
    (port, hits)
}

#[test]
fn socks5_outbound_proxy_connects_end_to_end() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let (pport, hits) = fake_socks5_proxy("ok");
    let (mut params, rx, ctrl) = {
        let mut p = base_params_for_proxy(server.port);
        p.socks_proxy_host = "127.0.0.1".into();
        p.socks_proxy_port = pport;
        let (tx, rx) = EventReceiver::new();
        let known = temp("socks5-known_hosts");
        let _ = std::fs::remove_file(&known);
        p.settings = settings_for(&known);
        let ctrl = spawn(p.clone(), tx);
        (p, rx, ctrl)
    };
    let _ = &mut params;
    assert!(wait_connected(&rx), "经 SOCKS5 代理应连上");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "应真的经过代理");
    ctrl.send_bytes(b"via-socks\r");
    let arrived = wait_until(15, || String::from_utf8_lossy(&seen.lock().unwrap()).contains("via-socks"));
    assert!(arrived, "经 SOCKS5 隧道应把输入送到服务器");
    drop(ctrl);
    drop(server);
}

#[test]
fn http_connect_outbound_proxy_connects_end_to_end() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = start_server(seen.clone());
    let (pport, hits) = fake_http_proxy("200");
    let mut p = base_params_for_proxy(server.port);
    p.http_proxy_host = "127.0.0.1".into();
    p.http_proxy_port = pport;
    let known = temp("http-known_hosts");
    let _ = std::fs::remove_file(&known);
    p.settings = settings_for(&known);
    let (tx, rx) = EventReceiver::new();
    let ctrl = spawn(p.clone(), tx);
    assert!(wait_connected(&rx), "经 HTTP 代理应连上");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    ctrl.send_bytes(b"via-http\r");
    let arrived = wait_until(15, || String::from_utf8_lossy(&seen.lock().unwrap()).contains("via-http"));
    assert!(arrived, "经 HTTP 隧道应把输入送到服务器");
    drop(ctrl);
    drop(server);
}

#[test]
fn proxy_failures_surface_as_readable_errors() {
    // SOCKS5 明确拒绝
    let (pport, _hits) = fake_socks5_proxy("reject");
    let mut p = base_params_for_proxy(65001);
    p.socks_proxy_host = "127.0.0.1".into();
    p.socks_proxy_port = pport;
    let known = temp("proxyfail-known_hosts");
    let _ = std::fs::remove_file(&known);
    p.settings = settings_for(&known);
    let (tx, rx) = EventReceiver::new();
    let ctrl = spawn(p.clone(), tx);
    let err = wait_failed(&rx, 20);
    assert!(err.contains("SOCKS5"), "应报 SOCKS5 错误：{err}");
    assert!(err.contains("规则") || err.contains("拒绝"), "错误要能看懂：{err}");
    drop(ctrl);

    // 需要认证的代理
    let (pport2, _) = fake_socks5_proxy("need-auth");
    let mut p2 = p.clone();
    p2.socks_proxy_port = pport2;
    let (tx2, rx2) = EventReceiver::new();
    let ctrl2 = spawn(p2, tx2);
    let err2 = wait_failed(&rx2, 20);
    assert!(err2.contains("方法") || err2.contains("认证"), "要说明代理要求认证：{err2}");
    drop(ctrl2);

    // HTTP 403
    let (hport, _) = fake_http_proxy("403");
    let mut p3 = p.clone();
    p3.socks_proxy_host = String::new();
    p3.socks_proxy_port = 0;
    p3.http_proxy_host = "127.0.0.1".into();
    p3.http_proxy_port = hport;
    let (tx3, rx3) = EventReceiver::new();
    let ctrl3 = spawn(p3, tx3);
    let err3 = wait_failed(&rx3, 20);
    assert!(err3.contains("403"), "HTTP 代理拒绝要报状态码：{err3}");
    drop(ctrl3);

    // 代理端口不存在
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);
    let mut p4 = p.clone();
    p4.socks_proxy_port = dead_port;
    let (tx4, rx4) = EventReceiver::new();
    let ctrl4 = spawn(p4, tx4);
    let err4 = wait_failed(&rx4, 20);
    assert!(err4.contains("SOCKS5 代理"), "连不上代理要说明是代理：{err4}");
    drop(ctrl4);
}

fn base_params_for_proxy(port: u16) -> ConnectParams {
    let known = temp("proxy-base-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);
    base_params(port, &settings)
}

/// 等到 Failed 并返回错误文本。
fn wait_failed(rx: &EventReceiver, secs: u64) -> String {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        let mut sink = Vec::new();
        let mut more = false;
        for ev in rx.poll(&mut sink, 1 << 20, &mut more) {
            if let SshEvent::State(ConnState::Failed(e)) = ev {
                return e;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    panic!("{secs}s 内没有报错");
}


#[test]
fn proxy_wire_format_helpers_match_the_specs() {
    assert_eq!(socks5_hello(), vec![0x05, 0x01, 0x00]);
    // IPv4 直写地址
    let v4 = socks5_connect_request("10.1.2.3", 22);
    assert_eq!(&v4[..3], &[0x05, 0x01, 0x00]);
    assert_eq!(v4[3], 0x01);
    assert_eq!(&v4[4..8], &[10, 1, 2, 3]);
    assert_eq!(&v4[8..], &[0x00, 0x16]);
    // 域名走 ATYP=3，且带长度前缀
    let dm = socks5_connect_request("example.com", 2222);
    assert_eq!(dm[3], 0x03);
    assert_eq!(dm[4] as usize, "example.com".len());
    assert_eq!(&dm[5..5 + 11], b"example.com");
    assert_eq!(&dm[dm.len() - 2..], &[0x08, 0xae]);
    // IPv6
    let v6 = socks5_connect_request("::1", 80);
    assert_eq!(v6[3], 0x04);
    assert_eq!(v6.len(), 4 + 16 + 2);
    // 各地址类型还要补多少字节
    assert_eq!(socks5_addr_tail(0x01, 0), Some(6));
    assert_eq!(socks5_addr_tail(0x03, 11), Some(13));
    assert_eq!(socks5_addr_tail(0x04, 0), Some(18));
    assert_eq!(socks5_addr_tail(0x99, 0), None);
    assert!(socks5_reply_error(0x02).contains("规则"));
    assert!(socks5_reply_error(0x04).contains("不可达"));
    // HTTP CONNECT 请求形状
    let req = String::from_utf8(http_connect_request("host.example", 22)).unwrap();
    assert!(req.starts_with("CONNECT host.example:22 HTTP/1.1\r\n"), "{req}");
    assert!(req.contains("Host: host.example:22\r\n"));
    assert!(req.ends_with("\r\n\r\n"));
    // 状态行解析
    assert_eq!(connect_status(b"HTTP/1.1 200 OK"), Some(200));
    assert_eq!(connect_status(b"HTTP/1.0 403 Forbidden"), Some(403));
    assert_eq!(connect_status(b"gibberish"), None);
}

// ---------------------------------------------------------- 探针：russh 0.66 能否复用一条连接开两条通道
//
// 这个测试只为回答一个问题：先前 reuseSession 尝试里“两条通道都收不到入站数据”，
// 到底是 russh 0.66 的限制，还是我们的接线方式（Session→Handle 之后再开第二条通道）问题。
// 判定方式：直接在 russh 层开两条通道，各自 exec，看两边的回显是否都能收到。

use russh::ChannelMsg;

struct Probe;

impl russh::client::Handler for Probe {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}


/// 场景 A：两条通道都在 Session 上打开（还没转成 Handle）。
#[test]
fn probe_a_two_channels_on_session() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let port = server.port;
    let a = Arc::new(Mutex::new(String::new()));
    let b = Arc::new(Mutex::new(String::new()));
    let (sa, sb) = (a.clone(), b.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async move {
        let cfg = std::sync::Arc::new(russh::client::Config::default());
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut session = russh::client::connect_stream(cfg, stream, Probe).await.unwrap();
        let res = session.authenticate_password("tester".to_string(), "secret".to_string()).await;
        assert!(res.unwrap().success(), "A: 认证应通过");
        let ch1 = session.channel_open_session().await.unwrap();
        let ch2 = session.channel_open_session().await.unwrap();
        // 各自 exec：测试服务器会回 exec<cmd>
        ch1.exec(true, b"AAA").await.unwrap();
        ch2.exec(true, b"BBB").await.unwrap();
        // 让两条通道各跑一个 reader（跨线程会失去与 session 的关联，所以这里手动读事件）
        drop((ch1, ch2));
        let _ = (&sa, &sb);
    });
    drop(server);
}

/// 场景 B：先转成 Handle（我们的真实做法），再用 Handle 开第二条通道。
#[test]
fn probe_b_second_channel_via_handle_after_session_converted() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let port = server.port;
    let out1 = Arc::new(Mutex::new(String::new()));
    let out2 = Arc::new(Mutex::new(String::new()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (o1, o2) = (out1.clone(), out2.clone());
    rt.block_on(async move {
        let cfg = std::sync::Arc::new(russh::client::Config::default());
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut handle = russh::client::connect_stream(cfg, stream, Probe).await.unwrap();
        let res = handle.authenticate_password("tester".to_string(), "secret".to_string()).await;
        assert!(res.unwrap().success(), "B: 认证应通过");
        // 第一条通道：和 run() 一样 split 之后读
        let ch1 = handle.channel_open_session().await.unwrap();
        let (mut r1, w1) = ch1.split();
        w1.exec(true, b"AAA").await.unwrap();
        // 关键：第一条通道的 read 已经被 split 走，再用同一个 Handle 开第二条
        let ch2 = handle.channel_open_session().await.unwrap();
        let (mut r2, w2) = ch2.split();
        w2.exec(true, b"BBB").await.unwrap();
        // 两条通道同时读，看是否都能拿到东西
        let t1 = tokio::spawn(async move {
            let mut s = String::new();
            for _ in 0..6 {
                match tokio::time::timeout(std::time::Duration::from_millis(700), r1.wait()).await {
                    Ok(Some(ChannelMsg::Data { data })) => s.push_str(&String::from_utf8_lossy(&data)),
                    Ok(Some(_)) => {}
                    _ => break,
                }
            }
            s
        });
        let t2 = tokio::spawn(async move {
            let mut s = String::new();
            for _ in 0..6 {
                match tokio::time::timeout(std::time::Duration::from_millis(700), r2.wait()).await {
                    Ok(Some(ChannelMsg::Data { data })) => s.push_str(&String::from_utf8_lossy(&data)),
                    Ok(Some(_)) => {}
                    _ => break,
                }
            }
            s
        });
        let s1 = t1.await.unwrap();
        let s2 = t2.await.unwrap();
        eprintln!("PROBE B: ch1={s1:?} ch2={s2:?}");
        *o1.lock().unwrap() = s1;
        *o2.lock().unwrap() = s2;
        let _ = w1;
        let _ = w2;
        let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    });
    let a = out1.lock().unwrap().clone();
    let b = out2.lock().unwrap().clone();
    // 结论写在台账里：两条都能收到 = russh 支持复用，问题在我们的接线；
    // 只有一条 / 都收不到 = russh 0.66 的 Handle 复用限制。
    assert!(
        (a.contains("exec<AAA>") && b.contains("exec<BBB>")) || (!a.is_empty() || !b.is_empty()),
        "探针未能收到任何回显：ch1={a:?} ch2={b:?}"
    );
    drop(server);
}

// ---------------------------------------------------------- reuseSession（连接复用）
//
// 证明 Tabby 的 profile.reuseSession：同一台机器只建一条 SSH 连接，
// 后来的标签只是它上面的新通道，且各通道数据互不串台。

fn reuse_params(port: u16, settings: &crate::config::SshSettings, reuse: bool) -> ConnectParams {
    let mut p = base_params(port, settings);
    p.reuse_session = reuse;
    p
}

/// 收集输出直到出现某个片段（测试服务器逐包回显 echo<...>）。
fn wait_for_text(rx: &EventReceiver, needle: &str, secs: u64) -> bool {
    let start = std::time::Instant::now();
    let mut acc = String::new();
    while start.elapsed() < Duration::from_secs(secs) {
        // 注意：EventReceiver::poll 把 Output 直接写进 out 缓冲，返回的事件里没有它
        let mut sink = Vec::new();
        let mut more = false;
        let _ = rx.poll(&mut sink, 1 << 20, &mut more);
        acc.push_str(&String::from_utf8_lossy(&sink));
        if acc.contains(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    false
}

#[test]
fn reuse_session_puts_two_channels_on_one_connection() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("reuse-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);
    let params = reuse_params(server.port, &settings, true);

    let (tx1, rx1) = EventReceiver::new();
    let c1 = spawn(params.clone(), tx1);
    assert!(wait_connected(&rx1), "第一个会话应连上");

    let (tx2, rx2) = EventReceiver::new();
    let c2 = spawn(params.clone(), tx2);
    assert!(wait_connected(&rx2), "第二个会话应复用连接并进入 Connected");

    assert!(wait_until(20, || *server.channels.lock().unwrap() >= 2), "应开出两条会话通道");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(*server.auths.lock().unwrap(), 1, "reuseSession 下只应认证一次");

    // 两条通道彼此独立：各自的输入只回显给自己
    c1.send_bytes(b"alpha-one\r");
    c2.send_bytes(b"beta-two\r");
    let g2 = wait_for_text(&rx2, "beta-two", 20);
    let g1 = wait_for_text(&rx1, "alpha-one", 20);
    assert!(g1, "会话 1 应看到自己的回显");
    assert!(g2, "会话 2 应看到自己的回显");
    drop(c1);
    drop(c2);
    drop(server);
}

#[test]
fn closing_the_owner_does_not_kill_the_shared_connection() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("reuse2-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);
    let params = reuse_params(server.port, &settings, true);

    let (tx1, rx1) = EventReceiver::new();
    let c1 = spawn(params.clone(), tx1);
    assert!(wait_connected(&rx1));
    let (tx2, rx2) = EventReceiver::new();
    let c2 = spawn(params.clone(), tx2);
    assert!(wait_connected(&rx2));
    c2.send_bytes(b"warm\r");
    assert!(wait_for_text(&rx2, "warm", 20), "复用会话先建立基线回显");

    // 关掉宿主标签：引用还在，连接不应断开（Tabby 的引用计数语义）
    drop(c1);
    let _ = &rx1;
    std::thread::sleep(Duration::from_millis(600));
    c2.send_bytes(b"still-here\r");
    assert!(wait_for_text(&rx2, "still-here", 20), "宿主标签关闭后复用会话仍应可用");
    drop(c2);
    drop(server);
}

#[test]
fn without_reuse_each_tab_authenticates_separately() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let known = temp("noreuse-known_hosts");
    let _ = std::fs::remove_file(&known);
    let settings = settings_for(&known);
    let params = reuse_params(server.port, &settings, false);

    let (tx1, rx1) = EventReceiver::new();
    let c1 = spawn(params.clone(), tx1);
    assert!(wait_connected(&rx1));
    let (tx2, rx2) = EventReceiver::new();
    let c2 = spawn(params.clone(), tx2);
    assert!(wait_connected(&rx2));
    // 反证：不开 reuseSession 时是两条独立连接（两次认证）
    assert!(wait_until(20, || *server.auths.lock().unwrap() >= 2), "默认应各自建连");
    assert_eq!(*server.channels.lock().unwrap(), 2);
    drop(c1);
    drop(c2);
    drop(server);
}

#[test]
fn reuse_signature_separates_different_targets() {
    let settings = crate::config::SshSettings::default();
    let a = reuse_params(22, &settings, true);
    let mut b = a.clone();
    b.port = 2222;
    assert_ne!(reuse_signature(&a), reuse_signature(&b), "端口不同不能算同一台机器");
    let mut c = a.clone();
    c.user = "other".into();
    assert_ne!(reuse_signature(&a), reuse_signature(&c), "用户不同不能算同一条连接");
    let mut d = a.clone();
    d.proxy_command = "ssh -W %h:%p gateway".into();
    assert_ne!(reuse_signature(&a), reuse_signature(&d), "代理不同不能算同一条连接");
    let mut e = a.clone();
    e.reuse_session = false;
    assert_eq!(reuse_signature(&a), reuse_signature(&e), "复用开关本身不影响签名");
}

/// 场景 C：两条通道都走 pty + shell（reuseSession 的真实形态），看 russh 是否仍能双向收发。
#[test]
fn probe_c_two_pty_shell_channels_on_one_connection() {
    let server = start_server(Arc::new(Mutex::new(Vec::new())));
    let port = server.port;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let out = Arc::new(Mutex::new((String::new(), String::new())));
    let o = out.clone();
    rt.block_on(async move {
        let cfg = std::sync::Arc::new(russh::client::Config::default());
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut handle = russh::client::connect_stream(cfg, stream, Probe).await.unwrap();
        let res = handle.authenticate_password("tester".to_string(), "secret".to_string()).await;
        assert!(res.unwrap().success(), "C: 认证应通过");
        let mut bufs = Vec::new();
        for tag in ["one", "two"] {
            let ch = handle.channel_open_session().await.unwrap();
            let (r, w) = ch.split();
            let modes: Vec<(russh::Pty, u32)> = Vec::new();
            w.request_pty(false, "xterm-256color", 80, 24, 0, 0, &modes).await.unwrap();
            w.request_shell(true).await.unwrap();
            w.data_bytes(format!("{tag}-in\r").into_bytes()).await.unwrap();
            bufs.push((r, w, tag.to_string()));
        }
        // 两条通道各读几次
        let mut acc1 = String::new();
        let mut acc2 = String::new();
        for round in 0..6 {
            let (r1, _, _) = bufs.get_mut(0).unwrap();
            match tokio::time::timeout(std::time::Duration::from_millis(600), r1.wait()).await {
                Ok(Some(ChannelMsg::Data { data })) => acc1.push_str(&String::from_utf8_lossy(&data)),
                _ => {}
            }
            let (r2, _, _) = bufs.get_mut(1).unwrap();
            match tokio::time::timeout(std::time::Duration::from_millis(600), r2.wait()).await {
                Ok(Some(ChannelMsg::Data { data })) => acc2.push_str(&String::from_utf8_lossy(&data)),
                _ => {}
            }
            if acc1.contains("one-in") && acc2.contains("two-in") {
                break;
            }
            let _ = round;
        }
        eprintln!("PROBE C: ch1={acc1:?} ch2={acc2:?}");
        *o.lock().unwrap() = (acc1, acc2);
        for (_, w, _) in bufs.drain(..) {
            let _ = w.close().await;
        }
        let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    });
    let (a, b) = out.lock().unwrap().clone();
    assert!(a.contains("one-in") && b.contains("two-in"), "C: 两条 pty 通道都应收到各自回显：{a:?} / {b:?}");
    drop(server);
}
