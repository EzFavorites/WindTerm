//! `--launch`：连不上前台时，**显式**拉起一个带 API 参数的主窗口进程。
//!
//! 默认行为不变：前台没起就报错退出，绝不悄悄拉起。只有 `api` / `mcp` 收到
//! `--launch` 才走这里。拉起路径用 `std::env::current_exe()`，不按 PATH 找
//! 可执行文件——PATH 可被同用户进程改写，拿它当启动源等于给控制面开后门。
//!
//! 连接与拉起都只认 `ClientArgs.endpoint` 的 host:port：CLI 不会连到别的地址，
//! 拉起的子进程也拿同样的 `--api-host` / `--api-port`，两边不会漂移。

use std::fmt;
use std::io;
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use super::args::{ClientArgs, API_HOST_FLAG, API_PORT_FLAG};
use crate::bridge::client::{Client, ClientError};
use crate::bridge::control::{self, Config};

/// 端点就绪的等待上限。给窗口建窗、绑端口、写 key 文件留出时间。
const READY_TIMEOUT: Duration = Duration::from_secs(20);
const READY_POLL: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub enum LaunchError {
    Client(ClientError),
    NoHome,
    CurrentExe(io::Error),
    Spawn(io::Error),
    NotReady {
        host: String,
        port: u16,
    },
    /// 拉起后仍连不上：两个错误都留着，避免只报第二次的泛化失败。
    AfterLaunch {
        first: Box<ClientError>,
        second: Box<ClientError>,
    },
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchError::Client(err) => write!(f, "{err}"),
            LaunchError::NoHome => write!(f, "定位不到家目录，无法读取控制 key 文件"),
            LaunchError::CurrentExe(err) => {
                write!(f, "无法确定当前可执行文件，拒绝按 PATH 拉起前台：{err}")
            }
            LaunchError::Spawn(err) => write!(f, "拉起前台窗口失败：{err}"),
            LaunchError::NotReady { host, port } => write!(
                f,
                "已拉起前台窗口，但 {host}:{port} 在 {} 秒内没有就绪（key 文件未出现或端口未监听）",
                READY_TIMEOUT.as_secs()
            ),
            LaunchError::AfterLaunch { first, second } => write!(
                f,
                "已拉起前台窗口但仍连不上：首次失败={first}；重试失败={second}"
            ),
        }
    }
}

impl std::error::Error for LaunchError {}

/// 构造拉起命令。公开为函数是为了单测能逐项核对 argv：
/// 程序必须是当前可执行文件，参数必须带指定的 host 与 port。
pub fn build_launch_command(exe: &std::path::Path, cfg: &Config) -> Command {
    let mut cmd = Command::new(exe);
    cmd.arg(API_HOST_FLAG)
        .arg(&cfg.host)
        .arg(API_PORT_FLAG)
        .arg(cfg.port.to_string());
    #[cfg(windows)]
    {
        // 前台窗口要在 CLI 退出后继续活着：新进程组 + 脱离控制台。
        // 用 Win32 常量而不是新加 windows-sys 依赖（verify.sh 4n 钉着它必须为 0）。
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
    }
    cmd
}

/// 一次就绪探测：key 文件已落盘 **且** 指定端点可连。
/// key 按端口命名，所以 host 改写不会让客户端找错文件。
pub fn endpoint_ready(cfg: &Config, key_path: &Path) -> bool {
    key_path.is_file() && TcpStream::connect((cfg.host.as_str(), cfg.port)).is_ok()
}

/// 轮询直到就绪或超时。返回 `false` 时不发起第二次连接。
pub fn wait_until_ready(cfg: &Config, key_path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if endpoint_ready(cfg, key_path) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(READY_POLL);
    }
}

fn spawn_foreground(cfg: &Config) -> io::Result<()> {
    let exe = std::env::current_exe().map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("无法确定当前可执行文件，拒绝按 PATH 拉起前台：{err}"),
        )
    })?;
    // 不等待、不 kill：子进程是独立的前台窗口，CLI 退出后它照常运行。
    let _child = build_launch_command(&exe, cfg).spawn()?;
    Ok(())
}

fn key_path_for(cfg: &Config) -> Result<std::path::PathBuf, LaunchError> {
    control::key_path(cfg.port).ok_or(LaunchError::NoHome)
}

/// 生产入口。先直连；只有带 `--launch` 且直连失败时才 spawn → 等就绪 → 重试。
pub fn connect(args: &ClientArgs) -> Result<Client, LaunchError> {
    connect_with(
        args,
        spawn_foreground,
        wait_until_ready,
        |cfg| Client::connect_endpoint(cfg),
        key_path_for,
    )
}

