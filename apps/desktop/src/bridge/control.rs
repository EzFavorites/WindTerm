//! 控制端点的传输层：平台中立的 TCP 绑定 + key 文件 + 挑战证明。
//!
//! # 为什么不是 UDS / 命名管道
//!
//! 那条路把「谁在监听」和「谁能连」都绑在平台原语上（unix 的 0600 + peercred、
//! Windows 的 DACL + PID→SID），两套代码、两套判据，永远要证明它们安全等价。
//! 这里改成一条**平台中立**的路：绑定地址由 [`Config`] 给出（默认回环
//! `127.0.0.1`），准入靠两样东西——
//!
//! 1. `~/.zterm/control-key.local-<port>`：256-bit 随机 hex，unix 0600，
//!    Windows 落在用户目录里继承该目录的 ACL；只有同一用户读得到；
//! 2. 传输级的 `auth.challenge` / `auth.proof` 三帧：客户端先发 nonce，服务端
//!    用 HMAC-SHA256 证明自己持有同一把 key（证明里带上自己的 nonce），客户端
//!    验过证明**之后**回一份 HMAC 证明——**key 本身从不过线**。
//!
//! 这三帧是**传输外壳**，不是能力面的 `auth` 方法：它们没有 `jsonrpc` / `id`
//! 字段，在 `serve_stdio` 之前就被消费掉，绝不出现在 `describe` / `METHODS` 里。
//! 旧 ADR-0022 的 TCP + token 握手正是被这套挑战证明替换掉的形态，别把
//! 「有 TCP」本身当成新判据。
//!
//! # 默认关闭，显式参数才监听
//!
//! API 不再随 GUI 启动自动监听：只有命令行给了 `--api-port` 才会走到 [`bind`]。
//! `--api-host` 可选，默认 `127.0.0.1`；给非回环地址时启动路径会在 stderr 明确
//! 警告（ADR-0030 §决策 7），但不阻止——owner 明确要求保留 host 参数。
//!
//! # 绑定失败不影响 GUI，但必须出声
//!
//! [`bind`] 绑定失败（端口被占 / 家目录不可用）返回 `ServeError`，由
//! `start_control_endpoint` 打到 stderr；窗口照常起来。第二个带同一端口的实例
//! 会拿到明确的 `PortInUse` 诊断，不会静默「以为自己开了 API」。
//!
//! 对端门：回环绑定时仍要求 peer 与 local 都是回环地址；非回环绑定时这项
//! 平台中立的校验不再成立（本地地址就是外部接口），准入只剩锁屏门 +
//! 0600 key + HMAC 挑战，风险由启动警告与 ADR-0030 / security.md 记录。

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use term_script::{CancelToken, ScriptSessions};
use term_session::SessionPool;

use super::lock;
use super::{LockedGate, ServeError};
pub(crate) use super::connection_gate::ConnectionGate;

/// 默认控制端口。环境变量 `WINDTERM_CONTROL_PORT` 可覆盖；0 与非法值回落默认。
pub const DEFAULT_CONTROL_PORT: u16 = 47_653;
pub const PORT_ENV: &str = "WINDTERM_CONTROL_PORT";

/// key 文件所在的目录名与文件名前缀。端口在文件名里：不同端口的 key 互不串。
pub const KEY_DIR: &str = ".zterm";
pub const KEY_FILE_PREFIX: &str = "control-key.local-";
/// 全平台唯一的监听地址。绑定点只有 [`bind`] 里那一处。
pub const LOOPBACK_IP: &str = "127.0.0.1";

/// 单行上限 1 MiB；超限回一条解析错误并**关连接**（与 stdio 的「丢行继续」不同）。
pub const LINE_LIMIT: usize = 1024 * 1024;
/// 准入三帧（未认证连接）的墙钟上限。认证通过前不能让任意本地进程用
/// 一条挂着的连接长期占住一个 worker 和 1 MiB 行缓冲，所以远短于首请求上限。
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(2);
/// 认证通过后的首请求墙钟上限。读到第一条 RPC 请求行后即解除。
pub const FIRST_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// accept 阶段允许的并发连接上限。本机任意进程可瞬间建立成千上万条 TCP
/// 连接；超限连接直接关闭，**不 spawn 任何线程**（既不留读线程也不留工作线程）。
/// 48 足以覆盖正常使用，同时把最坏线程数钉在 ~2×48（每条连接读线程 + 工作线程）。
pub const MAX_CONCURRENT_CONNECTIONS: usize = 48;

