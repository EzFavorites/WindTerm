//! 脚本 `request()` 的真实网络端口（ADR-0031）。
//!
//! 这里是叶子 IO 模块：不进 `ui/`，不含 egui，不引入异步调用。阻塞式 ureq
//! 跑在脚本自己的 `desk-script` 线程上；取消通过短读切片轮询，避免「按停止
//! 没反应」的黑洞。缺省全局代理在装配时注入，脚本只能显式指定代理，不能
//! 声明绕过——那会开出第二条静默出网通道。

use std::io::Read as _;
use std::time::{Duration, Instant};

use term_core::session::{GlobalProxy, ProxyType};
use term_script::{CancelToken, Net, NetError, NetRequest, NetResponse};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::Agent;

/// 读切片：既是取消轮询的节拍，也是慢服务器的容忍窗口。
const READ_SLICE: Duration = Duration::from_millis(250);
/// 显式跟随重定向时的最大跳数。
const MAX_REDIRECTS: u8 = 5;

pub struct LocalNet {
    global_proxy: Option<GlobalProxy>,
}

impl LocalNet {
    pub fn new(global_proxy: Option<GlobalProxy>) -> Self {
        Self { global_proxy }
    }

    fn proxy_url(request: &NetRequest, global: Option<&GlobalProxy>) -> Result<Option<String>, NetError> {
        if let Some(explicit) = &request.proxy {
            if !(explicit.starts_with("http://")
                || explicit.starts_with("https://")
                || explicit.starts_with("socks5://"))
            {
                return Err(NetError::Invalid(format!("不支持的代理地址：{explicit}")));
            }
            return Ok(Some(explicit.clone()));
        }
        let Some(global) = global else {
            return Ok(None);
        };
        // Jump 是 SSH direct-tcpip，不是出网代理（session.rs::is_outbound）。
        let prefix = match global.kind {
            ProxyType::Http => "http://",
            ProxyType::Socks5 => "socks5://",
            _ => return Ok(None),
        };
        Ok(Some(format!("{}{}:{}", prefix, global.host, global.port)))
    }

    fn agent(&self, request: &NetRequest, deadline: Instant) -> Result<Agent, NetError> {
        let proxy = Self::proxy_url(request, self.global_proxy.as_ref())?
            .map(|url| ureq::Proxy::new(&url).map_err(|e| NetError::Invalid(e.to_string())));
        let proxy = match proxy {
            Some(Ok(p)) => Some(p),
            Some(Err(e)) => return Err(e),
            None => None,
        };
        let budget = deadline.saturating_duration_since(Instant::now());
        let config = ureq::Agent::config_builder()
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .timeout_global(Some(budget))
            .timeout_per_read(Some(READ_SLICE))
            .max_redirects(0) // 重定向由下面自己逐跳校验，不交给客户端偷偷跟
            .proxy(proxy);
        Ok(config.build().new_agent())
    }
}

impl Net for LocalNet {
    fn request(&self, request: &NetRequest) -> Result<NetResponse, NetError> {
        self.request_cancellable(request, &CancelToken::new())
    }

    fn request_cancellable(
        &self,
        request: &NetRequest,
        cancel: &CancelToken,
    ) -> Result<NetResponse, NetError> {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        let method = ureq::http::Method::from_bytes(request.method.to_uppercase().as_bytes())
            .map_err(|_| NetError::Invalid(format!("不合法的 HTTP 方法：{}", request.method)))?;
        let deadline = Instant::now() + request.timeout;
        let agent = self.agent(request, deadline)?;
        let mut url = request.url.clone();

        for _hop in 0..=MAX_REDIRECTS {
            cancel.check().map_err(|_| NetError::Cancelled)?;
            let mut builder = ureq::http::Request::builder()
                .method(method.clone())
                .uri(&url);
            for (key, value) in &request.headers {
                builder = builder.header(key, value);
            }
            let http_request = builder
                .body(request.body.clone().unwrap_or_default())
                .map_err(|e| NetError::Invalid(e.to_string()))?;
            let response = agent
                .run(http_request)
                .map_err(|e| classify_ureq(e, cancel, deadline))?;

            let status = response.status().as_u16();
            if (300..400).contains(&status) && request.follow_redirects {
                let next = response
                    .headers()
                    .get(ureq::http::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
                    .ok_or_else(|| NetError::RedirectDenied(url.clone()))?;
                let resolved = resolve_relative(&url, &next)?;
                validate_scheme(&resolved)?;
                url = resolved;
                continue;
            }

            let headers = response
                .headers()
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or_default().to_string()))
                .collect();
            let body = read_bounded(response.into_body(), request.max_bytes, cancel, deadline)?;
            return Ok(NetResponse {
                status,
                body,
                headers,
            });
        }
        Err(NetError::RedirectDenied(format!(
            "重定向超过 {MAX_REDIRECTS} 跳：{url}"
        )))
    }
}

