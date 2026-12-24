//! russh 客户端：在独立线程 + current-thread tokio 运行时里跑一条连接，
//! 与 UI 之间用通道交换字节、状态与需要人工确认的问题。

use std::path::PathBuf;
use std::sync::mpsc::{Sender, TryRecvError};
use std::time::Duration;

use russh::client::{self, KeyboardInteractiveAuthResponse};
use russh::keys::known_hosts::{check_known_hosts_path, learn_known_hosts_path};
use russh::keys::{load_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};

use crate::config::{AuthMethod, HostKeyMode, SshSettings};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnState {
    Idle,
    Connecting,
    Handshake,
    Authenticating,
    Connected,
    Failed(String),
    Closed,
}

impl ConnState {
    pub fn label(&self) -> String {
        match self {
            ConnState::Idle => "未连接".into(),
            ConnState::Connecting => "正在连接…".into(),
            ConnState::Handshake => "协商加密算法…".into(),
            ConnState::Authenticating => "认证中…".into(),
            ConnState::Connected => "已连接".into(),
            ConnState::Failed(e) => format!("失败：{e}"),
            ConnState::Closed => "已断开".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyAnswer {
    Reject,
    AcceptOnce,
    AcceptAndSave,
}

#[derive(Clone, Debug)]
pub enum AskKind {
    Password,
    KeyPassphrase,
    KeyboardInteractive,
    Username,
}

pub enum SshEvent {
    State(ConnState),
    Output(Vec<u8>),
    Banner(String),
    HostKey {
        host: String,
        port: u16,
        algo: String,
        fingerprint: String,
        line: String,
        changed: bool,
        respond: Sender<HostKeyAnswer>,
    },
    Ask {
        kind: AskKind,
        prompt: String,
        echo: bool,
        respond: Sender<String>,
    },
    /// 连接过程中的提示（转发建立成功/失败、未实现功能等）。
    Notice(String),
    /// 认证最终被拒：界面应删掉本机保存的口令（Tabby 的 deletePassword）。
    AuthRejected,
    /// 现场输入的口令认证成功，界面可以提示用户保存。
    PasswordOk(String),
    Closed(Option<u32>),
}

#[derive(Clone, Debug)]
pub struct ConnectParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    /// 按顺序尝试的私钥（Tabby 的 privateKeys[]）。
    pub private_keys: Vec<PathBuf>,
    pub key_passphrase: Option<String>,
    /// 认证方式偏好（Tabby 的 profile.auth）。
    pub auth: AuthMethod,
    pub command: Option<String>,
    pub cols: u32,
    pub rows: u32,
    pub settings: SshSettings,
    /// 算法偏好（Tabby: profile.options.algorithms）。
    pub algorithms: crate::config::AlgorithmPrefs,
    /// 外部隧道命令（Tabby: options.proxyCommand）。
    pub proxy_command: String,
    /// 跳板机地址（Tabby: options.jumpHost）。
    pub jump_host: String,
    /// 已解析好的跳板连接参数。
    pub jump: Option<Box<ConnectParams>>,
    /// -R 的共享映射表（run() 登记，handler 在收到转发通道时查）
    #[allow(clippy::type_complexity)]
    pub remote: RemoteMap,
    /// 端口转发（Tabby: options.forwardedPorts，转发引擎在下一批）。
    pub forwarded_ports: Vec<crate::config::ForwardedPort>,
    /// X11 转发（Tabby: options.x11）。
    pub x11: bool,
    /// 复用已有连接（Tabby: profile.reuseSession）。
    pub reuse_session: bool,
    /// 出站代理（Tabby: options.socksProxyHost / httpProxyHost）。
    pub socks_proxy_host: String,
    pub socks_proxy_port: u16,
    pub http_proxy_host: String,
    pub http_proxy_port: u16,
    /// agent 转发（Tabby: options.agentForward）。
    pub agent: bool,
    /// 本地 X 显示与 agent 端点
    pub x11_display: String,
    pub agent_path: String,
    /// 不显示服务器 banner（Tabby: options.skipBanner）。
    pub skip_banner: bool,
    /// shell 起来后要敲进去的字节（cwd + 登录后命令）。
    pub startup_bytes: Vec<u8>,
    /// 已解析好的时序（全局 + 配置文件覆盖）。
    pub timing: crate::config::EffectiveSshTiming,
    /// 允许在认证失败时向用户询问口令。
    pub interactive: bool,
}

pub struct SshControl {
    pub input: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    pub resize: tokio::sync::mpsc::Sender<(u32, u32)>,
    pub shutdown: tokio::sync::mpsc::Sender<()>,
    /// 复用连接时的引用守卫；普通连接为 None。只靠 Drop 生效。
    #[allow(dead_code)]
    guard: Option<PoolGuard>,
}

impl SshControl {
    /// 测试里手工构造控制对象用的入口（生产路径走 `spawn`）。
    #[cfg(test)]
    pub fn new(
        input: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
        resize: tokio::sync::mpsc::Sender<(u32, u32)>,
        shutdown: tokio::sync::mpsc::Sender<()>,
    ) -> SshControl {
        SshControl { input, resize, shutdown, guard: None }
    }

    /// 本机 shell 用的构造入口：终端层拿到的控制对象与 SSH 会话完全同型，
    /// 只是另一端接的是 ConPTY 而不是远端 channel。
    pub(crate) fn local(
        input: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
        resize: tokio::sync::mpsc::Sender<(u32, u32)>,
        shutdown: tokio::sync::mpsc::Sender<()>,
    ) -> SshControl {
        SshControl { input, resize, shutdown, guard: None }
    }

    pub fn send_bytes(&self, data: &[u8]) {
        let _ = self.input.send(data.to_vec());
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        // 容量很小，丢掉过时的尺寸请求没有副作用。
        let _ = self.resize.try_send((cols, rows));
    }
}

impl Drop for SshControl {
    fn drop(&mut self) {
        let _ = self.shutdown.try_send(());
    }
}

/// 启动一条 SSH 会话线程。
pub fn spawn(params: ConnectParams, events: Sender<SshEvent>) -> SshControl {
    if params.reuse_session {
        let sig = reuse_signature(&params);
        if let Some((attach, refs)) = pool_acquire(&sig) {
            let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
            let (rz_tx, rz_rx) = tokio::sync::mpsc::channel(4);
            let (sh_tx, sh_rx) = tokio::sync::mpsc::channel(1);
            let req = AttachReq {
                cols: params.cols.max(2) as u32,
                rows: params.rows.max(2) as u32,
                term: params.settings.term.clone(),
                locale: params.settings.locale.clone(),
                startup: params.startup_bytes.clone(),
                ev: events.clone(),
                input: in_rx,
                resize: rz_rx,
                shutdown: sh_rx,
            };
            if attach.send(req).is_ok() {
                return SshControl {
                    input: in_tx,
                    resize: rz_tx,
                    shutdown: sh_tx,
                    guard: Some(PoolGuard { sig, refs }),
                };
            }
            pool_release(&sig, &refs);
        }
    }
    let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
    let (rz_tx, rz_rx) = tokio::sync::mpsc::channel(4);
    let (sh_tx, sh_rx) = tokio::sync::mpsc::channel(1);
    let host = params.host.clone();
    let _ = std::thread::Builder::new()
        .name(format!("ssh-{host}"))
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let Ok(rt) = rt else { return };
            let ev = events.clone();
            let result = rt.block_on(run(params.clone(), events, in_rx, rz_rx, sh_rx));
            if let Err(e) = result {
                let _ = ev.send(SshEvent::State(ConnState::Failed(e)));
            }
        });
    SshControl {
        input: in_tx,
        resize: rz_tx,
        shutdown: sh_tx,
        guard: None,
    }
}