/// 挑战帧里 nonce 的长度上限。服务端自己的 nonce 是 64 字节 hex；客户端的
/// nonce 只要是个随机文本，但没有理由超过这个量级——夹住它，未认证连接
/// 就没法逼服务端 HMAC 一个 1 MiB 的串。
pub const MAX_NONCE_LEN: usize = 128;

/// 传输外壳的三个字段名。刻意带点号且没有 `jsonrpc` / `id`，不会混进能力面。
pub const CHALLENGE_FIELD: &str = "auth.challenge";
/// 两个方向共用这个名字：服务端先发（含自己的 nonce），客户端再回（只含签名）。
/// 方向由签名输入的域分隔前缀区分，不靠字段名。
pub const PROOF_FIELD: &str = "auth.proof";
/// **仅**用于旧客户端兼容：新客户端回 `auth.proof`，key 永不上线。
pub const KEY_FIELD: &str = "auth.key";
/// 准入拒绝帧（与证明同帧回来）。锁屏时客户端据此报 `kind=locked`，而不是
/// 面对一次静默关连接、只能报模糊的「准入失败」。字段仍无 `jsonrpc` / `id`，
/// 不进能力面。
pub const REJECT_FIELD: &str = "auth.reject";

type HmacSha256 = Hmac<Sha256>;

/// 一次控制端点的配置。GUI 路径由 `--api-host` / `--api-port` 显式构造；
/// 客户端默认路径用 `defaulted()`（回环 + 环境/默认端口）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub host: String,
    pub port: u16,
}

impl Config {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self { host: host.into(), port }
    }

    /// 显式端口 + 默认回环地址。
    pub fn loopback(port: u16) -> Self {
        Self::new(LOOPBACK_IP, port)
    }

    /// 客户端默认：回环地址，端口取 `WINDTERM_CONTROL_PORT` 或 47653。
    pub fn defaulted() -> Self {
        Self::loopback(control_port())
    }

    pub fn is_loopback(&self) -> bool {
        host_is_loopback(&self.host)
    }

    /// 诊断里用的 `host:port`，不硬编码到调用方。
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// host 判据：IP 走 `ip_is_loopback`，`localhost` 也算回环；域名按非回环处理
/// （启动时会警告，不会因为名字里带 local 就悄悄当成回环）。
pub fn host_is_loopback(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(ip_is_loopback)
}

/// 非回环绑定的显式风险提示。返回 `None` 表示回环，不用警告。
/// 文案以「控制面将监听非回环地址」开头，便于日志/测试稳定判定。
pub fn non_loopback_warning(host: &str) -> Option<String> {
    if host_is_loopback(host) {
        return None;
    }
    Some(format!(
        "警告：控制面将监听非回环地址 {host}；本机之外的客户端也可能连上。\
         准入只剩 0600 key + HMAC 挑战，请在网络层自行隔离（ADR-0030 §决策 7 已接受此风险）"
    ))
}

/// 端口解析的纯函数形态，便于不碰环境变量地钉住覆盖口径。
pub fn parse_port(text: &str) -> Option<u16> {
    text.trim().parse::<u16>().ok().filter(|port| *port != 0)
}

pub fn control_port() -> u16 {
    std::env::var(PORT_ENV).ok().and_then(|text| parse_port(&text)).unwrap_or(DEFAULT_CONTROL_PORT)
}

/// 客户端 / 服务端双方唯一的 key 文件会合点。
pub fn key_path(port: u16) -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(KEY_DIR).join(format!("{KEY_FILE_PREFIX}{port}")))
}

/// 兼容只读设置页沿用的旧名字：现在返回的是 key 文件路径，不再是 socket 路径。
pub fn default_socket_path() -> Option<PathBuf> {
    key_path(control_port())
}

/// CLI / MCP 用法里展示的端点描述。不硬编码到命令实现里。
pub fn endpoint_description() -> String {
    endpoint_description_for(LOOPBACK_IP, control_port())
}