fn read_bounded(
    body: ureq::Body,
    max_bytes: usize,
    cancel: &CancelToken,
    deadline: Instant,
) -> Result<String, NetError> {
    let mut reader = body.into_reader();
    let mut chunk = [0u8; 8192];
    let mut out: Vec<u8> = Vec::new();
    loop {
        cancel.check().map_err(|_| NetError::Cancelled)?;
        if Instant::now() >= deadline {
            return Err(NetError::Timeout);
        }
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if out.len() > max_bytes {
                    return Err(NetError::TooLarge(max_bytes));
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return Err(NetError::Io(e.to_string())),
        }
    }
    String::from_utf8(out).map_err(|e| NetError::Io(format!("响应体不是 UTF-8：{e}")))
}

fn classify_ureq(error: ureq::Error, cancel: &CancelToken, deadline: Instant) -> NetError {
    if cancel.is_cancelled() {
        return NetError::Cancelled;
    }
    if Instant::now() >= deadline || matches!(error, ureq::Error::Timeout(_)) {
        return NetError::Timeout;
    }
    NetError::Io(error.to_string())
}

fn validate_scheme(url: &str) -> Result<(), NetError> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(())
    } else {
        Err(NetError::RedirectDenied(url.to_string()))
    }
}

/// 只处理重定向里常见的绝对 URL 与以 `/` 开头的相对路径；其余按非法目标拒绝，
/// 不猜 base，避免把 `//evil.com` 误拼成可信主机。
fn resolve_relative(base: &str, location: &str) -> Result<String, NetError> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(location.to_string());
    }
    if location.starts_with('/') && !location.starts_with("//") {
        let scheme_end = base.find("://").ok_or_else(|| NetError::Invalid(base.to_string()))?;
        let authority_end = base[scheme_end + 3..]
            .find('/')
            .map(|idx| scheme_end + 3 + idx)
            .unwrap_or(base.len());
        return Ok(format!("{}{}", &base[..authority_end], location));
    }
    Err(NetError::RedirectDenied(location.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jump_proxy_is_not_an_outbound_proxy() {
        let jump = GlobalProxy {
            kind: ProxyType::Jump,
            host: "jump".into(),
            port: 22,
        };
        let req = NetRequest::default();
        assert_eq!(LocalNet::proxy_url(&req, Some(&jump)).unwrap(), None);
    }

    #[test]
    fn explicit_proxy_cannot_claim_a_bypass() {
        let req = NetRequest {
            proxy: Some("none".into()),
            ..NetRequest::default()
        };
        assert!(matches!(
            LocalNet::proxy_url(&req, None),
            Err(NetError::Invalid(_))
        ));
    }

    #[test]
    fn redirect_targets_are_not_guessed() {
        assert_eq!(
            resolve_relative("https://a.example/x", "/y").unwrap(),
            "https://a.example/y"
        );
        assert!(resolve_relative("https://a.example/x", "//evil.example/z").is_err());
        assert!(resolve_relative("https://a.example/x", "y").is_err());
    }

    #[test]
    fn only_http_schemes_survive_validation() {
        assert!(validate_scheme("https://a.example").is_ok());
        assert!(validate_scheme("file:///etc/passwd").is_err());
    }
}