struct UiBridge {
    ev: Sender<SshEvent>,
}

impl UiBridge {
    fn state(&self, s: ConnState) {
        let _ = self.ev.send(SshEvent::State(s));
    }
    fn output(&self, data: &[u8]) {
        let _ = self.ev.send(SshEvent::Output(data.to_vec()));
    }
}

fn ask_host_key(
    ev: &Sender<SshEvent>,
    host: &str,
    port: u16,
    key: &PublicKeyOrCertificate,
    changed: bool,
    timeout: Duration,
) -> HostKeyAnswer {
    let pk = key.public_key();
    let algo = pk.algorithm().to_string();
    let fp = pk.fingerprint(HashAlg::Sha256);
    let digest = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .encode(fp.as_bytes())
            .trim_end_matches('=')
            .to_string()
    };
    let line = pk
        .to_openssh()
        .unwrap_or_else(|_| format!("{algo} <无法编码公钥>"));
    let (tx, rx) = std::sync::mpsc::channel();
    if ev
        .send(SshEvent::HostKey {
            host: host.to_string(),
            port,
            algo,
            fingerprint: format!("{}:{}", fp.prefix(), digest),
            line,
            changed,
            respond: tx,
        })
        .is_err()
    {
        return HostKeyAnswer::Reject;
    }
    match rx.recv_timeout(timeout) {
        Ok(a) => a,
        Err(_) => HostKeyAnswer::Reject,
    }
}

fn ask_text(
    ev: &Sender<SshEvent>,
    kind: AskKind,
    prompt: String,
    echo: bool,
    timeout: Duration,
) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    if ev.send(SshEvent::Ask { kind, prompt, echo, respond: tx }).is_err() {
        return None;
    }
    rx.recv_timeout(timeout).ok().filter(|s| !s.is_empty())
}

/// 一次认证尝试。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attempt {
    /// 第 N 个私钥（Tabby 的 privateKeys[] 下标）。
    PublicKey(usize),
    Password(Option<String>),
    KeyboardInteractive(Option<String>),
}

/// 认证计划顺序，对齐 Tabby `ssh.ts` 的 init()：
/// 公钥 → 保存的密码 → 用保存的密码做交互式 → 交互式 → 现场询问密码。
pub fn auth_plan(auth: AuthMethod, keys: usize, saved: Option<String>, interactive: bool) -> Vec<Attempt> {
    let mut v = Vec::new();
    match auth {
        AuthMethod::Auto => {
            for i in 0..keys {
                v.push(Attempt::PublicKey(i));
            }
            if saved.is_some() {
                v.push(Attempt::Password(saved.clone()));
                v.push(Attempt::KeyboardInteractive(saved.clone()));
            }
            v.push(Attempt::KeyboardInteractive(None));
            if interactive {
                v.push(Attempt::Password(None));
            }
        }
        AuthMethod::PublicKey => {
            for i in 0..keys {
                v.push(Attempt::PublicKey(i));
            }
        }
        AuthMethod::Password => {
            if saved.is_some() {
                v.push(Attempt::Password(saved));
            }
            if interactive {
                v.push(Attempt::Password(None));
            }
        }
        AuthMethod::KeyboardInteractive => {
            if saved.is_some() {
                v.push(Attempt::KeyboardInteractive(saved));
            }
            if interactive {
                v.push(Attempt::KeyboardInteractive(None));
            }
        }
    }
    v
}

/// Tabby 在连接前会展开 `$NAME` / `${NAME}`，方便从别的脚本粘贴主机名或用户名。
pub fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '$'
            && i + 1 < bytes.len()
            && (bytes[i + 1] == '{' || bytes[i + 1].is_alphabetic() || bytes[i + 1] == '_')
        {
            let braced = bytes[i + 1] == '{';
            let start = if braced { i + 2 } else { i + 1 };
            let mut j = start;
            while j < bytes.len() && (bytes[j].is_alphanumeric() || bytes[j] == '_') && !(braced && bytes[j] == '}') {
                j += 1;
            }
            let name: String = bytes[start..j].iter().collect();
            let closed = braced && j < bytes.len() && bytes[j] == '}';
            if !braced && j == start {
                out.push(bytes[i]);
                i += 1;
                continue;
            }
            if closed || !braced {
                match std::env::var(&name) {
                    Ok(v) => {
                        out.push_str(&v);
                        i = if braced { j + 1 } else { j };
                    }
                    // 变量不存在时原样保留，和 Tabby 一样不猜值
                    Err(_) => {
                        out.push('$');
                        i += 1;
                    }
                }
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// 把配置里的算法名套到 russh 的默认偏好上。
///
/// 语义对齐 Tabby 的 Ciphers 页：那是“勾选启用哪些”，所以**非空列表 = 只允许这些**（按给定顺序）；
/// 不认识的名字忽略；如果过滤后一个都不剩（全是笔误），退回默认顺序，
/// 免得一个拼错的算法名让配置文件彻底连不上。
pub fn apply_algorithm_prefs(
    defaults: &russh::Preferred,
    prefs: &crate::config::AlgorithmPrefs,
) -> russh::Preferred {
    fn restrict<T: Clone + AsRef<str>>(list: &[T], want: &[String]) -> Vec<T> {
        if want.is_empty() {
            return list.to_vec();
        }
        let mut out: Vec<T> = Vec::new();
        for name in want {
            let n = name.trim();
            if n.is_empty() {
                continue;
            }
            if let Some(x) = list.iter().find(|x| x.as_ref() == n && !out.iter().any(|y| y.as_ref() == n)) {
                out.push(x.clone());
            }
        }
        if out.is_empty() {
            list.to_vec()
        } else {
            out
        }
    }

    fn restrict_key(list: &[russh::keys::Algorithm], want: &[String]) -> Vec<russh::keys::Algorithm> {
        if want.is_empty() {
            return list.to_vec();
        }
        let mut out: Vec<russh::keys::Algorithm> = Vec::new();
        for name in want {
            let n = name.trim();
            if n.is_empty() {
                continue;
            }
            if let Some(a) = list.iter().find(|a| a.to_string() == n && !out.iter().any(|y| y.to_string() == n)) {
                out.push(a.clone());
            }
        }
        if out.is_empty() {
            list.to_vec()
        } else {
            out
        }
    }

    use std::borrow::Cow;
    if prefs.is_empty() {
        return defaults.clone();
    }
    russh::Preferred {
        kex: Cow::Owned(restrict(&defaults.kex.iter().cloned().collect::<Vec<_>>(), &prefs.kex)),
        cipher: Cow::Owned(restrict(
            &defaults.cipher.iter().cloned().collect::<Vec<_>>(),
            &prefs.cipher,
        )),
        mac: Cow::Owned(restrict(&defaults.mac.iter().cloned().collect::<Vec<_>>(), &prefs.mac)),
        compression: Cow::Owned(restrict(
            &defaults.compression.iter().cloned().collect::<Vec<_>>(),
            &prefs.compression,
        )),
        key: Cow::Owned(restrict_key(
            &defaults.key.iter().cloned().collect::<Vec<_>>(),
            &prefs.host_key,
        )),
        ..defaults.clone()
    }
}


/// proxyCommand 用的双向流：子进程 stdout 读、stdin 写。
/// 子进程随流一起析构（kill_on_drop），不会留孤儿进程。
struct Duplex {
    read: tokio::process::ChildStdout,
    write: tokio::process::ChildStdin,
    _child: tokio::process::Child,
}

impl tokio::io::AsyncRead for Duplex {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.read).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for Duplex {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.write).poll_write(cx, data)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.write).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.write).poll_shutdown(cx)
    }
}