/// 与 `endpoint_description` 同一口径，但用调用方实际解析出的 host/port，
/// 避免加了 `--api-host` / `--api-port` 之后用法文案还写着默认地址。
pub fn endpoint_description_for(host: &str, port: u16) -> String {
    format!(
        "{host}:{port}（TCP，默认回环，可用 --api-host 改；{} key 文件 + HMAC-SHA256 \
         挑战证明准入；端口可用 {} 覆盖；前台默认不开 API，需显式 --api-port）",
        KEY_FILE_PREFIX, PORT_ENV
    )
}

// ---- key 的生成 / 落盘 / 读取 ----

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

/// 256-bit（32 字节）随机 key 的 hex 文本。复用已有的 `getrandom` 叶子依赖，
/// Windows 后端是 `RtlGenRandom`，不引新依赖。
pub(crate) fn random_hex() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(io::Error::other)?;
    Ok(hex(&bytes))
}

/// 挑战证明的签名输入。域分隔前缀让这份 HMAC 不能挪作别的用途。
///
/// 服务端与客户端**各有一份**：前缀不同、两个 nonce 的顺序也不同。少任何一样，
/// 对端就能把收到的证明原样反射回来冒充自己。
pub(crate) fn server_proof_message(client_nonce: &str, server_nonce: &str) -> Vec<u8> {
    format!("windterm-control-server-v1|{client_nonce}|{server_nonce}").into_bytes()
}

/// 客户端回证明的签名输入：`server_nonce` 在前，与服务端那份镜像对称。
pub(crate) fn client_proof_message(server_nonce: &str, client_nonce: &str) -> Vec<u8> {
    format!("windterm-control-client-v1|{server_nonce}|{client_nonce}").into_bytes()
}

pub(crate) fn hmac_hex(key: &[u8], message: &[u8]) -> io::Result<String> {
    let mut mac = HmacSha256::new_from_slice(key).map_err(io::Error::other)?;
    mac.update(message);
    Ok(hex(&mac.finalize().into_bytes()))
}

/// 落盘：unix 显式 0600（即使旧文件权限被改过也收紧）；Windows 靠用户目录 ACL。
pub(crate) fn write_key_file(path: &Path, key: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        #[cfg(not(unix))]
        let _ = parent;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(key.as_bytes())?;
        file.flush()?;
        // `create` 不会改已存在文件的权限：旧 key 可能遗留了更宽的 mode。
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        // 文件建在 %USERPROFILE%\.zterm 下，继承用户目录只放行当前用户
        // （以及管理员 / System）的 ACL；不引 windows-sys，也不手工构造 DACL。
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        file.write_all(key.as_bytes())?;
        file.flush()?;
    }
    Ok(())
}

/// 客户端读 key。格式不对（半截写入 / 被人塞了别的东西）按拒绝处理。
pub(crate) fn read_key(path: &Path) -> io::Result<String> {
    let text = fs::read_to_string(path)?;
    let key = text.trim();
    if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} 里的控制 key 不是 64 位 hex", path.display()),
        ));
    }
    Ok(key.to_ascii_lowercase())
}

// ---- 传输外壳：三帧挑战证明 ----

pub(crate) fn write_frame<W: Write>(writer: &mut W, frame: &Value) -> io::Result<()> {
    let line = serde_json::to_string(frame).map_err(io::Error::other)?;
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// 一行读结果。`TooLong` 必须让调用方回解析错误并关连接。
#[derive(Debug, PartialEq)]
pub(crate) enum LineRead {
    Line,
    TooLong,
    Eof,
}

/// 带 1 MiB 硬上限地读一行：不靠 `read_line` 无界累积。
pub(crate) fn read_capped_line<R: BufRead>(reader: &mut R, out: &mut Vec<u8>) -> io::Result<LineRead> {
    loop {
        let buffered = reader.fill_buf()?;
        if buffered.is_empty() {
            return Ok(if out.is_empty() { LineRead::Eof } else { LineRead::Line });
        }
        if let Some(at) = buffered.iter().position(|&byte| byte == b'\n') {
            if out.len() + at + 1 > LINE_LIMIT {
                return Ok(LineRead::TooLong);
            }
            out.extend_from_slice(&buffered[..=at]);
            reader.consume(at + 1);
            return Ok(LineRead::Line);
        }
        if out.len() + buffered.len() > LINE_LIMIT {
            return Ok(LineRead::TooLong);
        }
        let len = buffered.len();
        out.extend_from_slice(buffered);
        reader.consume(len);
    }
}

pub(crate) fn read_frame<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut line = Vec::new();
    if read_capped_line(reader, &mut line)? != LineRead::Line {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&line);
    Ok(serde_json::from_str(text.trim()).ok())
}

