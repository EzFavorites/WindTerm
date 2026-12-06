//! 前台控制端点（ADR-0030 §决策 2，loopback TCP 版）。
//!
//! 传输层只做一件事：**全平台唯一**的 `TcpListener::bind(("127.0.0.1", port))`。
//! 默认端口 47653，`WINDTERM_CONTROL_PORT` 可覆盖；绑定失败只打 stderr，
//! GUI 照常起来。没有 UDS、没有 Windows 命名管道、没有 unsupported 平台分支。
//!
//! 准入不再靠平台进程身份，而靠两道与平台无关的门：
//!
//! 1. `~/.zterm/control-key.local-<port>`：256-bit 随机 hex（unix 0600，
//!    Windows 继承用户目录 ACL），只有同一用户读得到；
//! 2. 传输级 `auth.challenge` → 服务端 `auth.proof`（HMAC-SHA256 + nonce）
//!    → 客户端 `auth.proof`（HMAC-SHA256）三帧；key 本身从不过线。
//!    两端各签一份（服务端 nonce + 客户端 nonce，角色前缀不同）：服务端先证
//!    明持有 key，客户端验过才回自己的证明；服务端验过才进能力面。这三帧
//!    没有 `jsonrpc` / `id` 字段，在 `serve_stdio` 之前就被消费，**不是**
//!    能力面的 `auth` 方法，不进 `METHODS` / `describe`。
//!
//! # 一条连接的顺序
//!
//! 1. accept 后先验对端是 loopback（127.0.0.0/8 或 ::1），否则静默关；
//! 2. 锁屏？→ 静默关（不回错误，不泄露端点细节）；
//! 3. 收 `auth.challenge{nonce}`，回 HMAC-SHA256 签名证明；
//! 4. 收到 key 并与自己的比对，一致才交给 dispatch，逐行一问一答；
//! 5. 每次调用前再问一次锁屏（2 秒缓存，见 `lock::Cached`）：中途锁屏的会话
//!    立刻开始拒绝，但不主动断连接。
//!
//! 准入三帧走 2 秒短超时（未认证连接不能长期占线程/内存）；认证通过后首条
//! JSON-RPC 仍是 30 秒超时，读到首条请求行即解除、长 wait 不受限。单行上限
//! 1 MiB，超限回解析错误并关连接。accept 面另有并发连接上限（48），超限连接
//! 直接关闭、不 spawn worker——本机任意进程建立海量连接也无法拖垮 GUI。
//!
//! # 会话池只有一个
//!
//! 端点不自建 `SessionPool`。GUI 启动时把 `window.pool.clone()` 交给
//! [`serve_on_with_pool`]，远程客户端看到的 `session_list` 就是窗口里的那张表。
//! 每个 accept 的连接各自持有一个 `DeskSurface`（per-connection，全 caps：
//! 这条路径的边界是 key/HMAC 准入，不做脚本授权信封检查）。**外部 Python 脚本
//! 的 stdio 桥不同**：它经 [`CapsGate`] 按本次运行的 caps 过滤动词。仲裁器仍是
//! [`surface::shared_arbiter`]。

pub mod client;
pub mod control;
pub(crate) mod connection_gate;
pub mod lock;
pub mod surface;

// `non_loopback_warning` 只有 `cli/args.rs` 的单测引用；去掉它编译会失败，
// 但 bin 非 test target 会误报 unused——就地放行，别让机械 --fix 再删一次。
#[allow(unused_imports)]
pub use control::{
    bind, endpoint_description, non_loopback_warning, serve_bound, Bound, Config,
};

use std::io;
use std::sync::Arc;

use term_core::contract::{required_string, Surface};
use term_core::script_caps::{Capabilities, Denied};
use term_core::surface_error::SurfaceError;
use term_session::SessionPool;

/// 定位不到家目录，key 文件无处安放。端口解析失败会回落默认值，不算错误。
#[derive(Debug)]
pub enum ServeError {
    NoHome,
    /// 同端口已有另一个带 `--api-port` 的窗口在监听；必须明确告诉用户。
    PortInUse { host: String, port: u16 },
    Io(io::Error),
}

impl std::fmt::Display for ServeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServeError::NoHome => write!(f, "定位不到家目录，无法写入控制 key 文件"),
            ServeError::PortInUse { host, port } => write!(
                f,
                "控制端点绑定失败：{host}:{port} 已被占用（另一个带 --api-port {port} 的窗口可能正在监听）"
            ),
            ServeError::Io(err) => write!(f, "控制端点 IO 失败：{err}"),
        }
    }
}

impl std::error::Error for ServeError {}