/// 起 proxyCommand。Tabby 一样不经过 shell，并在有元字符时直接拒绝。
async fn spawn_proxy(cmd: &str) -> Result<Duplex, String> {
    crate::config::check_proxy_command(cmd)?;
    let (prog, args) = crate::config::split_command(cmd);
    if prog.is_empty() {
        return Err("proxyCommand 为空".into());
    }
    let mut child = tokio::process::Command::new(&prog)
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("启动 proxyCommand 失败（{prog}）：{e}"))?;
    let write = child.stdin.take().ok_or("proxyCommand 没有 stdin")?;
    let read = child.stdout.take().ok_or("proxyCommand 没有 stdout")?;
    Ok(Duplex { read, write, _child: child })
}



/// russh 的 Handle 不是 Clone，转发任务用 Arc<Mutex<Handle>> 共享它：
/// 只在“打开通道”这一小段持锁，数据复制在通道自己的流上进行，不阻塞终端。
type SharedHandle = std::sync::Arc<tokio::sync::Mutex<russh::client::Handle<SshHandler>>>;

/// SOCKS5 CONNECT 请求解析（纯函数，便于测试）。
/// 输入是客户端发来的请求报文（含 VER CMD RSV ATYP …），输出目标地址与端口。
pub fn parse_socks5_request(buf: &[u8]) -> Option<(String, u16)> {
    if buf.len() < 7 || buf[0] != 5 || buf[1] != 1 {
        return None;
    }
    match buf[3] {
        1 => {
            if buf.len() < 10 {
                return None;
            }
            let ip = format!("{}.{}.{}.{}", buf[4], buf[5], buf[6], buf[7]);
            Some((ip, u16::from_be_bytes([buf[8], buf[9]])))
        }
        3 => {
            let len = buf[4] as usize;
            if buf.len() < 5 + len + 2 {
                return None;
            }
            let host = std::str::from_utf8(&buf[5..5 + len]).ok()?.to_string();
            let p = buf.len() - 2;
            Some((host, u16::from_be_bytes([buf[p], buf[p + 1]])))
        }
        4 => {
            if buf.len() < 22 {
                return None;
            }
            let mut segs = Vec::with_capacity(8);
            for i in (0..16).step_by(2) {
                segs.push(format!("{:x}", u16::from_be_bytes([buf[4 + i], buf[5 + i]])));
            }
            Some((format!("{}", segs.join(":")), u16::from_be_bytes([buf[20], buf[21]])))
        }
        _ => None,
    }
}

/// SOCKS5 版本协商：只支持“无需认证”（方法 0）。
pub fn parse_socks5_greeting(buf: &[u8]) -> bool {
    buf.len() >= 3 && buf[0] == 5 && buf[1] > 0 && buf[2..2 + buf[1] as usize].contains(&0)
}

/// 建立 -D 动态转发：本地 SOCKS5 代理，CONNECT 走 direct-tcpip。
async fn spawn_dynamic_forwards(shared: SharedHandle, ports: &[crate::config::ForwardedPort]) -> Vec<String> {
    use crate::config::PortForwardType;
    let mut bound = Vec::new();
    for f in ports.iter().filter(|f| f.ptype == PortForwardType::Dynamic) {
        let listen = format!("{}:{}", f.host, f.port);
        let listener = match tokio::net::TcpListener::bind(&listen).await {
            Ok(l) => l,
            Err(e) => {
                log::warn!("SOCKS 监听 {listen} 失败：{e}");
                continue;
            }
        };
        let sh = shared.clone();
        let origin = listen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _peer)) = listener.accept().await else { break };
                let sh = sh.clone();
                let origin = origin.clone();
                tokio::spawn(async move {
                    let _ = serve_socks5(sock, sh, origin).await;
                });
            }
        });
        bound.push(listen);
    }
    bound
}

/// 单个 SOCKS5 连接：协商 → CONNECT → 把 TCP 接到 SSH 通道。
async fn serve_socks5(
    mut sock: tokio::net::TcpStream,
    shared: SharedHandle,
    origin: String,
) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // 先读 2 字节（VER, NMETHODS），再读 NMETHODS 个方法字节
    let mut head = [0u8; 2];
    sock.read_exact(&mut head).await.map_err(|e| e.to_string())?;
    let nmethods = head[1] as usize;
    let mut methods = vec![0u8; nmethods];
    sock.read_exact(&mut methods).await.map_err(|e| e.to_string())?;
    let mut greeting = head.to_vec();
    greeting.extend_from_slice(&methods);
    if !parse_socks5_greeting(&greeting) {
        // 只支持无认证：0x02 = 没有可用方法
        let _ = sock.write_all(&[5, 0xFF]).await;
        return Err("SOCKS 认证方式不被支持".into());
    }
    sock.write_all(&[5, 0]).await.map_err(|e| e.to_string())?;

    // VER CMD RSV ATYP，然后按地址类型读剩余部分
    let mut fixed = [0u8; 4];
    sock.read_exact(&mut fixed).await.map_err(|e| e.to_string())?;
    let mut buf = fixed.to_vec();
    match fixed[3] {
        1 => {
            let mut rest = [0u8; 6];
            sock.read_exact(&mut rest).await.map_err(|e| e.to_string())?;
            buf.extend_from_slice(&rest);
        }
        3 => {
            let mut len = [0u8; 1];
            sock.read_exact(&mut len).await.map_err(|e| e.to_string())?;
            buf.extend_from_slice(&len);
            let mut rest = vec![0u8; len[0] as usize + 2];
            sock.read_exact(&mut rest).await.map_err(|e| e.to_string())?;
            buf.extend_from_slice(&rest);
        }
        4 => {
            let mut rest = [0u8; 18];
            sock.read_exact(&mut rest).await.map_err(|e| e.to_string())?;
            buf.extend_from_slice(&rest);
        }
        _ => {}
    }
    let Some((host, port)) = parse_socks5_request(&buf) else {
        // 0x07 = 不支持的地址类型/命令
        let _ = sock.write_all(&[5, 0x07, 0, 1, 0, 0, 0, 0, 0, 0]).await;
        return Err("SOCKS 请求无法解析".into());
    };

    let opened = {
        let guard = &mut *shared.lock().await;
        guard.channel_open_direct_tcpip(host.clone(), u32::from(port), origin.clone(), 0).await
    };
    let channel = match opened {
        Ok(c) => c,
        Err(_) => {
            let _ = sock.write_all(&[5, 0x05, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            return Err(format!("无法连接 {host}:{port}"));
        }
    };
    // 成功应答 + BND.ADDR/PORT 置零
    sock.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.map_err(|e| e.to_string())?;
    let mut stream = channel.into_stream();
    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
    Ok(())
}

/// 连接本地端点：命名管道（Windows agent）、Unix 套接字，或 host:port（X server）。
async fn connect_local_endpoint(ep: &str) -> Result<BoxedStream, String> {
    #[cfg(windows)]
    if ep.starts_with(r"\\.\pipe\") {
        use tokio::net::windows::named_pipe::ClientOptions;
        let client = ClientOptions::new()
            .open(ep)
            .map_err(|e| format!("打开管道 {ep} 失败：{e}"))?;
        return Ok(Box::new(client));
    }
    #[cfg(unix)]
    if ep.starts_with('/') {
        let sock = tokio::net::UnixStream::connect(ep)
            .await
            .map_err(|e| format!("连接套接字 {ep} 失败：{e}"))?;
        return Ok(Box::new(sock));
    }
    let (host, port) = crate::config::x11_socket_addr(ep)
        .or_else(|| {
            let (h, p) = ep.rsplit_once(':')?;
            let p: u16 = p.parse().ok()?;
            Some((h.to_string(), p))
        })
        .ok_or_else(|| format!("无法解析本地端点 {ep}"))?;
    let sock = tokio::net::TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| format!("连接 {host}:{port} 失败：{e}"))?;
    Ok(Box::new(sock))
}

