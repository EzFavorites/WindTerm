//! 脚本的网络端口（ADR-0031）：只声明形状，不放任何 IO。
//!
//! `term-script` 的运行时依赖只有 `term-core` + `rhai` + `regex`，这里也不破例：
//! 真实的 HTTP 客户端在 `apps/desktop/src/script_net.rs`，缺省实现 [`NoNet`]
//! 显式返回 `Unsupported`——忘接线要报得出来，不能静默发空请求。

use std::time::Duration;

use crate::cancel::CancelToken;

/// 一次 HTTP 请求。所有限制都是**调用方给的边界**，端口不得自行放宽。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetRequest {
    /// 大写 HTTP 方法（引擎侧规范化，端口不猜）。
    pub method: String,
    /// 完整 URL（含 scheme）。
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// 总预算（含连接与读取），墙钟上限由工作区另行钳制。
    pub timeout: Duration,
    /// 响应体上限（字节）；超过即显式失败，不返回半份结果。
    pub max_bytes: usize,
    /// 是否跟随重定向；跟随的每一跳都要重新校验目标。
    pub follow_redirects: bool,
    /// 显式代理（`scheme://host:port`）。`None` = 用宿主注入的全局代理。
    /// 没有「显式不走代理」的形状：那会开出第二条静默出网通道。
    pub proxy: Option<String>,
}

impl Default for NetRequest {
    fn default() -> Self {
        Self {
            method: "GET".to_string(),
            url: String::new(),
            headers: Vec::new(),
            body: None,
            timeout: Duration::from_secs(10),
            max_bytes: 1024 * 1024,
            follow_redirects: false,
            proxy: None,
        }
    }
}

/// 一次 HTTP 响应。只回纯值，不把连接或句柄递给脚本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetResponse {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

/// 网络错误分类（调用方要怎么处理，不是错在哪一层）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetError {
    /// URL / 参数不合法（含 scheme 非 http/https）。
    Invalid(String),
    /// 超时（连接、读取或总预算耗尽）。
    Timeout,
    /// 用户点了停止。
    Cancelled,
    /// 响应体超过上限。
    TooLarge(usize),
    /// 重定向到不允许的目标。
    RedirectDenied(String),
    /// 底层 IO / TLS 失败。
    Io(String),
    /// 没接端口（显式降级）。
    Unsupported(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Invalid(s) => write!(f, "请求参数不合法：{s}"),
            NetError::Timeout => write!(f, "请求超时"),
            NetError::Cancelled => write!(f, "请求已取消"),
            NetError::TooLarge(n) => write!(f, "响应体超过 {n} 字节上限"),
            NetError::RedirectDenied(url) => write!(f, "重定向目标被拒绝：{url}"),
            NetError::Io(s) => write!(f, "网络 IO 失败：{s}"),
            NetError::Unsupported(s) => write!(f, "没有接入网络端口：{s}"),
        }
    }
}

/// 网络端口。默认 [`request_cancellable`](Self::request_cancellable) 退化为
/// 不可取消的 [`request`](Self::request)，由实现层覆写成切片循环。
pub trait Net: Send + Sync {
    fn request(&self, request: &NetRequest) -> Result<NetResponse, NetError>;

    fn request_cancellable(
        &self,
        request: &NetRequest,
        _cancel: &CancelToken,
    ) -> Result<NetResponse, NetError> {
        self.request(request)
    }
}

/// 缺省降级：不接端口时每个请求都显式失败。
pub struct NoNet;

impl Net for NoNet {
    fn request(&self, _request: &NetRequest) -> Result<NetResponse, NetError> {
        Err(NetError::Unsupported("没有接入网络端口（ADR-0031）".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_port_fails_explicitly() {
        let err = NoNet.request(&NetRequest::default()).unwrap_err();
        assert!(matches!(err, NetError::Unsupported(_)), "{err}");
        assert!(err.to_string().contains("网络端口"));
    }

    #[test]
    fn defaults_are_bounded() {
        let req = NetRequest::default();
        assert_eq!(req.method, "GET");
        assert!(!req.follow_redirects);
        assert!(req.max_bytes > 0);
        assert!(!req.timeout.is_zero() && req.timeout < Duration::from_secs(60));
    }
}