/// 显式 API 启动路径：把**窗口那个池**交给端点，不再自建第二个池。
/// 非回环 host 先警告；绑定失败以 `Err` 返回，由调用方打到 stderr。
pub fn start_control_endpoint(pool: Arc<SessionPool>, cfg: &Config) -> Result<(), ServeError> {
    if let Some(warning) = control::non_loopback_warning(&cfg.host) {
        eprintln!("{warning}");
    }
    let bound = bind(cfg)?;
    let probe = Arc::new(lock::Cached::new(lock::Ioreg, std::time::Duration::from_secs(2)));
    std::thread::spawn(move || {
        let _ = serve_on_with_pool(bound, probe, pool);
    });
    Ok(())
}

/// GUI 启动路径的唯一入口：`None` = 没有 `--api-port`，一个字节都不监听。
/// 返回是否真的起了端点，便于测试钉住「默认不监听」。
pub fn start_api_if_requested(
    pool: Arc<SessionPool>,
    api: Option<&Config>,
) -> Result<bool, ServeError> {
    match api {
        None => Ok(false),
        Some(cfg) => {
            start_control_endpoint(pool, cfg)?;
            Ok(true)
        }
    }
}

/// accept 循环的实际入口：传输层负责绑定与准入，本模块负责能力面接线。
pub fn serve_on_with_pool(
    bound: Bound,
    probe: Arc<dyn lock::LockProbe>,
    pool: Arc<SessionPool>,
) -> Result<(), ServeError> {
    serve_bound(bound, probe, pool)
}

/// `denied` → 线上可见的策略拒绝（-32003）。消息把「缺哪项、请求什么、
/// 已授予什么」原样带过去，脚本侧不用猜为什么被拦。
fn cap_denied(error: Denied) -> SurfaceError {
    SurfaceError::locked(format!("本次脚本运行没有这个能力：{error}"))
}

/// stdio 脚本专用的**受限门面**：外部脚本拿到的不是全量 `DeskSurface`，
/// 而是这个按本次授权信封过滤过的一层。
///
/// 终端交互动词（读写 / 等待 / 清单）沿用脚本侧的一贯边界，不额外要 caps；
/// 会动用户机器的那几项单独收口：
/// - `session_open(command=…)` 起外部进程 → 必须 `process`；
/// - `log_start(dir=…)` 把日志写到磁盘 → `dir` 必须落在已授权的 fs **写根**内；
/// - `fs_*` / `app_*` 这类本地副作用动词按对应档位放行（当前后端未暴露它们，
///   留在这里防止将来接线时漏过门）。
pub struct CapsGate<S: Surface> {
    inner: S,
    caps: Capabilities,
}

impl<S: Surface> CapsGate<S> {
    pub fn new(inner: S, caps: Capabilities) -> Self {
        Self { inner, caps }
    }
}

impl<S: Surface> Surface for CapsGate<S> {
    fn call(&self, method: &str, params: &serde_json::Value) -> Result<serde_json::Value, SurfaceError> {
        match method {
            "session_open" => {
                if params.get("command").is_some() {
                    self.caps.check_process().map_err(cap_denied)?;
                }
                self.inner.call(method, params)
            }
            "log_start" => {
                let dir = required_string(params, "dir")?;
                let raw = std::path::PathBuf::from(dir);
                let path = term_script::normalize_for(&raw.to_string_lossy(), true).unwrap_or(raw);
                self.caps.check_write(&path).map_err(cap_denied)?;
                self.inner.call(method, params)
            }
            m if m.starts_with("fs_") => {
                let raw = std::path::PathBuf::from(required_string(params, "path")?);
                let path = term_script::normalize_for(&raw.to_string_lossy(), m == "fs_write")
                    .unwrap_or(raw);
                match m {
                    "fs_read" => self.caps.check_read(&path).map_err(cap_denied)?,
                    "fs_write" => self.caps.check_write(&path).map_err(cap_denied)?,
                    other => return Err(SurfaceError::method_not_found(format!("未知方法 {other}"))),
                }
                self.inner.call(method, params)
            }
            m if m.starts_with("app_") => {
                if m.contains("configure") || m == "app_command" {
                    self.caps.check_app_configure().map_err(cap_denied)?;
                } else {
                    self.caps.check_app_view().map_err(cap_denied)?;
                }
                self.inner.call(method, params)
            }
            _ => self.inner.call(method, params),
        }
    }
}

/// 锁屏门：包一层后端，每次调用前问一次锁屏。
///
/// 不主动断连接：客户端可能只是暂时拿不到结果，等用户回来解锁再继续。
pub(crate) struct LockedGate {
    pub(crate) inner: surface::DeskSurface,
    pub(crate) probe: Arc<dyn lock::LockProbe>,
}

impl Surface for LockedGate {
    fn call(&self, method: &str, params: &serde_json::Value) -> Result<serde_json::Value, SurfaceError> {
        if self.probe.locked() == Some(true) {
            return Err(SurfaceError::locked(
                "屏幕已锁定：前台控制面在锁屏期间不执行任何能力面调用",
            ));
        }
        self.inner.call(method, params)
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "caps_gate_tests.rs"]
mod caps_gate_tests;