/// 启动全部 -L 本地转发；返回绑定成功的监听地址列表。
async fn spawn_local_forwards(shared: SharedHandle, ports: &[crate::config::ForwardedPort]) -> Vec<String> {
    use crate::config::PortForwardType;
    let mut bound = Vec::new();
    for f in ports.iter().filter(|f| f.ptype == PortForwardType::Local) {
        use tokio::io::AsyncWriteExt;
        let listen = format!("{}:{}", f.host, f.port);
        let listener = match tokio::net::TcpListener::bind(&listen).await {
            Ok(l) => l,
            Err(e) => {
                log::warn!("本地转发监听 {listen} 失败：{e}");
                continue;
            }
        };
        let host = f.target_address.clone();
        let port = f.target_port;
        let origin = listen.clone();
        let sh = shared.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _peer)) = listener.accept().await else { break };
                let opened = {
                    let guard = &mut *sh.lock().await;
                    guard.channel_open_direct_tcpip(host.clone(), u32::from(port), origin.clone(), 0).await
                };
                match opened {
                    Ok(channel) => {
                        let mut stream = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                    }
                    Err(e) => {
                        log::debug!("direct-tcpip 打开失败：{e}");
                        let _ = sock.shutdown().await;
                    }
                }
            }
        });
        bound.push(listen);
    }
    bound
}

/// 读+写+Unpin+Send 的组合流（TCP / proxyCommand 子进程 / 跳板通道三种来源统一成一种）。
trait IoStream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> IoStream for T {}
type BoxedStream = Box<dyn IoStream>;

/// 建立底层传输：跳板通道 > proxyCommand > 直连 TCP。
async fn open_transport(params: &ConnectParams, ev: &Sender<SshEvent>) -> Result<BoxedStream, String> {
    if let Some(jump) = params.jump.as_ref() {
        // Tabby 的 jumpHost：先完整连上跳板（含认证），再用 direct-tcpip 通道当传输
        let jump_handle = connect_and_auth(jump.as_ref().clone(), ev.clone()).await.map_err(|e| {
            let label = if params.jump_host.trim().is_empty() {
                format!("{}:{}", jump.host, jump.port)
            } else {
                format!("{}（{}）", params.jump_host.trim(), format_args!("{}:{}", jump.host, jump.port))
            };
            format!("跳板机 {label} 连接失败：{e}")
        })?;
        let channel = jump_handle
            .channel_open_direct_tcpip(params.host.clone(), params.port as u32, "127.0.0.1", 0)
            .await
            .map_err(|e| format!("经跳板机打通 {}:{} 失败：{e}", params.host, params.port))?;
        // 跳板句柄必须活到本次会话结束
        std::mem::forget(jump_handle);
        return Ok(Box::new(channel.into_stream()));
    }
    if !params.proxy_command.trim().is_empty() {
        return Ok(Box::new(spawn_proxy(&params.proxy_command).await?));
    }
    if !params.socks_proxy_host.trim().is_empty() {
        let port = if params.socks_proxy_port == 0 { 1080 } else { params.socks_proxy_port };
        let _ = ev.send(SshEvent::Notice(format!(
            "使用 SOCKS5 代理 {}:{}", params.socks_proxy_host.trim(), port
        )));
        let sock = socks5_tunnel(params.socks_proxy_host.trim(), port, &params.host, params.port).await?;
        return Ok(Box::new(sock));
    }
    if !params.http_proxy_host.trim().is_empty() {
        let port = if params.http_proxy_port == 0 { 8080 } else { params.http_proxy_port };
        let _ = ev.send(SshEvent::Notice(format!(
            "使用 HTTP 代理 {}:{}", params.http_proxy_host.trim(), port
        )));
        let sock = http_tunnel(params.http_proxy_host.trim(), port, &params.host, params.port).await?;
        return Ok(Box::new(sock));
    }
    let sock = tokio::net::TcpStream::connect((params.host.as_str(), params.port))
        .await
        .map_err(|e| format!("连接 {}:{} 失败：{e}", params.host, params.port))?;
    Ok(Box::new(sock))
}



