//! `term-tunnel` — SSH 隧道：本地转发 / 远程转发 / SOCKS5。
//!
//! ```text
//! 本地程序 ──TCP──▶ [本机监听] ──direct-tcpip──▶ [服务器] ──▶ 目标
//! 远端程序 ──TCP──▶ [服务器监听] ──forwarded-tcpip──▶ [本机] ──▶ 目标
//! SOCKS5 客户端 ──▶ [本机 SOCKS5] ──direct-tcpip──▶ [服务器] ──▶ 客户端指定的目标
//! ```
//!
//! 三条边界：
//! 1. **骑在 `term-ssh` 上**：握手 / 认证 / known_hosts 都用现成的（`Authenticated`），
//!    这里只负责「开通道 + 搬字节」。复制一份握手等于把 known_hosts 写两遍。
//! 2. **对外同步**：`Tunnel::start()` 阻塞到「所有监听都建好了」或「建不起来」为止。
//!    异步只在内部一条线程里（ADR-0017 §决策 2 的笼子）。
//! 3. **失败是局部的**：一条转发建不起来（端口被占、服务端不允许），
//!    `start()` 直接报错——半个隧道比没有隧道更难查。建起来之后某条连接断了，
//!    只影响那一条连接，不动其余。

mod background;
mod error;
mod forward;
mod socks5;
mod tunnel_serve;

pub use background::{TunnelHandle, start_in_background};
pub use error::TunnelError;
pub use forward::{Forward, Kind, Target};

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use term_ssh::{Authenticated, ChannelOpener, Forwarded, SshOptions};
use tokio::net::TcpListener;
use tokio::sync::Notify;

/// 建链阶段的取消信号。原子位给同步检查点用（`connect` 前后、每条监听前后），
/// `Notify` 让 worker 在 `Authenticated::connect` 的 await 里也能被立刻叫醒——
/// 只有同步检查的话，超时分支仍可能被一个慢 connect 拖过有界 join。
#[derive(Clone)]
struct Cancel {
    fired: Arc<AtomicBool>,
    wake: Arc<Notify>,
}

impl Cancel {
    fn new() -> Self {
        Self {
            fired: Arc::new(AtomicBool::new(false)),
            wake: Arc::new(Notify::new()),
        }
    }

    fn fire(&self) {
        self.fired.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    fn is_fired(&self) -> bool {
        self.fired.load(Ordering::Acquire)
    }

    async fn wait(&self) {
        loop {
            if self.is_fired() {
                return;
            }
            self.wake.notified().await;
        }
    }
}

use tunnel_serve::{serve_local, serve_remote, serve_socks5};
#[cfg(test)]
use tokio::io::AsyncRead;
#[cfg(test)]
use tunnel_serve::{listener_gone, pick_target, read_complete};

/// `start()` 超时后留给 worker 收摊的窗口。取消位点亮的情形下它应当很快
/// 自己退出，这里只做有界回收，绝不把调用方重新钉在 `join()` 上。
const START_JOIN_GRACE: Duration = Duration::from_secs(2);

#[cfg(test)]
static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// 「隧道还活着吗」拆成两件事：SSH 那条连接，以及每条规则的监听。
///
/// 过去一个 `AtomicBool` 谁都能写：某条 `-L` 的 accept 失败就把整条隧道
/// 标死，而 SSH 其实还好着；反过来 SSH 已经被服务端断开时，只要没有连接
/// 进来，监听任务永远不报错，界面就一直显示「在跑」。现在两类状态分开记，
/// `is_alive()` 两者都要求为真，SSH 那一半由 `ChannelOpener::is_closed()`
/// 主动轮询驱动，不再等「某条连接恰好失败」。
#[derive(Clone)]
struct Liveness {
    ssh: Arc<AtomicBool>,
    rules: Arc<Vec<Arc<AtomicBool>>>,
}

impl Liveness {
    fn new(rule_count: usize) -> Self {
        Self {
            ssh: Arc::new(AtomicBool::new(true)),
            rules: Arc::new(
                (0..rule_count)
                    .map(|_| Arc::new(AtomicBool::new(true)))
                    .collect(),
            ),
        }
    }

    fn is_alive(&self) -> bool {
        self.ssh.load(Ordering::Relaxed)
            && self.rules.iter().all(|r| r.load(Ordering::Relaxed))
    }