fn nonce_of(field: &Value) -> Option<&str> {
    field.as_str().or_else(|| field.get("nonce").and_then(Value::as_str))
}

/// 服务端准入：收挑战 → 发证明（锁屏时附结构化拒绝）→ 收客户端的 HMAC 证明。
///
/// 非锁屏的失败仍静默关（不回协议错误、不泄露端点细节）。锁屏是唯一例外：
/// 它和调用期 `-32003` 是同一种条件，必须让客户端拿到可判定的 `kind`，
/// 否则客户端只能报「准入失败」，把「稍后重试无用、先解锁」的事实吞掉。
/// 拒绝帧与真证明同帧发出：客户端先验 HMAC 再读 `auth.reject`，既不泄露 key，
/// 也不会相信伪造的锁屏拒绝。
///
/// # 为什么 key 不过线
///
/// 旧形态是「服务端先证明、客户端回送 key」。那等于把长期凭证放到线上：回环下
/// 只是同一用户的进程互换，一旦 `--api-host` 绑到非回环地址，任何链路上的人
/// 都能捡到 key，从此永久准入。现在两端各证一次：
///
/// ```text
/// C → S  auth.challenge{"nonce": c}
/// S → C  auth.proof{"signature": HMAC(key, "server"|c|s), "nonce": s}
/// C → S  auth.proof{"signature": HMAC(key, "client"|s|c)}
/// ```
///
/// `s` 由服务端每次连接新生成：客户端那份证明只对这一条连接有效，抓下来也
/// 重放不到下一次。两边的签名输入前缀与 nonce 顺序都不同，收到什么都不能
/// 原样反射回去冒充自己。
///
/// # 旧客户端的兼容窗口
///
/// 只会回 `auth.key` 的旧 CLI 仍可准入，但**只在双端回环时**：那条路上 key 不
/// 经过任何网络接口，泄露面与原来相同；非回环绑定下只认 HMAC 证明，明文 key
/// 一律拒绝。等 CLI 随应用一起升级完，这个分支可以整段删掉。
fn admit<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    key: &[u8],
    probe: &dyn lock::LockProbe,
    loopback_peer: bool,
) -> io::Result<bool> {
    let Some(challenge) = read_frame(reader)? else {
        return Ok(false);
    };
    let Some(client_nonce) = challenge.get(CHALLENGE_FIELD).and_then(nonce_of) else {
        return Ok(false);
    };
    // nonce 只是一段随机文本，但对端可以塞任意长度：夹一道上限，别为一条
    // 未认证连接 HMAC 一兆字节（服务端自己的 nonce 是 64 字节 hex）。
    if client_nonce.is_empty() || client_nonce.len() > MAX_NONCE_LEN {
        return Ok(false);
    }
    let server_nonce = random_hex()?;
    let signature = hmac_hex(
        key,
        &server_proof_message(client_nonce, &server_nonce),
    )?;
    let locked = probe.locked() == Some(true);
    let mut proof = json!({PROOF_FIELD: {
        "alg": "hmac-sha256",
        "signature": signature,
        "nonce": server_nonce,
    }});
    if locked {
        proof[REJECT_FIELD] = json!({
            "kind": term_core::surface_error::ErrorKind::Locked.as_str(),
            "code": term_core::surface_error::ErrorKind::Locked.code(),
            "message": "屏幕已锁定：前台控制面在锁屏期间拒绝准入，请先解锁再重试",
        });
    }
    write_frame(writer, &proof)?;
    if locked {
        // 客户端不会回证明（它已读到拒绝），这里直接关连接。
        return Ok(false);
    }
    let Some(reply) = read_frame(reader)? else {
        return Ok(false);
    };
    // 标准路径：客户端回 HMAC 证明，key 从不过线。
    if let Some(client_signature) = reply
        .get(PROOF_FIELD)
        .and_then(|field| field.get("signature").or(Some(field)))
        .and_then(Value::as_str)
    {
        let expected = hmac_hex(
            key,
            &client_proof_message(&server_nonce, client_nonce),
        )?;
        return Ok(constant_time_eq(
            client_signature.as_bytes(),
            expected.as_bytes(),
        ));
    }
    // 旧客户端兼容：明文 key 只在双端回环时接受（见上）。
    if !loopback_peer {
        return Ok(false);
    }
    let Some(client_key) = reply.get(KEY_FIELD).and_then(|field| field.as_str()).or_else(|| {
        reply.get(KEY_FIELD).and_then(|field| field.get("key")).and_then(Value::as_str)
    }) else {
        return Ok(false);
    };
    // key 传进来的就是 hex 文本的字节，不能再编码一次。
    Ok(constant_time_eq(client_key.as_bytes(), key))
}

