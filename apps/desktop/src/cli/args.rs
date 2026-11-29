//! API 启动参数的唯一解析处（GUI 与薄 CLI 共用）。
//!
//! # 口径
//!
//! - `startup`：前台窗口默认**不开 API**。只有 `--api-port <1..65535>` 才开放；
//!   `--api-host <host>` 可选，默认 `127.0.0.1`。只给 host 不给 port 是用法错误。
//!   缺值 / 非法值一律退出码 2，沿用 `--headless` 的显式报错风格。
//! - `client`：`api` / `mcp` 也认这两个 flag 来决定连哪儿（不给则用默认端点：
//!   回环 + `WINDTERM_CONTROL_PORT`），另认 `--launch`：连不上时才显式拉起一个
//!   带同样参数的主窗口进程；默认行为仍是报错，绝不悄悄拉起。
//!
//! 解析是纯函数，不碰 socket、不碰进程、不读环境变量以外的状态，便于单测
//! 钉住「无参数 = 不监听」与错误退出码。

use std::fmt;

use crate::bridge::control::{self, Config, LOOPBACK_IP};

pub const API_HOST_FLAG: &str = "--api-host";
pub const API_PORT_FLAG: &str = "--api-port";
pub const LAUNCH_FLAG: &str = "--launch";

/// 启动参数错误。不是 `String`：错误边界要带分类（verify.sh 4q 冻结）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgsError {
    MissingValue(&'static str),
    InvalidPort(String),
    HostWithoutPort,
    EmptyHost,
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ArgsError::MissingValue(flag) => {
                write!(f, "{flag} 缺少参数值")
            }
            ArgsError::InvalidPort(value) => {
                write!(f, "{API_PORT_FLAG} 需要 1..65535 的整数，收到：{value}")
            }
            ArgsError::HostWithoutPort => write!(
                f,
                "{API_HOST_FLAG} 必须和 {API_PORT_FLAG} 一起给：端口是必填项，host 才是可选的"
            ),
            ArgsError::EmptyHost => write!(f, "{API_HOST_FLAG} 不能是空串"),
        }
    }
}

impl std::error::Error for ArgsError {}

/// GUI 启动参数用法说明。只在报错时打到 stderr。
pub const STARTUP_USAGE: &str = "\
控制面启动参数（API 默认关闭）：
  --api-port <1..65535>   显式开放控制端点；不给就不监听
  --api-host <host>       可选，默认 127.0.0.1；非回环地址启动时会在 stderr 警告
  --help                  可查看无窗口子命令说明（term-desk --help）";

/// 一条扫描结果：只取关心的三个 flag，其余按原顺序留给调用方。
#[derive(Debug, Default)]
struct Flags {
    host: Option<String>,
    port: Option<u16>,
    launch: bool,
    rest: Vec<String>,
}

/// 扫描 flag。重复出现时以最后一次为准；`--launch` 只记布尔。
/// flag 的值不能是另一个 flag（否则把 `--demo` 当 host 会比缺值更糟）。
fn scan(rest: &[String]) -> Result<Flags, ArgsError> {
    let mut out = Flags::default();
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if arg == API_HOST_FLAG || arg == API_PORT_FLAG {
            let value = rest
                .get(i + 1)
                .filter(|next| !next.starts_with("--"))
                .ok_or(ArgsError::MissingValue(if arg == API_HOST_FLAG {
                    API_HOST_FLAG
                } else {
                    API_PORT_FLAG
                }))?;
            if arg == API_PORT_FLAG {
                let port =
                    control::parse_port(value).ok_or_else(|| ArgsError::InvalidPort(value.clone()))?;
                out.port = Some(port);
            } else {
                if value.trim().is_empty() {
                    return Err(ArgsError::EmptyHost);
                }
                out.host = Some(value.clone());
            }
            i += 2;
        } else if arg == LAUNCH_FLAG {
            out.launch = true;
            i += 1;
        } else {
            out.rest.push(arg.to_string());
            i += 1;
        }
    }
    Ok(out)
}

/// 前台启动：无参数 → `None`（一个字节都不监听）；有 port → 显式端点。
pub fn api_from_startup(rest: &[String]) -> Result<Option<Config>, ArgsError> {
    let flags = scan(rest)?;
    match (flags.port, flags.host) {
        (Some(port), host) => Ok(Some(Config::new(
            host.unwrap_or_else(|| LOOPBACK_IP.to_string()),
            port,
        ))),
        (None, Some(_)) => Err(ArgsError::HostWithoutPort),
        (None, None) => Ok(None),
    }
}