    fn close(&self) {
        self.ssh.store(false, Ordering::Relaxed);
        for rule in self.rules.iter() {
            rule.store(false, Ordering::Relaxed);
        }
    }
}

/// 一条在跑着的隧道。
pub struct Tunnel {
    stop: Arc<Notify>,
    /// `start()` 超时 / `close()` 时点亮：worker 在建链前与每条监听前后检查它，
    /// 超时不再「notify 一下就走人」，而是让 worker 立刻收摊再被有界 join。
    cancel: Cancel,
    alive: Liveness,
    /// 每条规则实际落在哪个端口（`-R` 让服务器挑端口时，这里才有意义）。
    ports: Arc<Mutex<Vec<u16>>>,
    rules: Vec<Forward>,
    worker: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Tunnel {
    /// 只印规则与端口：内部的 `Notify` / 线程句柄对日志没有信息量。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnel")
            .field("rules", &self.rules)
            .field("ports", &self.ports())
            .field("alive", &self.is_alive())
            .finish()
    }
}

impl Tunnel {
    /// 起隧道。返回时**所有监听都已就绪**（或已明确失败）。
    pub fn start(opts: SshOptions, forwards: Vec<Forward>) -> Result<Self, TunnelError> {
        Self::start_inner(opts, forwards, error::START_TIMEOUT)
    }

    /// `budget` 只给测试用：把 15 秒的线上预算压短，才能稳定走到超时分支。
    fn start_inner(
        opts: SshOptions,
        forwards: Vec<Forward>,
        budget: Duration,
    ) -> Result<Self, TunnelError> {
        if forwards.is_empty() {
            return Err(TunnelError::Config("没有任何转发规则".into()));
        }
        for f in &forwards {
            f.validate()?;
        }

        let stop = Arc::new(Notify::new());
        let cancel = Cancel::new();
        let alive = Liveness::new(forwards.len());
        let ports = Arc::new(Mutex::new(Vec::new()));
        let (ready_tx, ready_rx) = channel::<Result<Vec<u16>, TunnelError>>();
        let (done_tx, done_rx) = channel::<()>();

        let worker = {
            let stop = Arc::clone(&stop);
            let cancel = cancel.clone();
            let alive = alive.clone();
            let ports = Arc::clone(&ports);
            let rules = forwards.clone();
            std::thread::Builder::new()
                .name(format!("term-tunnel-{}", opts.host))
                .spawn(move || {
                    #[cfg(test)]
                    ACTIVE_WORKERS.fetch_add(1, Ordering::Relaxed);
                    run(opts, rules, stop, alive, ports, ready_tx, cancel);
                    let _ = done_tx.send(());
                    #[cfg(test)]
                    ACTIVE_WORKERS.fetch_sub(1, Ordering::Relaxed);
                })
                .map_err(error::thread_failed)?
        };

        match ready_rx.recv_timeout(budget) {
            Ok(Ok(found)) => {
                if let Ok(mut slot) = ports.lock() {
                    *slot = found;
                }
                Ok(Self {
                    stop,
                    cancel,
                    alive,
                    ports,
                    rules: forwards,
                    worker: Some(worker),
                })
            }
            Ok(Err(e)) => {
                bounded_join(worker, done_rx);
                Err(e)
            }
            Err(RecvTimeoutError::Disconnected) => {
                bounded_join(worker, done_rx);
                Err(TunnelError::Local(
                    "隧道线程在建好监听前退出（可能是平台不支持或内存不足）".to_string(),
                ))
            }
            Err(RecvTimeoutError::Timeout) => {
                // 不能只 notify 就走：worker 可能正卡在 connect 或 bind 上，
                // notify 那时根本没有 waiter。点亮取消位 + 叫醒 + 有界回收，
                // 让已经 bind 的监听 fd 随 worker 退出一起被关掉。
                cancel.fire();
                stop.notify_one();
                bounded_join(worker, done_rx);
                Err(TunnelError::Config(format!(
                    "{} 秒内没有把隧道建起来（对端不响应？）",
                    budget.as_secs()
                )))
            }
        }
    }