/// 传输 + 握手 + 认证，返回已认证的会话句柄（跳板复用同一个函数）。
/// 传输 + 握手 + 认证。跳板会递归调用自己，所以返回装箱 future。
fn connect_and_auth(
    params: ConnectParams,
    ev: Sender<SshEvent>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<russh::client::Handle<SshHandler>, String>> + Send + 'static>> {
    Box::pin(async move {
    let bridge = UiBridge { ev: ev.clone() };
    bridge.state(ConnState::Connecting);

    let known_hosts = if params.settings.known_hosts.is_empty() {
        crate::config::default_known_hosts()
    } else {
        PathBuf::from(&params.settings.known_hosts)
    };

    // keepalive_secs == 0 表示用户显式关闭保活：既不发包，也不能再拿它去推
    // inactivity_timeout（否则空闲连接还是会被掐掉，「关闭」依旧无效）。
    let keepalive_on = params.timing.keepalive_secs > 0;
    let config = client::Config {
        keepalive_interval: keepalive_on.then(|| Duration::from_secs(params.timing.keepalive_secs)),
        keepalive_max: params.timing.keepalive_count_max as usize,
        inactivity_timeout: if keepalive_on {
            Some(Duration::from_secs(
                params.timing.keepalive_secs.max(10) * params.timing.keepalive_count_max.max(1) as u64,
            ))
        } else {
            None
        },
        nodelay: params.settings.nodelay,
        window_size: 2 * 1024 * 1024,
        maximum_packet_size: 32768,
        preferred: apply_algorithm_prefs(
            &russh::Preferred::default(),
            &params.algorithms,
        ),
        ..Default::default()
    };
    let handler = SshHandler {
        ev: ev.clone(),
        host: params.host.clone(),
        port: params.port,
        mode: params.settings.host_key_mode,
        known_hosts: known_hosts.clone(),
        verify_keys: params.settings.verify_host_keys,
        skip_banner: params.skip_banner,
        remote: params.remote.clone(),
        x11_display: params.x11_display.clone(),
        agent_path: params.agent_path.clone(),
    };

    let timeout = Duration::from_secs(params.timing.connect_timeout_secs.max(1));
    // 传输层：直连 / proxyCommand / 跳板通道，统一成一种流
    let stream = open_transport(&params, &ev).await?;
    let mut session = match tokio::time::timeout(timeout, client::connect_stream(std::sync::Arc::new(config), stream, handler)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(friendly(&format!("{e}"))),
        Err(_) => return Err(format!("连接 {}:{} 超时", params.host, params.port)),
    };
    bridge.state(ConnState::Authenticating);

    // ---------------- 认证（计划顺序对齐 Tabby）----------------
    // 用户名为空时先问，和 Tabby 一样支持 $ENVVAR 展开。
    let mut user = expand_env(&params.user);
    if user.is_empty() && params.interactive {
        user = ask_text(
            &ev,
            AskKind::Username,
            format!("{} 的用户名：", expand_env(&params.host)),
            true,
            Duration::from_secs(300),
        )
        .unwrap_or_default();
    }
    if user.is_empty() {
        return Err("未提供用户名".into());
    }

    let mut authed = false;
    let mut last_error = String::new();
    let keys = params.private_keys.len();
    let plan = auth_plan(params.auth, keys, params.password.clone(), params.interactive);
    if plan.is_empty() {
        return Err("该认证方式没有可用的凭据（检查用户名/私钥/密码设置）".into());
    }
    let mut prompted_password: Option<String> = None;

    for attempt in plan {
        match attempt {
            Attempt::PublicKey(n) => {
                let Some(path) = params.private_keys.get(n).cloned() else { continue };
                match load_key(&path, params.key_passphrase.as_deref(), &ev) {
                    Ok(key) => {
                        let hash = session
                            .best_supported_rsa_hash()
                            .await
                            .map(|h| h.flatten())
                            .unwrap_or(None);
                        let res = session
                            .authenticate_publickey(
                                user.clone(),
                                PrivateKeyWithHashAlg::new(std::sync::Arc::new(key), hash),
                            )
                            .await;
                        match res {
                            Ok(r) if r.success() => authed = true,
                            Ok(r) => last_error = format!("公钥认证未通过：{r:?}"),
                            Err(e) => last_error = friendly(&format!("公钥认证失败: {e}")),
                        }
                    }
                    Err(e) => last_error = e,
                }
            }
            Attempt::Password(Some(pw)) => {
                match session.authenticate_password(user.clone(), pw).await {
                    Ok(r) if r.success() => authed = true,
                    Ok(r) => last_error = format!("密码不正确（{r:?}）"),
                    Err(e) => last_error = friendly(&format!("密码认证失败: {e}")),
                }
            }
            Attempt::Password(None) => {
                let Some(pw) = ask_text(
                    &ev,
                    AskKind::Password,
                    format!("{}@{} 的密码：", user, expand_env(&params.host)),
                    false,
                    Duration::from_secs(300),
                ) else {
                    last_error = "未输入密码".to_string();
                    continue;
                };
                prompted_password = Some(pw.clone());
                match session.authenticate_password(user.clone(), pw).await {
                    Ok(r) if r.success() => authed = true,
                    Ok(r) => last_error = format!("密码不正确（{r:?}）"),
                    Err(e) => last_error = friendly(&format!("密码认证失败: {e}")),
                }
            }
            Attempt::KeyboardInteractive(saved) => {
                match session
                    .authenticate_keyboard_interactive_start(user.clone(), saved.clone())
                    .await
                {
                    Ok(mut resp) => loop {
                        match resp {
                            KeyboardInteractiveAuthResponse::Success => {
                                authed = true;
                                break;
                            }
                            KeyboardInteractiveAuthResponse::Failure { .. } => {
                                last_error = "交互式认证被拒绝".to_string();
                                break;
                            }
                            KeyboardInteractiveAuthResponse::InfoRequest {
                                name,
                                instructions,
                                prompts,
                            } => {
                                let mut answers = Vec::new();
                                for p in prompts {
                                    if let Some(ref sv) = saved {
                                        answers.push(sv.clone());
                                        continue;
                                    }
                                    let header = if instructions.is_empty() { &name } else { &instructions };
                                    let Some(ans) = ask_text(
                                        &ev,
                                        AskKind::KeyboardInteractive,
                                        if header.is_empty() { p.prompt.clone() } else { format!("{header}
{}", p.prompt) },
                                        p.echo,
                                        Duration::from_secs(300),
                                    ) else {
                                        return Err("已取消认证".into());
                                    };
                                    answers.push(ans);
                                }
                                resp = session
                                    .authenticate_keyboard_interactive_respond(answers)
                                    .await
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                    },
                    Err(e) => last_error = format!("keyboard-interactive 不可用: {e}"),
                }
            }
        }
        if authed {
            break;
        }
    }

    if !authed {
        // Tabby：认证失败会删掉本机保存的口令，避免每次都拿错密码去试。
        let _ = ev.send(SshEvent::AuthRejected);
        let _ = session.disconnect(Disconnect::ByApplication, "auth failed", "en").await;
        let msg = if last_error.is_empty() { "认证被服务器拒绝".to_string() } else { friendly(&last_error) };
        return Err(msg);
    }
    if let Some(pw) = prompted_password {
        let _ = ev.send(SshEvent::PasswordOk(pw));
    }


    Ok(session)
    })
}

async fn run(
    params: ConnectParams,
    ev: Sender<SshEvent>,
    mut input: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    mut resize: tokio::sync::mpsc::Receiver<(u32, u32)>,
    mut shutdown: tokio::sync::mpsc::Receiver<()>,
) -> Result<(), String> {
    let bridge = UiBridge { ev: ev.clone() };
    let session = connect_and_auth(params.clone(), ev.clone()).await?;
    bridge.state(ConnState::Handshake);

    // ---------------- 通道 ----------------
    let channel = session.channel_open_session().await.map_err(|e| e.to_string())?;
    let (mut read, write) = channel.split();

    let modes: Vec<(russh::Pty, u32)> = Vec::new();
    write.request_pty(
        false,
        &params.settings.term,
        params.cols.max(2),
        params.rows.max(2),
        0,
        0,
        &modes,
    )
    .await
    .map_err(|e| e.to_string())?;

    // X11 转发：MIT-MAGIC-COOKIE-1 + 随机 cookie（Tabby 同样请求非单连接、0 号屏幕）
    if params.x11 {
        use std::hash::{BuildHasher, RandomState};
        let seed = RandomState::new();
        let a = seed.hash_one(1u64);
        let b = seed.hash_one(2u64);
        let cookie = format!("{a:016x}{b:016x}");
        let _ = write
            .request_x11(true, false, "MIT-MAGIC-COOKIE-1", cookie, 0)
            .await;
    }
    // agent 转发
    if params.agent {
        let _ = write.agent_forward(true).await;
    }

    if !params.settings.locale.is_empty() {
        // 传递 LANG，避免远端中文乱码
        let _ = write.set_env(false, "LANG", &params.settings.locale).await;
    }

    // “连接后自动执行”作为键盘输入送进 shell：跑完命令会话仍然是交互式的，
    // 用 exec 的话命令结束通道就关了，终端会直接掉线。
    write.request_shell(true).await.map_err(|e| e.to_string())?;
    bridge.state(ConnState::Connected);
    // -R：请求服务器在远端监听，之后由它回开 forwarded-tcpip 通道
    for f in params.forwarded_ports.iter().filter(|f| f.ptype == crate::config::PortForwardType::Remote) {
        let bound = session.tcpip_forward(f.host.clone(), f.port as u32).await;
        match bound {
            Ok(actual) => {
                params.remote.lock().unwrap().insert(remote_key(&f.host, actual), (f.target_address.clone(), f.target_port));
                let _ = ev.send(SshEvent::Notice(format!("已请求远端转发 {}:{} → {}:{}", f.host, actual, f.target_address, f.target_port)));
            }
            Err(e) => {
                let _ = ev.send(SshEvent::Notice(format!("远端转发 {}:{} 失败：{e}", f.host, f.port)));
            }
        }
    }
    // 句柄交给可共享的所有者，转发与最后的 disconnect 都用它
    let shared: SharedHandle = std::sync::Arc::new(tokio::sync::Mutex::new(session));
    // reuseSession：登记进池子，后来的标签只开新通道
    let pool_sig = if params.reuse_session { Some(reuse_signature(&params)) } else { None };
    let pool_refs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let pool_alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (attach_tx, mut attach_rx) = tokio::sync::mpsc::unbounded_channel::<AttachReq>();
    if let Some(sig) = pool_sig.as_ref() {
        if let Ok(mut pool) = POOL.lock() {
            pool.insert(
                sig.clone(),
                PoolEntry {
                    attach: attach_tx.clone(),
                    refs: pool_refs.clone(),
                    alive: pool_alive.clone(),
                },
            );
        }
    }
    if params.forwarded_ports.iter().any(|f| f.ptype == crate::config::PortForwardType::Local) {
        let bound = spawn_local_forwards(shared.clone(), &params.forwarded_ports).await;
        for b in bound {
            let _ = ev.send(SshEvent::Notice(format!("已建立本地转发 {b}")));
        }
    }
    if params.forwarded_ports.iter().any(|f| f.ptype == crate::config::PortForwardType::Dynamic) {
        let bound = spawn_dynamic_forwards(shared.clone(), &params.forwarded_ports).await;
        for b in bound {
            let _ = ev.send(SshEvent::Notice(format!("已建立 SOCKS5 动态转发 {b}")));
        }
    }
    let mut startup = params.startup_bytes.clone();
    if startup.is_empty() {
        // 直接用 ConnectParams 的调用方（含测试）仍可只给 command
        if let Some(cmd) = params.command.as_deref().filter(|c| !c.is_empty()) {
            startup = cmd.as_bytes().to_vec();
            startup.push(b'\r');
        }
    }
    if !startup.is_empty() {
        // cwd 与登录后命令都作为键盘输入送进 shell，会话保持交互
        let _ = write.data_bytes(startup).await;
    }

    let mut exit = None;
    let mut alive = true;
    while alive {
        tokio::select! {
            msg = read.wait() => {
                match msg {
                    Some(ChannelMsg::Data { data }) => bridge.output(&data),
                    Some(ChannelMsg::ExtendedData { data, ext: _ }) => bridge.output(&data),
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit = Some(exit_status);
                    }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) => alive = false,
                    Some(_) => {}
                    None => alive = false,
                }
            }
            Some(bytes) = input.recv() => {
                if write.data_bytes(bytes).await.is_err() { alive = false }
            }
            size = resize.recv() => {
                if let Some((cols, rows)) = size {
                    let _ = write.window_change(cols.max(2), rows.max(2), 0, 0).await;
                }
            }
            Some(req) = attach_rx.recv() => {
                // 附加通道跑在宿主连接的 runtime 上，和主泵同一个调度器
                let handle = shared.clone();
                tokio::spawn(async move { spawn_attached(handle, req).await });
            }
            _ = shutdown.recv() => break,
            else => break,
        }
    }

    let _ = write.close().await;
    if let Some(sig) = pool_sig.as_ref() {
        // 别的标签还在用这条连接时不能断开（Tabby 的引用计数语义）
        let until = std::time::Instant::now() + std::time::Duration::from_secs(600);
        while pool_refs.load(std::sync::atomic::Ordering::SeqCst) > 1 && std::time::Instant::now() < until {
            tokio::select! {
                Some(req) = attach_rx.recv() => {
                    let handle = shared.clone();
                    tokio::spawn(async move { spawn_attached(handle, req).await });
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(60)) => {}
            }
        }
        pool_alive.store(false, std::sync::atomic::Ordering::SeqCst);
        if let Ok(mut pool) = POOL.lock() {
            if pool.get(sig).map(|e| std::sync::Arc::ptr_eq(&e.refs, &pool_refs)).unwrap_or(false) {
                pool.remove(sig);
            }
        }
    }
    {
        let guard = shared.lock().await;
        let _ = guard.disconnect(Disconnect::ByApplication, "", "en").await;
    }
    let _ = ev.send(SshEvent::Closed(exit));
    bridge.state(ConnState::Closed);
    Ok(())
}

fn load_key(
    path: &std::path::Path,
    passphrase: Option<&str>,
    ev: &Sender<SshEvent>,
) -> Result<russh::keys::PrivateKey, String> {
    let first = load_secret_key(path, passphrase);
    match first {
        Ok(k) => Ok(k),
        Err(e) => {
            let text = e.to_string();
            let needs_pass = text.contains("passphrase") || text.contains("encrypted") || text.contains("Decryption");
            if needs_pass {
                if let Some(pw) = ask_text(
                    ev,
                    AskKind::KeyPassphrase,
                    format!("私钥 {} 的口令：", path.display()),
                    false,
                    Duration::from_secs(300),
                ) {
                    return load_secret_key(path, Some(&pw)).map_err(|e2| format!("私钥加载失败: {e2}"));
                }
            }
            Err(format!("私钥加载失败: {text}"))
        }
    }
}

struct SshHandler {
    ev: Sender<SshEvent>,
    host: String,
    port: u16,
    mode: HostKeyMode,
    known_hosts: PathBuf,
    verify_keys: bool,
    skip_banner: bool,
    /// -R：远端监听地址("host:port") → 本地目标
    remote: RemoteMap,
    /// x11/agent 转发的本地端点
    x11_display: String,
    agent_path: String,
}

/// -R 的映射表，连接与认证两条路径共享。
type RemoteMap = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, (String, u16)>>>;

/// 映射键：服务器回来的 forwarded-tcpip 用 connected_address/connected_port 标识。
pub fn remote_key(address: &str, port: u32) -> String {
    format!("{address}:{port}")
}

impl client::Handler for SshHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let pk = server_public_key.public_key();
        if !self.verify_keys {
            return Ok(true);
        }
        let stored = std::fs::metadata(&self.known_hosts).is_ok();
        if stored {
            match check_known_hosts_path(&self.host, self.port, &pk, &self.known_hosts) {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(russh::keys::Error::KeyChanged { line }) => {
                    log::warn!("known_hosts 第 {line} 行主机密钥不一致");
                    let answer = ask_host_key(&self.ev, &self.host, self.port, server_public_key, true, Duration::from_secs(120));
                    return Ok(match answer {
                        HostKeyAnswer::AcceptAndSave => {
                            let _ = learn_known_hosts_path(&self.host, self.port, &pk, &self.known_hosts);
                            true
                        }
                        HostKeyAnswer::AcceptOnce => true,
                        HostKeyAnswer::Reject => false,
                    });
                }
                Err(_) => {}
            }
        }
        match self.mode {
            HostKeyMode::Strict => Ok(false),
            HostKeyMode::AutoAdd => {
                let _ = learn_known_hosts_path(&self.host, self.port, &pk, &self.known_hosts);
                Ok(true)
            }
            HostKeyMode::Ask => {
                let answer = ask_host_key(&self.ev, &self.host, self.port, server_public_key, false, Duration::from_secs(120));
                match answer {
                    HostKeyAnswer::AcceptAndSave => {
                        let _ = learn_known_hosts_path(&self.host, self.port, &pk, &self.known_hosts);
                        Ok(true)
                    }
                    HostKeyAnswer::AcceptOnce => Ok(true),
                    HostKeyAnswer::Reject => Ok(false),
                }
            }
        }
    }

    /// X11：服务器回开的 x11 通道，桥到本地 X server（DISPLAY 记法换算成 TCP）。
    /// 接受与转发都放进独立任务，处理器立刻返回，避免卡住 russh 的会话循环。
    #[allow(clippy::too_many_arguments)]
    async fn server_channel_open_x11(
        &mut self,
        channel: russh::Channel<russh::client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let display = if self.x11_display.trim().is_empty() {
            "localhost:0".to_string()
        } else {
            self.x11_display.clone()
        };
        let Some((host, port)) = crate::config::x11_socket_addr(&display) else {
            log::debug!("X11：无法从 DISPLAY {display} 换算出端点");
            let _ = reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        tokio::spawn(async move {
            let sock = match tokio::net::TcpStream::connect((host.as_str(), port)).await {
                Ok(s) => s,
                Err(e) => {
                    log::debug!("本地 X server {host}:{port} 连接失败：{e}");
                    let _ = reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
                    return;
                }
            };
            let _ = reply.accept().await;
            let mut a = channel.into_stream();
            let mut b = sock;
            let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
        });
        Ok(())
    }

    /// agent 转发：服务器回开的 agent 通道，桥到本地 ssh-agent（管道/套接字）。
    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<russh::client::Msg>,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let Some(ep) = crate::config::agent_endpoint(&self.agent_path) else {
            log::debug!("没有可用的本地 agent 端点");
            let _ = reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        tokio::spawn(async move {
            let mut local = match connect_local_endpoint(&ep).await {
                Ok(l) => l,
                Err(e) => {
                    log::debug!("本地 agent {ep} 不可用：{e}");
                    let _ = reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
                    return;
                }
            };
            let _ = reply.accept().await;
            let mut a = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut a, &mut local).await;
        });
        Ok(())
    }

    /// 服务器为 -R 回开的通道：连到本地目标并把两端接起来。
    #[allow(clippy::too_many_arguments)]
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<russh::client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let key = remote_key(connected_address, connected_port);
        let target = self.remote.lock().unwrap().get(&key).cloned();
        let Some((host, port)) = target else {
            let _ = reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        match tokio::net::TcpStream::connect((host.as_str(), port)).await {
            Ok(sock) => {
                reply.accept().await;
                let mut a = channel.into_stream();
                let mut b = sock;
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
                });
            }
            Err(e) => {
                log::debug!("-R 本地目标 {host}:{port} 连接失败：{e}");
                let _ = reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            }
        }
        Ok(())
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> Result<(), Self::Error> {
        if self.skip_banner {
            return Ok(());
        }
        let _ = self.ev.send(SshEvent::Banner(banner.to_string()));
        Ok(())
    }
}