/// 薄 CLI 的解析结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientArgs {
    pub endpoint: Config,
    /// 仅显式给出时才允许拉起前台；默认「前台没起就报错」。
    pub launch: bool,
    /// 去掉本文认得的 flag 之后剩下的参数，交给 `api::parse` / `mcp`。
    pub command: Vec<String>,
}

/// CLI：`--api-port` / `--api-host` 不给时沿用默认端点（`WINDTERM_CONTROL_PORT`）。
pub fn client_from_args(rest: &[String]) -> Result<ClientArgs, ArgsError> {
    let flags = scan(rest)?;
    let endpoint = Config::new(
        flags.host.unwrap_or_else(|| LOOPBACK_IP.to_string()),
        flags.port.unwrap_or_else(control::control_port),
    );
    Ok(ClientArgs {
        endpoint,
        launch: flags.launch,
        command: flags.rest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(rest: &[&str]) -> Vec<String> {
        rest.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_mean_the_api_stays_closed() {
        assert_eq!(api_from_startup(&argv(&[])), Ok(None));
        // 窗口参数不构成 API 开放。
        assert_eq!(api_from_startup(&argv(&["--screenshot", "a.png"])), Ok(None));
        assert_eq!(api_from_startup(&argv(&["--list-components"])), Ok(None));
    }

    #[test]
    fn an_explicit_port_opens_the_api_with_a_loopback_default_host() {
        assert_eq!(
            api_from_startup(&argv(&["--api-port", "50001"])),
            Ok(Some(Config::loopback(50001)))
        );
        assert_eq!(
            api_from_startup(&argv(&["--api-host", "127.0.0.1", "--api-port", "1234"])),
            Ok(Some(Config::loopback(1234)))
        );
    }

    #[test]
    fn a_non_loopback_host_is_kept_and_warned_by_the_start_path() {
        let cfg = api_from_startup(&argv(&["--api-host", "0.0.0.0", "--api-port", "65535"]))
            .expect("合法")
            .expect("开放");
        assert_eq!(cfg.host, "0.0.0.0");
        assert_eq!(cfg.port, 65535);
        let warning = crate::bridge::non_loopback_warning(&cfg.host).expect("非回环要警告");
        assert!(warning.contains("控制面将监听非回环地址"), "{warning}");
        assert!(crate::bridge::non_loopback_warning("127.0.0.1").is_none());
        assert!(crate::bridge::non_loopback_warning("::1").is_none());
        assert!(crate::bridge::non_loopback_warning("localhost").is_none());
    }

    #[test]
    fn a_missing_or_invalid_value_is_a_usage_error() {
        assert_eq!(
            api_from_startup(&argv(&["--api-port"])),
            Err(ArgsError::MissingValue(API_PORT_FLAG))
        );
        assert_eq!(
            api_from_startup(&argv(&["--api-port", "--demo"])),
            Err(ArgsError::MissingValue(API_PORT_FLAG))
        );
        assert_eq!(
            api_from_startup(&argv(&["--api-port", "0"])),
            Err(ArgsError::InvalidPort("0".to_string()))
        );
        assert_eq!(
            api_from_startup(&argv(&["--api-port", "65536"])),
            Err(ArgsError::InvalidPort("65536".to_string()))
        );
        assert_eq!(
            api_from_startup(&argv(&["--api-port", "abc"])),
            Err(ArgsError::InvalidPort("abc".to_string()))
        );
        assert_eq!(
            api_from_startup(&argv(&["--api-host", "127.0.0.1"])),
            Err(ArgsError::HostWithoutPort)
        );
    }

    #[test]
    fn client_flags_are_stripped_and_the_rest_is_left_for_the_command() {
        let args = client_from_args(&argv(&[
            "call",
            "session_list",
            "--api-host",
            "127.0.0.1",
            "--api-port",
            "50002",
            "--launch",
        ]))
        .expect("解析");
        assert_eq!(args.endpoint, Config::loopback(50002));
        assert!(args.launch);
        assert_eq!(args.command, argv(&["call", "session_list"]));
    }

    #[test]
    fn client_defaults_do_not_launch_and_use_the_default_endpoint() {
        let args = client_from_args(&argv(&["describe"])).expect("解析");
        assert_eq!(args.endpoint, Config::defaulted());
        assert!(!args.launch);
        assert_eq!(args.command, argv(&["describe"]));
    }

    #[test]
    fn help_still_describes_the_flags() {
        assert!(STARTUP_USAGE.contains("--api-port"));
        assert!(STARTUP_USAGE.contains("--api-host"));
        assert!(STARTUP_USAGE.contains("默认关闭"));
    }
}