    /// 每条规则实际绑定的端口，顺序与 `start()` 收到的规则一致。
    pub fn ports(&self) -> Vec<u16> {
        self.ports.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// 隧道还活着吗（SSH 连接断了 / 任意一条监听挂了就变 false）。
    pub fn is_alive(&self) -> bool {
        self.alive.is_alive()
    }

    /// 规则的可读描述（状态栏 / 日志）。
    pub fn describe(&self) -> Vec<String> {
        self.rules.iter().map(|f| f.describe()).collect()
    }

    /// 收摊：停监听、撤 `-R`、挂断连接。重复调用安全。
    pub fn close(&mut self) {
        self.cancel.fire();
        self.stop.notify_one();
        self.alive.close();
        // 不等线程：join 会把调用方（UI）卡住几十毫秒。线程自己收尾后退出。
        self.worker.take();
    }
}

/// 有界回收：done 到了才 `join()`，否则丢句柄不钉住调用方。
fn bounded_join(worker: JoinHandle<()>, done: Receiver<()>) -> bool {
    if done.recv_timeout(START_JOIN_GRACE).is_ok() {
        let _ = worker.join();
        true
    } else {
        drop(worker);
        false
    }
}

/// 建链/建监听阶段的统一收摊。所有 abort 都走这里：先回报 ready，
/// 再主动挂断 SSH（带超时，避免对端不回包又把退出路径钉住），最后记死活性。
async fn abort_setup(
    ready: &Sender<Result<Vec<u16>, TunnelError>>,
    alive: &Liveness,
    opener: Option<&ChannelOpener>,
    why: &str,
) {
    let _ = ready.send(Err(TunnelError::Config(why.to_string())));
    if let Some(opener) = opener {
        let _ = tokio::time::timeout(Duration::from_secs(1), opener.disconnect()).await;
    }
    alive.close();
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.close();
    }
}

fn run(
    mut opts: SshOptions,
    rules: Vec<Forward>,
    stop: Arc<Notify>,
    alive: Liveness,
    ports: Arc<Mutex<Vec<u16>>>,
    ready: Sender<Result<Vec<u16>, TunnelError>>,
    cancel: Cancel,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let _ = ready.send(Err(TunnelError::Config(format!("无法创建异步运行时：{e}"))));
            opts.scrub_credentials();
            alive.close();
            return;
        }
    };

    runtime.block_on(async move {
        // connect 之前：外层 ready 超时可能先把取消位点亮，worker 不能连上去再说。
        let auth = if cancel.is_fired() {
            Err(TunnelError::Config("隧道启动被取消（对端不响应？）".to_string()))
        } else {
            // 连 cancel 的 await 一起选：建链卡住时也能立刻被叫醒，而不是
            // 等外层 2 秒 join 窗过去后被 detach。
            tokio::select! {
                biased;
                _ = cancel.wait() => Err(TunnelError::Config(
                    "隧道启动被取消（对端不响应？）".to_string()
                )),
                result = Authenticated::connect(&opts) => result.map_err(|e| e.into()),
            }
        };
        // 成功 / 失败 / 取消统一清凭据：退出路径上的线程不该继续攥着密码。
        opts.scrub_credentials();
        let auth = match auth {
            Ok(a) => a,
            Err(e) => {
                let _ = ready.send(Err(e));
                alive.close();
                return;
            }
        };
        let (opener, forwarded) = split(auth);
        // connect 之后：刚拿到句柄再看一次，取消就不再去建任何监听。
        if cancel.is_fired() {
            abort_setup(&ready, &alive, Some(&opener), "隧道启动被取消（对端不响应？）").await;
            return;
        }

        // 先把所有监听 / 服务器侧监听建起来，再回报「就绪」。
        let mut bound: Vec<u16> = Vec::with_capacity(rules.len());
        let mut remote: Vec<(String, u16, Target)> = Vec::new();
        for (i, rule) in rules.iter().enumerate() {
            // 每条监听建立前都检查：超时路径不能继续 bind 新的 fd。
            if cancel.is_fired() {
                abort_setup(&ready, &alive, Some(&opener), "隧道启动被取消（对端不响应？）").await;
                return;
            }
            match rule {
                Forward::Local { bind, target } => match TcpListener::bind(bind).await {
                    Ok(listener) => {
                        // bind 与取消撞在一起时直接丢 fd，不交给 spawn 的任务。
                        if cancel.is_fired() {
                            drop(listener);
                            abort_setup(&ready, &alive, Some(&opener), "隧道启动被取消（对端不响应？）").await;
                            return;
                        }
                        let actual = listener.local_addr().map(|a| a.port()).unwrap_or(0);
                        bound.push(actual);
                        let opener = opener.clone();
                        // 每条规则一面自己的旗：一条挂了不该把整条隧道标死。
                        let alive = Arc::clone(&alive.rules[i]);
                        let listener_stop = Arc::clone(&stop);
                        let target = target.clone();
                        tokio::spawn(async move {
                            serve_local(listener, target, opener, alive, listener_stop).await
                        });
                    }
                    Err(e) => {
                        let _ = ready.send(Err(TunnelError::Listen {
                            addr: bind.clone(),
                            source: e,
                        }));
                        let _ =
                            tokio::time::timeout(Duration::from_secs(1), opener.disconnect()).await;
                        alive.close();
                        return;
                    }
                },
                Forward::Socks5 { bind } => match TcpListener::bind(bind).await {
                    Ok(listener) => {
                        if cancel.is_fired() {
                            drop(listener);
                            abort_setup(&ready, &alive, Some(&opener), "隧道启动被取消（对端不响应？）").await;
                            return;
                        }
                        let actual = listener.local_addr().map(|a| a.port()).unwrap_or(0);
                        bound.push(actual);
                        let opener = opener.clone();
                        let alive = Arc::clone(&alive.rules[i]);
                        let listener_stop = Arc::clone(&stop);
                        tokio::spawn(async move {
                            serve_socks5(listener, opener, alive, listener_stop).await
                        });
                    }
                    Err(e) => {
                        let _ = ready.send(Err(TunnelError::Listen {
                            addr: bind.clone(),
                            source: e,
                        }));
                        let _ =
                            tokio::time::timeout(Duration::from_secs(1), opener.disconnect()).await;
                        alive.close();
                        return;
                    }
                },
                Forward::Remote {
                    bind_addr,
                    bind_port,
                    target,
                } => match opener.remote_forward(bind_addr, *bind_port).await {
                    Ok(actual) => {
                        if cancel.is_fired() {
                            // 服务端已经开了监听：撤销它再收摊，不留远端残留。
                            let _ = tokio::time::timeout(
                                Duration::from_secs(1),
                                opener.cancel_remote_forward(bind_addr, actual),
                            )
                            .await;
                            abort_setup(&ready, &alive, Some(&opener), "隧道启动被取消（对端不响应？）")
                                .await;
                            return;
                        }
                        bound.push(actual);
                        remote.push((bind_addr.clone(), actual, target.clone()));
                    }
                    Err(e) => {
                        let _ = ready.send(Err(TunnelError::Forward(e.to_string())));
                        let _ = tokio::time::timeout(Duration::from_secs(1), opener.disconnect()).await;
                        alive.close();
                        return;
                    }
                },
            }
        }

        // 全部监听就绪后再看一次：取消就不再起 serve_remote / watcher。
        if cancel.is_fired() {
            abort_setup(&ready, &alive, Some(&opener), "隧道启动被取消（对端不响应？）").await;
            return;
        }
        if !remote.is_empty() {
            let opener = opener.clone();
            let alive = Arc::clone(&alive.ssh);
            let listener_stop = Arc::clone(&stop);
            let rules_for_task = remote.clone();
            tokio::spawn(async move {
                serve_remote(forwarded, rules_for_task, opener, alive, listener_stop).await
            });
        }
        // SSH 可能在没有任何连接进来时被服务端断开；监听任务不会报错，
        // 所以主动盯着 opener 的 is_closed()，别让界面一直显示「在跑」。
        let watcher = opener.clone();
        let watcher_alive = alive.clone();
        let watcher_stop = stop.clone();
        tokio::spawn(async move {
            loop {
                if watcher.is_closed() {
                    watcher_alive.ssh.store(false, Ordering::Relaxed);
                    watcher_stop.notify_one();
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        });
        if let Ok(mut slot) = ports.lock() {
            *slot = bound.clone();
        }
        let _ = ready.send(Ok(bound));

        // 等到显式关闭，**或**任一监听任务退出。后者会先把自己的 `alive`
        // 置 false 再 notify——过去只置旗不叫醒，主任务就抱着 SSH 连接永远等下去。
        stop.notified().await;
        for (addr, port, _) in &remote {
            let _ = tokio::time::timeout(
                Duration::from_secs(1),
                opener.cancel_remote_forward(addr, *port),
            )
            .await;
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), opener.disconnect()).await;
        alive.close();
    });
}

/// 把 `Authenticated` 拆成「开通道手柄」+「远端推来的连接队列」（有界）。
fn split(auth: Authenticated) -> (ChannelOpener, tokio::sync::mpsc::Receiver<Forwarded>) {
    let opener = auth.opener();
    (opener, auth.into_forwarded())
}


#[cfg(test)]
#[path = "tests/lib.rs"]
mod tests;