/// 把 russh 的英文错误翻译成更有用的中文提示。
fn friendly(raw: &str) -> String {
    let lower = raw.to_lowercase();
    if lower.contains("unknown host") || lower.contains("failed to lookup") || lower.contains("dns") {
        return format!("无法解析主机名：{raw}");
    }
    if lower.contains("refused") {
        return format!("端口未开放或已被拒绝：{raw}");
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return format!("连接超时，请检查网络或防火墙：{raw}");
    }
    if lower.contains("no auth") || lower.contains("authentication") {
        return format!("认证被拒绝：{raw}");
    }
    if lower.contains("kex") || lower.contains("negotiat") {
        return format!("加密算法协商失败（服务器可能过新或过旧）：{raw}");
    }
    raw.to_string()
}

/// 供 UI 使用的接收端封装。
pub struct EventReceiver {
    pub rx: std::sync::mpsc::Receiver<SshEvent>,
}

impl EventReceiver {
    pub fn new() -> (Sender<SshEvent>, EventReceiver) {
        let (tx, rx) = std::sync::mpsc::channel();
        (tx, EventReceiver { rx })
    }

    /// 每帧最多取 `limit` 字节的输出，避免刷屏卡住界面；
    /// 若仍有积压，`more` 置位，调用方应立即再请求一帧。
    pub fn poll(&self, out: &mut Vec<u8>, limit: usize, more: &mut bool) -> Vec<SshEvent> {
        let mut events = Vec::new();
        let mut bytes = 0usize;
        loop {
            if bytes >= limit {
                *more = true;
                return events;
            }
            match self.rx.try_recv() {
                Ok(SshEvent::Output(data)) => {
                    bytes += data.len();
                    out.extend_from_slice(&data);
                }
                Ok(other) => events.push(other),
                Err(TryRecvError::Empty) => return events,
                Err(TryRecvError::Disconnected) => {
                    *more = false;
                    events.push(SshEvent::State(ConnState::Closed));
                    return events;
                }
            }
        }
    }
}