/// 对端必须是 loopback：127.0.0.0/8 或 ::1。问不出来一律拒绝。
pub(crate) fn ip_is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.octets()[0] == 127,
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

fn peer_is_loopback(stream: &TcpStream) -> bool {
    let Ok(peer) = stream.peer_addr() else {
        return false;
    };
    let Ok(local) = stream.local_addr() else {
        return false;
    };
    ip_is_loopback(peer.ip()) && ip_is_loopback(local.ip())
}

/// 回环绑定保留原有的双端回环校验；非回环绑定下本地地址就是外部接口，
/// 这条校验无意义，准入改由锁屏门 + 0600 key + HMAC 挑战承担（启动时已警告）。
fn peer_is_allowed(stream: &TcpStream, host: &str) -> bool {
    if host_is_loopback(host) {
        peer_is_loopback(stream)
    } else {
        true
    }
}

// ---- 绑定与 accept ----

/// 已绑定的端点。Drop 时尽力删掉自己写的 key 文件（进程异常退出则由下次绑定覆盖）。
pub struct Bound {
    listener: Arc<TcpListener>,
    key: Arc<str>,
    key_path: Arc<PathBuf>,
    /// 绑定用的 host：决定 accept 时是否还要求回环对端。
    host: Arc<str>,
}

impl Drop for Bound {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.key_path.as_path());
    }
}

impl Bound {
    /// 测试夹具用：把临时 listener / 临时 key 路径装进同一个生命周期（回环口径）。
    pub(crate) fn from_parts(listener: TcpListener, key: String, key_path: PathBuf) -> Self {
        Self::from_parts_at(LOOPBACK_IP, listener, key, key_path)
    }

    /// 与 `from_parts` 相同，但带明确的绑定 host。
    pub(crate) fn from_parts_at(
        host: &str,
        listener: TcpListener,
        key: String,
        key_path: PathBuf,
    ) -> Self {
        Self {
            listener: Arc::new(listener),
            key: Arc::from(key),
            key_path: Arc::new(key_path),
            host: Arc::from(host),
        }
    }
}

/// 把绑定错误翻成用户能据以行动的诊断：端口占用单独成类。
fn bind_error(err: io::Error, host: &str, port: u16) -> ServeError {
    if err.kind() == io::ErrorKind::AddrInUse {
        ServeError::PortInUse {
            host: host.to_string(),
            port,
        }
    } else {
        ServeError::Io(err)
    }
}

/// 全仓**唯一**的控制端点绑定调用点。端口被占 / 家目录不可用只报错。
pub fn bind(cfg: &Config) -> Result<Bound, ServeError> {
    let listener = bind_listener(cfg)?;
    let key_path = key_path(cfg.port).ok_or(ServeError::NoHome)?;
    let key = random_hex().map_err(ServeError::Io)?;
    write_key_file(&key_path, &key).map_err(ServeError::Io)?;
    Ok(Bound::from_parts_at(
        &cfg.host,
        listener,
        key,
        key_path,
    ))
}