/// 可注入的连接流程：`connect_with` 是「拉起后以指定端口连接」的被测核心。
/// 生产参数与测试参数走的是同一段代码，测试不必真的开 GUI。
fn connect_with<S, W, C, K>(
    args: &ClientArgs,
    spawn: S,
    wait: W,
    mut connector: C,
    key_path: K,
) -> Result<Client, LaunchError>
where
    S: FnOnce(&Config) -> io::Result<()>,
    W: FnOnce(&Config, &Path, Duration) -> bool,
    C: FnMut(&Config) -> Result<Client, ClientError>,
    K: FnOnce(&Config) -> Result<std::path::PathBuf, LaunchError>,
{
    match connector(&args.endpoint) {
        Ok(client) => Ok(client),
        Err(first) if !args.launch => Err(LaunchError::Client(first)),
        Err(first) => {
            spawn(&args.endpoint).map_err(LaunchError::Spawn)?;
            let path = key_path(&args.endpoint)?;
            if !wait(&args.endpoint, &path, READY_TIMEOUT) {
                return Err(LaunchError::NotReady {
                    host: args.endpoint.host.clone(),
                    port: args.endpoint.port,
                });
            }
            connector(&args.endpoint).map_err(|second| LaunchError::AfterLaunch {
                first: Box::new(first),
                second: Box::new(second),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::control;
    use crate::bridge::lock::LockProbe;
    use std::fs;
    use std::sync::Arc;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    struct NeverLocked;
    impl LockProbe for NeverLocked {
        fn locked(&self) -> Option<bool> {
            Some(false)
        }
    }

    #[test]
    fn launch_command_uses_current_exe_and_the_explicit_port() {
        let exe = std::env::current_exe().expect("测试进程有路径");
        let cfg = Config::new("127.0.0.1", 50003);
        let cmd = build_launch_command(&exe, &cfg);
        assert_eq!(cmd.get_program(), exe.as_os_str(), "不按 PATH 找可执行文件");
        let argv: Vec<String> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            vec![API_HOST_FLAG, "127.0.0.1", API_PORT_FLAG, "50003"],
            "拉起参数必须与 CLI 连接的端点逐字一致"
        );
    }

    #[test]
    fn readiness_needs_both_the_key_file_and_a_listener() {
        let listener = std::net::TcpListener::bind((control::LOOPBACK_IP, 0)).expect("临时端口");
        let port = listener.local_addr().expect("地址").port();
        let cfg = Config::loopback(port);
        let dir = std::env::temp_dir().join(format!("zterm-launch-ready-{}-{port}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let key_path = dir.join(format!("{}{}", control::KEY_FILE_PREFIX, port));
        let _ = fs::remove_file(&key_path);

        assert!(!endpoint_ready(&cfg, &key_path), "没有 key 文件不算就绪");
        fs::write(&key_path, KEY).expect("写 key");
        assert!(endpoint_ready(&cfg, &key_path), "有 listener 与 key 才算就绪");
        drop(listener);
        assert!(!wait_until_ready(&cfg, &key_path, Duration::from_millis(120)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_launch_a_missing_foreground_is_reported_without_spawning() {
        let listener = std::net::TcpListener::bind((control::LOOPBACK_IP, 0)).expect("临时端口");
        let port = listener.local_addr().expect("地址").port();
        drop(listener);
        let args = ClientArgs {
            endpoint: Config::loopback(port),
            launch: false,
            command: Vec::new(),
        };
        let spawned = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = Arc::clone(&spawned);
        let result = connect_with(
            &args,
            |_| {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
            wait_until_ready,
            |cfg| Client::connect_endpoint(cfg),
            key_path_for,
        );
        assert!(matches!(result, Err(LaunchError::Client(ClientError::NotRunning { .. }))));
        assert!(!spawned.load(std::sync::atomic::Ordering::SeqCst), "默认绝不拉起");
    }

    #[test]
    fn launch_spawns_then_connects_on_the_requested_port() {
        let listener = std::net::TcpListener::bind((control::LOOPBACK_IP, 0)).expect("临时端口");
        let port = listener.local_addr().expect("地址").port();
        drop(listener);

        // 假前台：只在 spawn 闭包里起来，确保首次直连确实失败、走的是 --launch 路径。
        let dir = std::env::temp_dir().join(format!("zterm-launch-spawn-{}-{port}", std::process::id()));
        let args = ClientArgs {
            endpoint: Config::loopback(port),
            launch: true,
            command: Vec::new(),
        };
        let spawned = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = Arc::clone(&spawned);
        let mut client = connect_with(
            &args,
            move |_| {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
                let dir = std::env::temp_dir()
                    .join(format!("zterm-launch-spawn-{}-{port}", std::process::id()));
                fs::create_dir_all(&dir)?;
                let key_path = dir.join(format!("{}{}", control::KEY_FILE_PREFIX, port));
                fs::write(&key_path, KEY)?;
                let listener = std::net::TcpListener::bind((control::LOOPBACK_IP, port))?;
                let bound = control::Bound::from_parts(listener, KEY.to_string(), key_path);
                std::thread::spawn(move || {
                    let probe: Arc<dyn LockProbe> = Arc::new(NeverLocked);
                    let _ = crate::bridge::serve_on_with_pool(
                        bound,
                        probe,
                        Arc::new(term_session::SessionPool::new()),
                        term_script::ScriptSessions::new(),
                    );
                });
                Ok(())
            },
            wait_until_ready,
            |cfg| {
                // key 由本测试的临时路径提供；连接的 host:port 仍是参数指定的。
                let text = fs::read_to_string(&key_path_for_test(port)).map_err(ClientError::Io)?;
                Client::connect_to(&cfg.host, cfg.port, text.trim())
            },
            |_| Ok(key_path_for_test(port)),
        )
        .expect("拉起后连上");
        assert!(spawned.load(std::sync::atomic::Ordering::SeqCst), "--launch 必须真的走 spawn");
        let reply = client.call("describe", &serde_json::json!({})).expect("describe 回包");
        assert!(reply.get("methods").is_some(), "连的是真实能力面：{reply}");
        let _ = fs::remove_dir_all(&dir);
    }

    fn key_path_for_test(port: u16) -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!("zterm-launch-spawn-{}-{port}", std::process::id()))
            .join(format!("{}{}", control::KEY_FILE_PREFIX, port))
    }
}