// ---------------------------------------------------------- 出站代理（SOCKS5 / HTTP CONNECT）
//
// Tabby 的 profile.options.socksProxyHost / httpProxyHost，优先级与
// `tabby-ssh/src/session/ssh.ts:400-425` 一致：jumpHost > socksProxy > httpProxy > 直连；
// 端口留空时 socks 用 1080、http 用 8080（Tabby 的 `?? 1080` / `?? 8080`）。

/// SOCKS5 版本协商：只支持无认证（method 0）。
pub fn socks5_hello() -> Vec<u8> {
    vec![0x05, 0x01, 0x00]
}

/// CONNECT 请求：域名走 ATYP=3，IPv4/IPv6 走 ATYP=1/4。
pub fn socks5_connect_request(host: &str, port: u16) -> Vec<u8> {
    let mut out = vec![0x05u8, 0x01, 0x00];
    if let Ok(v4) = host.parse::<std::net::Ipv4Addr>() {
        out.push(0x01);
        out.extend(v4.octets());
    } else if let Ok(v6) = host.parse::<std::net::Ipv6Addr>() {
        out.push(0x04);
        out.extend(v6.octets());
    } else {
        let h = host.as_bytes();
        out.push(0x03);
        out.push(h.len().min(255) as u8);
        out.extend_from_slice(&h[..h.len().min(255)]);
    }
    out.push((port >> 8) as u8);
    out.push((port & 0xff) as u8);
    out
}

/// SOCKS5 应答里 ATYP 之后还要读多少字节（地址剩余 + 端口）。
pub fn socks5_addr_tail(atyp: u8, domain_len: usize) -> Option<usize> {
    match atyp {
        0x01 => Some(6),           // 4 字节 IPv4 + 2 字节端口
        0x03 => Some(domain_len + 2),
        0x04 => Some(18),          // 16 字节 IPv6 + 2 字节端口
        _ => None,
    }
}

/// RFC1928 第 6 节的 REP 码。
pub fn socks5_reply_error(rep: u8) -> &'static str {
    match rep {
        0x01 => "代理拒绝连接（general failure）",
        0x02 => "按规则不允许连接（not allowed by ruleset）",
        0x03 => "目标网络不可达",
        0x04 => "目标主机不可达",
        0x05 => "连接被目标主机拒绝",
        0x06 => "TTL 超时",
        0x07 => "命令不被支持",
        0x08 => "地址类型不被支持",
        _ => "未知的 SOCKS5 错误",
    }
}

/// HTTP CONNECT 请求体。
pub fn http_connect_request(host: &str, port: u16) -> Vec<u8> {
    format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n").into_bytes()
}

/// 从响应里取状态码；要求已经读到 `\r\n\r\n`。
pub fn connect_status(buf: &[u8]) -> Option<u16> {
    let head = std::str::from_utf8(buf).ok()?;
    let first = head.lines().next()?;
    let mut it = first.split_whitespace();
    let _proto = it.next()?;
    it.next()?.parse().ok()
}

/// 通过 SOCKS5 代理打通到 target 的隧道。
pub async fn socks5_tunnel(
    proxy_host: &str,
    proxy_port: u16,
    target_host: &str,
    target_port: u16,
) -> Result<tokio::net::TcpStream, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut sock = tokio::net::TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|e| format!("连接 SOCKS5 代理 {proxy_host}:{proxy_port} 失败：{e}"))?;
    sock.write_all(&socks5_hello()).await.map_err(|e| format!("代理握手失败：{e}"))?;
    let mut ver = [0u8; 2];
    sock.read_exact(&mut ver).await.map_err(|e| format!("代理无响应：{e}"))?;
    if ver[0] != 0x05 {
        return Err(format!("代理返回了非 SOCKS5 版本 {:#04x}", ver[0]));
    }
    if ver[1] == 0xff {
        return Err("代理要求认证，暂不支持需要认证的 SOCKS5 代理".into());
    }
    if ver[1] != 0x00 {
        return Err(format!("代理选择了不支持的方法 {:#04x}", ver[1]));
    }
    sock.write_all(&socks5_connect_request(target_host, target_port))
        .await
        .map_err(|e| format!("发送 CONNECT 失败：{e}"))?;
    let mut head = [0u8; 4];
    sock.read_exact(&mut head).await.map_err(|e| format!("读取代理应答失败：{e}"))?;
    if head[0] != 0x05 {
        return Err(format!("代理应答不是 SOCKS5（{:#04x}）", head[0]));
    }
    if head[1] != 0 {
        return Err(format!("SOCKS5 代理报错：{}", socks5_reply_error(head[1])));
    }
    let dom_len = if head[3] == 0x03 {
        let mut l = [0u8; 1];
        sock.read_exact(&mut l).await.map_err(|e| format!("读取域名长度失败：{e}"))?;
        l[0] as usize
    } else {
        0
    };
    let tail = socks5_addr_tail(head[3], dom_len)
        .ok_or_else(|| format!("代理返回了不支持的地址类型 {:#04x}", head[3]))?;
    let mut skip = vec![0u8; tail];
    sock.read_exact(&mut skip).await.map_err(|e| format!("读取代理应答地址失败：{e}"))?;
    Ok(sock)
}