/// 默认回环走单一绑定点；显式 `--api-host` 才走第二分支。
fn bind_listener(cfg: &Config) -> Result<TcpListener, ServeError> {
    if cfg.host == LOOPBACK_IP {
        let listener = TcpListener::bind((LOOPBACK_IP, cfg.port))
            .map_err(|err| bind_error(err, &cfg.host, cfg.port))?;
        Ok(listener)
    } else {
        TcpListener::bind((cfg.host.as_str(), cfg.port))
            .map_err(|err| bind_error(err, &cfg.host, cfg.port))
    }
}

/// 连续 accept 失败多少次就认定监听器废了（不计数会 100% CPU 空转）。
pub(crate) const MAX_CONSECUTIVE_ACCEPT_ERRORS: u32 = 128;

/// accept 循环：一条连接一个线程，某个客户端卡住不会挡住别人；但并发连接
/// 数受 [`MAX_CONCURRENT_CONNECTIONS`] 限制，超限的直接关、不 spawn 线程。
pub fn serve_bound(
    bound: Bound,
    probe: Arc<dyn lock::LockProbe>,
    pool: Arc<SessionPool>,
) -> Result<(), ServeError> {
    let gate = Arc::new(ConnectionGate::new(MAX_CONCURRENT_CONNECTIONS));
    serve_bound_with_gate(bound, probe, pool, gate)
}

/// 带可注入闸门的 accept 循环。生产路径用默认上限；测试用小上限构造并发场景。
pub(crate) fn serve_bound_with_gate(
    bound: Bound,
    probe: Arc<dyn lock::LockProbe>,
    pool: Arc<SessionPool>,
    gate: Arc<ConnectionGate>,
) -> Result<(), ServeError> {
    let listener = Arc::clone(&bound.listener);
    let key = Arc::clone(&bound.key);
    let host = Arc::clone(&bound.host);
    let mut consecutive_errors = 0u32;
    for incoming in listener.incoming() {
        let stream = match incoming {
            Ok(stream) => {
                consecutive_errors = 0;
                stream
            }
            Err(err) => {
                consecutive_errors += 1;
                if consecutive_errors >= MAX_CONSECUTIVE_ACCEPT_ERRORS {
                    return Err(ServeError::Io(err));
                }
                continue;
            }
        };
        if !peer_is_allowed(&stream, &host) {
            continue;
        }
        // 闸门必须在 spawn 之前拿：超限连接在这里随 stream 一起 drop，
        // 一个 worker 线程都不会创建（真正的「超限立即关闭」）。
        let Some(permit) = gate.try_acquire() else {
            continue;
        };
        let key = Arc::clone(&key);
        let probe = Arc::clone(&probe);
        let pool = Arc::clone(&pool);
        // 脚本会话登记处**刻意不在签名里**：`ScriptSessions` 按 session id
        // 复用整个 `ScriptSession`（含构造时的 CancelToken）。若把宿主级表共用
        // 进来，第二条连接会拿到第一条已 cancel 的游标，脚本立刻 Cancelled。
        // 控制端点每条连接新建自己的表（见 serve_lines），保证「断连即取消」。
        std::thread::spawn(move || {
            // permit 覆盖整条连接的生命周期（含认证阶段与内部工作线程），
            // 任何提前返回 / IO 错误都会自动归还名额。
            let _permit = permit;
            let _ = serve_connection(stream, key.as_bytes(), probe, pool);
        });
    }
    Ok(())
}