/// 通过 HTTP CONNECT 代理打通隧道。
pub async fn http_tunnel(
    proxy_host: &str,
    proxy_port: u16,
    target_host: &str,
    target_port: u16,
) -> Result<tokio::net::TcpStream, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut sock = tokio::net::TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|e| format!("连接 HTTP 代理 {proxy_host}:{proxy_port} 失败：{e}"))?;
    sock.write_all(&http_connect_request(target_host, target_port))
        .await
        .map_err(|e| format!("发送 CONNECT 失败：{e}"))?;
    // 逐字节读到 \r\n\r\n，保证不把 SSH 欢迎字节读进来自家的缓冲
    let mut head: Vec<u8> = Vec::with_capacity(128);
    let mut b = [0u8; 1];
    while head.len() < 8192 {
        let n = sock.read(&mut b).await.map_err(|e| format!("读取代理应答失败：{e}"))?;
        if n == 0 {
            return Err("HTTP 代理在应答前关闭了连接".into());
        }
        head.push(b[0]);
        if head.len() >= 4 && head[head.len() - 4..] == [b'\r', b'\n', b'\r', b'\n'] {
            break;
        }
    }
    if head.len() < 4 || head[head.len() - 4..] != [b'\r', b'\n', b'\r', b'\n'] {
        return Err("HTTP 代理响应头不完整".into());
    }
    let code = connect_status(&head[..head.len() - 4]).ok_or("HTTP 代理响应状态行无法解析")?;
    if code != 200 {
        let line = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
        return Err(format!("HTTP 代理拒绝建立隧道（{code}）：{line}"));
    }
    Ok(sock)
}

// ---------------------------------------------------------- reuseSession（连接复用）
//
// Tabby 的 profile.reuseSession + sshMultiplexerService：同一台机器只建一条 SSH 连接，
// 后来的标签只是它上面的新通道。russh 0.66 支持一条连接上并发读写多条通道
// （tests_ssh::probe_b_* 实测两条通道都能收到回显），前提是所有通道的收发都由
// **同一个 runtime** 驱动：因此宿主自己的泵也放进独立任务，附加通道 spawn 到宿主的
// runtime 上，而不是另起线程。

/// 连接池：签名 → 活着的连接。
static POOL: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, PoolEntry>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

struct PoolEntry {
    /// 宿主连接 runtime 上的“再开一条通道”入口
    attach: tokio::sync::mpsc::UnboundedSender<AttachReq>,
    /// 仍在使用的会话数（含宿主自己），归零才真正断开
    refs: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// 一次“在已有连接上再开一条会话通道”的请求。
struct AttachReq {
    cols: u32,
    rows: u32,
    term: String,
    locale: String,
    startup: Vec<u8>,
    ev: Sender<SshEvent>,
    input: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    resize: tokio::sync::mpsc::Receiver<(u32, u32)>,
    shutdown: tokio::sync::mpsc::Receiver<()>,
}

/// 什么算“同一条连接”：主机端口用户 + 认证材料 + 跳板/代理 + 算法偏好。
pub fn reuse_signature(p: &ConnectParams) -> String {
    let keys: Vec<String> = p.private_keys.iter().map(|k| k.display().to_string()).collect();
    format!(
        "{}:{}|{}|{:?}|{}|{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}",
        p.host,
        p.port,
        p.user,
        p.auth,
        keys.join(","),
        p.proxy_command,
        p.jump_host,
        p.settings.known_hosts,
        p.settings.nodelay,
        p.algorithms.kex,
        p.algorithms.cipher,
        p.algorithms.mac,
        p.algorithms.host_key,
        p.x11 as u8 + p.agent as u8 * 2
    )
}

fn pool_acquire(sig: &str) -> Option<(tokio::sync::mpsc::UnboundedSender<AttachReq>, std::sync::Arc<std::sync::atomic::AtomicUsize>)> {
    let mut pool = POOL.lock().ok()?;
    let e = pool.get_mut(sig)?;
    if !e.alive.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    e.refs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Some((e.attach.clone(), e.refs.clone()))
}

fn pool_release(sig: &str, refs: &std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    if refs.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) <= 1 {
        if let Ok(mut pool) = POOL.lock() {
            if pool.get(sig).map(|e| std::sync::Arc::ptr_eq(&e.refs, refs)).unwrap_or(false) {
                pool.remove(sig);
            }
        }
    }
}

/// 复用连接时挂在 SshControl 上的守卫：标签一关就释放引用。
pub struct PoolGuard {
    sig: String,
    refs: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for PoolGuard {
    fn drop(&mut self) {
        pool_release(&self.sig, &self.refs);
    }
}

/// 在已有连接上开一条新通道（由宿主连接的 runtime 驱动）。
async fn spawn_attached(shared: SharedHandle, req: AttachReq) {
    let AttachReq { cols, rows, term, locale, startup, ev, mut input, mut resize, mut shutdown } = req;
    let channel = {
        let guard = shared.lock().await;
        guard.channel_open_session().await
    };
    let channel = match channel {
        Ok(c) => c,
        Err(e) => {
            let _ = ev.send(SshEvent::State(ConnState::Failed(format!("复用已有连接失败：{e}"))));
            return;
        }
    };
    let (mut read, write) = channel.split();
    let modes: Vec<(russh::Pty, u32)> = Vec::new();
    if write.request_pty(false, &term, cols, rows, 0, 0, &modes).await.is_err() {
        let _ = ev.send(SshEvent::State(ConnState::Failed("复用连接上申请 PTY 失败".into())));
        return;
    }
    if !locale.is_empty() {
        let _ = write.set_env(false, "LANG", &locale).await;
    }
    if write.request_shell(true).await.is_err() {
        let _ = ev.send(SshEvent::State(ConnState::Failed("复用连接上启动 shell 失败".into())));
        return;
    }
    let _ = ev.send(SshEvent::Notice("已复用现有连接".into()));
    let _ = ev.send(SshEvent::State(ConnState::Connected));
    if !startup.is_empty() {
        let _ = write.data_bytes(startup).await;
    }
    let mut exit: Option<u32> = None;
    let mut alive_loop = true;
    while alive_loop {
        tokio::select! {
            msg = read.wait() => {
                match msg {
                    Some(ChannelMsg::Data { data }) => { let _ = ev.send(SshEvent::Output(data.to_vec())); }
                    Some(ChannelMsg::ExtendedData { data, ext: _ }) => { let _ = ev.send(SshEvent::Output(data.to_vec())); }
                    Some(ChannelMsg::ExitStatus { exit_status }) => { exit = Some(exit_status); }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) => alive_loop = false,
                    Some(_) => {}
                    None => alive_loop = false,
                }
            }
            Some(bytes) = input.recv() => {
                if write.data_bytes(bytes).await.is_err() { alive_loop = false; }
            }
            size = resize.recv() => {
                if let Some((c, r)) = size {
                    let _ = write.window_change(c.max(2), r.max(2), 0, 0).await;
                }
            }
            _ = shutdown.recv() => break,
            else => break,
        }
    }
    let _ = write.close().await;
    let _ = ev.send(SshEvent::Closed(exit));
    let _ = ev.send(SshEvent::State(ConnState::Closed));
}