/// 一条连接：准入之后**读行与派发分线程**。
///
/// 这是 ADR §4「连接断开即取消」的结构前提：如果读行与 `dispatch` 在同一
/// 线程，一条 `wait` 把它卡住之后，它就再也看不见对端 EOF，取消令牌永远
/// 等不到信号，退化成「等 timeout_ms 到期」。现在读线程一发现 EOF / IO
/// 错误就 drop 通道并请求取消，工作线程里正在阻塞的 `wait` / `read` 会在
/// 下一个 50ms 切片退出（未取消的旧路径仍保持原语义）。
fn serve_connection(
    stream: TcpStream,
    key: &[u8],
    probe: Arc<dyn lock::LockProbe>,
    pool: Arc<SessionPool>,
) -> io::Result<()> {
    // 认证前只用短超时：挂着的未认证连接最多占 worker AUTH_TIMEOUT 秒。
    stream.set_read_timeout(Some(AUTH_TIMEOUT))?;
    let mut writer = BufWriter::new(stream.try_clone()?);
    let mut reader = BufReader::new(stream.try_clone()?);
    // 明文 key 的兼容分支只在双端回环时放行：这里先判定一次，不把 host 配置
    // 传进来（`--api-host` 非回环时这条自然为假，因为没有回环 peer）。
    let loopback_peer = peer_is_loopback(&stream);
    if !admit(&mut reader, &mut writer, key, probe.as_ref(), loopback_peer)? {
        return Ok(());
    }
    // 认证通过才恢复正常首请求上限；真正的 wait 可以等很久（见下方解除点）。
    stream.set_read_timeout(Some(FIRST_REQUEST_TIMEOUT))?;

    let cancel = CancelToken::new();
    let _cancel_on_return = CancelOnDrop(cancel.clone());
    let (tx, rx) = std::sync::mpsc::channel::<RequestLine>();
    let worker_cancel = cancel.clone();
    let worker = std::thread::spawn(move || {
        serve_lines(rx, &mut writer, pool, worker_cancel, probe)
    });

    let mut first = true;
    loop {
        let mut line = Vec::new();
        let request = match read_capped_line(&mut reader, &mut line)? {
            LineRead::Eof => break,
            LineRead::TooLong => {
                let _ = tx.send(RequestLine::TooLong);
                break;
            }
            LineRead::Line => {
                if first {
                    first = false;
                    // 首条请求行到手才解除 30 秒首请求上限；wait 可以等很久。
                    stream.set_read_timeout(None)?;
                }
                RequestLine::Line(line)
            }
        };
        if tx.send(request).is_err() {
            break;
        }
    }
    // 先 cancel 再 drop 发送端 → 工作线程里还没落地的 wait / read 会立刻
    // 走 *_cancellable 的 Cancelled 分支，然后读完队列剩余请求自然结束。
    // 顺序不能反：join 等的是工作线程，令牌若等 guard 在 return 时才取消，
    // 就会在这里先卡到 wait 的 timeout_ms 到期（原 P1 的形状）。
    cancel.cancel();
    drop(tx);
    let _ = worker.join();
    Ok(())
}

/// 读线程交给工作线程的一格。超长行走专门分支：回 parse_error 后关连接。
pub(crate) enum RequestLine {
    Line(Vec<u8>),
    TooLong,
}

/// 连接结束（含 EOF / IO 错误）时无条件请求取消。
///
/// 放在 drop 上而不是在几个 `return Ok(())` 处手工调用：新增提前返回的路径
/// 也自动满足「断连即取消」，不会因为漏写一个分支而重新长出超时黑洞。
struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// 与 `term_bridge::transport::serve_stdio` 同协议（同一份 `dispatch`），
/// 但超长行回解析错误**并关连接**，而不是丢行继续。
pub(crate) fn serve_lines<W: Write>(
    requests: std::sync::mpsc::Receiver<RequestLine>,
    writer: &mut W,
    pool: Arc<SessionPool>,
    cancel: CancelToken,
    probe: Arc<dyn lock::LockProbe>,
) -> io::Result<()> {
    let _cancel_on_drop = CancelOnDrop(cancel.clone());
    let gated = LockedGate {
        inner: super::surface::DeskSurface::with_cancel(pool, ScriptSessions::new(), cancel),
        probe,
    };
    for request in requests {
        match request {
            RequestLine::TooLong => {
                // 空串一定解析失败 → id:null 的 parse_error，写完后关连接。
                if let Some(reply) = term_bridge::dispatch(&gated, "") {
                    writer.write_all(reply.as_bytes())?;
                    writer.write_all(b"\n")?;
                    writer.flush()?;
                }
                return Ok(());
            }
            RequestLine::Line(line) => {
                let text = String::from_utf8_lossy(&line);
                let text = text.trim_end_matches('\n').trim_end_matches('\r');
                if let Some(reply) = term_bridge::dispatch(&gated, text) {
                    writer.write_all(reply.as_bytes())?;
                    writer.write_all(b"\n")?;
                    writer.flush()?;
                }
            }
        }
    }
    Ok(())
}
