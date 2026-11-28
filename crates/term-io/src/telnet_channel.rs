//! 原生 Telnet 通道：把 [`term_core::telnet`] 的协商语义接到真实 TCP 上。
//!
//! 前半段（语义层）早已写好却零消费者：`Protocol::Telnet` 一直经
//! `spawn_plan()` 拉系统 `telnet` 客户端塞进 PTY。这里补上另一半——用
//! `std::net::TcpStream` 直连，把「原始字节流 → 纯数据 + 应答」真正拆开：
//!
//! ```text
//! [读线程]  socket.read  →  TelnetNegotiator::feed(chunk)
//!                            ├─ data   → mpsc → drain() → VT
//!                            └─ reply  → 立刻写回 socket
//! [Supervisor] write()   → 数据里的 0xFF 双写 → socket
//!               resize() → set_window_size() → NAWS 子协商 → socket
//! ```
//!
//! # 三条硬约束
//!
//! 1. **只用 std**。不引 tokio / 任何异步面（ADR-0017 的「tokio 笼子」），
//!    也不改 `Cargo.toml`。协商状态机本身是纯语义、零 IO，放在 `term-core`。
//! 2. **协商字节绝不进数据流**。`drain()` 只从读线程派发的 `data` 里取字节；
//!    `IAC ...` / `SB ... SE` 在语义层就被剥掉，`IAC IAC` 在那里还原成单个
//!    `0xFF`。本文件从不把裸 `read()` 的结果交给调用方。
//! 3. **`drain()` 不碰 IO**。它只从 `mpsc::Receiver::try_recv` 取已经到手的
//!    数据；socket 上的等待全部发生在读线程里（每次 `read` 带 50ms 超时，
//!    好让 `close()` 能及时叫停线程）。下行 `mpsc` 是**有界**的：队列满时
//!    读线程阻塞在 send 上、停止读 socket，TCP 接收窗自然给对端施加背压；
//!    Supervisor 只用 `try_recv`，不会在持锁时等待 UI。
//!
//! # 与串口通道的异同
//!
//! 相同：进程内直连、后台读线程、失败**不回退**系统客户端、RX/TX 计数、
//! 断开时 `poll()` 报一次。不同：Telnet 有窗口尺寸（NAWS），`resize()` 会
//! 真的往线上写字；写方向的数据要按 RFC 854 §3 把 `0xFF` 双写转义。
//!
//! # NAWS 的发送时机（RFC 1073）
//!
//! - `open()` 先用 `set_window_size(cols, rows)` **记住**初始尺寸但不发送：
//!   对端还没发 `DO NAWS`。等它发来时，语义层会在 `reply` 里自动补上当前
//!   尺寸（`TelnetNegotiator::negotiate` 的 NAWS 分支），读线程照常写回。
//! - `resize()` 更新尺寸；只有对端已同意 NAWS（`local_enabled(NAWS)`）时才
//!   立即把新的子协商写回，否则仍由上面的「等到 `DO NAWS` 再补发」路径负责。
//!   这样既不会在对端拒绝/未协商时发非法 SB，也不会漏掉初始尺寸。

use std::collections::VecDeque;
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use term_core::session::{Protocol, SessionConfig};
use term_core::telnet::{TelnetNegotiator, IAC, NAWS};

use crate::channel::TermChannel;

/// 读线程一次 `read` 的上限。终端流量是小块，8 KiB 足够且不会撑爆一帧。
const READ_CHUNK: usize = 8 * 1024;

/// 一帧最多交多少下行字节给 VT。与 `term-io::pty` / `term-ssh::channel`
/// 的 `FRAME_BUDGET` 同值：三处都是「一帧的预算」，不该不一样。
///
/// 读线程往**有界** mpsc 里塞，队列满就阻塞、不再读 socket；`collect()` 与
/// `drain()` 还要各自守住这个预算，多出来的留在队列里下一帧再取——否则
/// 一帧里 `mem::take` 掉整个 pending，UI 会被一次 `find /` 级别的输出卡死。
pub const FRAME_BUDGET: usize = 256 * 1024;

/// events 队列最多缓存多少个读线程事件。每块数据最多 `READ_CHUNK` 字节，
/// 所以进程堆里最多约 `EVENT_QUEUE_BOUND * READ_CHUNK` = 1 MiB。
/// 满时读线程阻塞在 send 上（见模块文档），其余压力留在内核 TCP 缓冲里。
pub const EVENT_QUEUE_BOUND: usize = 128;

/// `staged` 最多挡回一个事件：一帧的 `FRAME_BUDGET` 用完后，下一块留在
/// staged 里，等下一帧先取它（顺序不变）。其余事件**不取出 mpsc**，
/// 让有界队列继续对读线程施加背压；不丢任何字节。
const STAGED_EVENT_LIMIT: usize = 1;

/// 读超时：读线程每 50ms 至少醒来一次看停止标志，`close()` 才不会干等。
const READ_TIMEOUT: Duration = Duration::from_millis(50);

/// 写超时：对端不读、内核发送缓冲塞满时，`write_all` 不能把 Supervisor 线程
/// 一起钉住。出方向都是小块（键入 / reply / NAWS），500ms 足够宽裕。
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);

/// 连接超时的夹逼范围（秒）。`SessionConfig::connection_timeout` 默认 20s，
/// 对 UI 启动来说太久；这里保留用户配置但夹到 1..=10 秒。
const MIN_CONNECT_SECS: u32 = 1;
const MAX_CONNECT_SECS: u32 = 10;

/// 空包心跳间隔。`SessionConfig.keep_alive` 是秒，0 = 不发（出厂 SSH 那一档
/// 也是 0）；Telnet 没有 SSH 的 `ServerAliveInterval`，所以在读线程里每过
/// 这么多秒往线上写一个 NUL。NUL 是 Telnet 的 NOOP，对端不会把它显示出来，
/// 但足以让中间的 NAT / 防火墙认为这条 TCP 还活着。
fn keepalive_interval(secs: u32) -> Option<Duration> {
    if secs == 0 {
        None
    } else {
        Some(Duration::from_secs(u64::from(secs)))
    }
}

/// 打开原生 Telnet 通道失败的原因。
///
/// 与 [`crate::error::SpawnError`] 的分工：这里是**连接内部**的细节（含主机名、
/// 端口、OS 错误），`open_channel` 再把它折成 `SpawnError::Telnet(String)`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TelnetError {
    /// 主机名为空（正常路径会被 `spawn_plan()` 的 `MissingHost` 先挡下）。
    MissingHost,
    /// 主机名解析不出地址。
    Address {
        host: String,
        port: u16,
        detail: String,
    },
    /// 所有解析出的地址都连不上。
    Connect {
        host: String,
        port: u16,
        detail: String,
    },
    /// 连上了但设置 socket / 起读线程失败。
    Setup { detail: String },
}

impl fmt::Display for TelnetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TelnetError::MissingHost => write!(f, "Telnet 会话缺少主机名"),
            TelnetError::Address { host, port, detail } => {
                write!(f, "无法解析 {host}:{port}：{detail}")
            }
            TelnetError::Connect { host, port, detail } => {
                write!(f, "{host}:{port} 连接失败：{detail}")
            }
            TelnetError::Setup { detail } => write!(f, "初始化 Telnet 连接失败：{detail}"),
        }
    }
}

impl std::error::Error for TelnetError {}

/// 读线程 → 通道的事件。`Data` 是**已剥掉协商**的纯数据；`End` 只发一次。
enum ReaderEvent {
    Data(Vec<u8>),
    End(String),
}

/// 把两条 TCP socket 开关从会话配置应用到刚连好的流上。
///
/// `TCP_NODELAY` 用 std 的稳定 API；`SO_KEEPALIVE` 用 `socket2`——
/// `std::net::TcpStream::set_keepalive` 至今未稳定（rustc 1.94 实测 E0599）。
/// 抽成独立函数是为了让回归测试能直接读回选项值，不必构造一整条
/// `TelnetChannel` 再反查它私有的写半边。设置失败只忽略：选项只是优化，
/// 设不上时这条连接照常可用（与原来的 `set_nodelay` `let _ =` 同款容错）。
pub(crate) fn apply_tcp_options(stream: &TcpStream, config: &SessionConfig) {
    let _ = stream.set_nodelay(config.tcp_low_delay);
    let sock = socket2::SockRef::from(stream);
    let _ = sock.set_keepalive(config.tcp_keep_alive);
}

/// 一条原生 Telnet TCP 连接，实现 [`TermChannel`]。
///
/// 所有 socket 等待都在读线程里；`drain()` / `write()` / `resize()` 由
/// Supervisor 线程独占调用（trait 契约），本结构体因此 `Send`。
pub struct TelnetChannel {
    /// 读线程派发的数据与结束事件（有界，满时读线程阻塞）。
    events: mpsc::Receiver<ReaderEvent>,
    /// 还没被 `collect()` 取走的事件数（含读线程正阻塞在 send 上的那一块）。
    /// 只用于诊断 / 断言水位，实际背压由 `sync_channel` 的容量保证。
    queued: Arc<AtomicUsize>,
    /// `drain()` 之间攒着的纯数据字节（永不超过 [`FRAME_BUDGET`]）。
    pending: Vec<u8>,
    /// `collect()` 已经从 mpsc 取出、但本帧预算不够的事件。放回去等下一帧，
    /// 而不是丢掉或用 `pending` 无限攒着——这就是下行背压的落点。
    staged: VecDeque<ReaderEvent>,
    /// 断开原因，`poll()` 取走即清空。
    notice: Option<String>,
    /// 生命周期是否已结束（对端断开 / 写失败 / `close()`）。
    over: bool,
    /// 用户显式 `close()` 过：之后 `poll()` 恒 `None`，不再报第二次原因。
    closed: bool,
    /// 协商状态机。读线程 `feed()` 与 `resize()` 共用一把锁，保证命令不会
    /// 被拆到两个线程里各解析一半。
    negotiator: Arc<Mutex<TelnetNegotiator>>,
    /// 写半边。读线程写 `reply`、Supervisor 写输入 / NAWS 都经这把锁串行化，
    /// 避免两条 `write_all` 在 TCP 流上交错。
    writer: Arc<Mutex<TcpStream>>,
    /// 线上收到的**原始**字节数（含协商命令，不是 VT 看到的数据量）。
    rx_bytes: Arc<AtomicU64>,
    /// 线上发出的**原始**字节数（含 reply / NAWS）。
    tx_bytes: Arc<AtomicU64>,
    /// 通知读线程收摊。
    stop: Arc<AtomicBool>,
    /// 读线程句柄，`close()` / `Drop` 时 join。
    reader: Option<JoinHandle<()>>,
    /// `telnet <host>:<port>`，状态栏与诊断用。
    description: String,
}

impl TelnetChannel {
    /// 连接 `config.host:config.port` 并起读线程。
    ///
    /// `port == 0` 时回落到 [`Protocol::default_port`]（Telnet = 23）：老配置
    /// 里端口没填不该变成「连 0 端口」。`cols` / `rows` 只用于记住初始窗口
    /// 尺寸，不会在对端 `DO NAWS` 之前往线上发任何字节。
    pub fn open(config: &SessionConfig, cols: usize, rows: usize) -> Result<Self, TelnetError> {
        let host = config.host.trim();
        if host.is_empty() {
            return Err(TelnetError::MissingHost);
        }
        let port: u16 = if config.port == 0 {
            Protocol::Telnet.default_port()
        } else {
            config.port
        };
        let description = format!("telnet {host}:{port}");

        // 先解析再逐个 connect_timeout：DNS 失败与连接失败要分开报，且每个地址
        // 都有上界，UI 不会卡在一个不响应的主机上。
        let addrs: Vec<SocketAddr> = (host, port)
            .to_socket_addrs()
            .map_err(|err| TelnetError::Address {
                host: host.to_string(),
                port,
                detail: err.to_string(),
            })?
            .collect();
        if addrs.is_empty() {
            return Err(TelnetError::Address {
                host: host.to_string(),
                port,
                detail: "主机名没有解析出任何地址".to_string(),
            });
        }
        let timeout = Duration::from_secs(u64::from(
            config
                .connection_timeout
                .clamp(MIN_CONNECT_SECS, MAX_CONNECT_SECS),
        ));
        let mut connected: Option<TcpStream> = None;
        let mut last_detail = "没有可连接的地址".to_string();
        for addr in &addrs {
            match TcpStream::connect_timeout(addr, timeout) {
                Ok(stream) => {
                    connected = Some(stream);
                    break;
                }
                Err(err) => last_detail = err.to_string(),
            }
        }
        let stream = connected.ok_or_else(|| TelnetError::Connect {
            host: host.to_string(),
            port,
            detail: last_detail,
        })?;

        stream
            .set_read_timeout(Some(READ_TIMEOUT))
            .map_err(|err| TelnetError::Setup {
                detail: err.to_string(),
            })?;
        // 交互式终端的两个 socket 开关都在会话配置里，建连时一次性应用。
        apply_tcp_options(&stream, config);
        let writer = stream.try_clone().map_err(|err| TelnetError::Setup {
            detail: err.to_string(),
        })?;
        // 只作用于写半边；读超时在 stream（读线程持有）上。
        let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));

        // 初始尺寸只记住、不发送；对端 DO NAWS 时语义层会在 reply 里补发。
        let mut negotiator = TelnetNegotiator::new();
        let _ = negotiator.set_window_size(clamp_u16(cols), clamp_u16(rows));

        let (events_tx, events_rx) = mpsc::sync_channel(EVENT_QUEUE_BOUND);
        let queued = Arc::new(AtomicUsize::new(0));
        let negotiator = Arc::new(Mutex::new(negotiator));
        let writer = Arc::new(Mutex::new(writer));
        let rx_bytes = Arc::new(AtomicU64::new(0));
        let tx_bytes = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        // 先取值再进闭包：`config` 只借到本函数，不能随 move 闭包逃到线程里。
        let keep_alive = keepalive_interval(config.keep_alive);
        let thread_negotiator = Arc::clone(&negotiator);
        let thread_writer = Arc::clone(&writer);
        let thread_queued = Arc::clone(&queued);
        let thread_rx = Arc::clone(&rx_bytes);
        let thread_tx = Arc::clone(&tx_bytes);
        let thread_stop = Arc::clone(&stop);
        let thread_description = description.clone();
        let reader = thread::Builder::new()
            .name(format!("telnet-reader {host}:{port}"))
            .spawn(move || {
                reader_loop(
                    stream,
                    thread_writer,
                    thread_negotiator,
                    events_tx,
                    thread_queued,
                    thread_rx,
                    thread_tx,
                    thread_stop,
                    thread_description,
                    keep_alive,
                );
            })
            .map_err(|err| TelnetError::Setup {
                detail: err.to_string(),
            })?;

        Ok(Self {
            events: events_rx,
            queued,
            pending: Vec::new(),
            staged: VecDeque::new(),
            notice: None,
            over: false,
            closed: false,
            negotiator,
            writer,
            rx_bytes,
            tx_bytes,
            stop,
            reader: Some(reader),
            description,
        })
    }

    /// 收一个事件进缓冲。`Data` 放不下就退回 `staged` 并返回 false，
    /// 让调用方停手：未取完的留在 mpsc / staged 里，下一帧继续。
    fn absorb(&mut self, event: ReaderEvent) -> bool {
        match event {
            ReaderEvent::Data(bytes) => {
                if self.pending.len().saturating_add(bytes.len()) > FRAME_BUDGET {
                    // collect() 在 try_recv 前为 staged 留好了位置，这里不会越界。
                    // 一块最多 READ_CHUNK (8 KiB) < FRAME_BUDGET，不会永远卡住。
                    debug_assert!(self.staged.len() < STAGED_EVENT_LIMIT);
                    debug_assert!(bytes.len() <= FRAME_BUDGET);
                    self.staged.push_front(ReaderEvent::Data(bytes));
                    return false;
                }
                self.pending.extend_from_slice(&bytes);
            }
            ReaderEvent::End(why) => {
                self.over = true;
                if !self.closed && self.notice.is_none() {
                    self.notice = Some(why);
                }
            }
        }
        true
    }

    /// 把读线程已经派发的事件收进本对象的缓冲，但一帧最多收 [`FRAME_BUDGET`]
    /// 个字节。先处理上一帧被预算挡回来的事件（它们更老），再取 mpsc 里的。
    ///
    /// 这是 `drain()` 与 `poll()` 唯一的「等待」来源——`try_recv` 立刻返回，
    /// 绝不碰 socket，因此不会把 UI 帧钉住。
    fn collect(&mut self) {
        while let Some(event) = self.staged.pop_front() {
            if !self.absorb(event) {
                break;
            }
        }
        while self.pending.len() < FRAME_BUDGET {
            // staged 是「本帧预算挡回的下一块」，只有一块的位置。满了就不再
            // 从 mpsc 取事件——让它留在有界队列里继续对读线程施加背压；
            // 绝不在满的时候取出来丢掉，否则 VT / 日志 / tap 会丢字节。
            if self.staged.len() >= STAGED_EVENT_LIMIT {
                break;
            }
            let Ok(event) = self.events.try_recv() else {
                break;
            };
            self.queued.fetch_sub(1, Ordering::SeqCst);
            if !self.absorb(event) {
                break;
            }
        }
    }

    /// events 队列当前水位（还没被 `collect()` 取走的事件数）。
    ///
    /// 读线程在 send 前登记，上限是 `EVENT_QUEUE_BOUND + 1`：多出的一块正
    /// 阻塞在满队列的 send 上，也就是 socket 背压生效的位置。
    pub fn queued_events(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    /// 写方向出错时收摊，并留下一次给用户看的原因。
    fn end_with(&mut self, why: String) {
        self.over = true;
        if !self.closed && self.notice.is_none() {
            self.notice = Some(why);
        }
    }

    /// 叫停读线程并 join。`close()` 与 `Drop` 共用，保证不留下后台线程。
    fn shutdown_reader(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // shutdown 会同时唤醒另一 clone 上阻塞的 read()。
        let stream = lock(&self.writer);
        let _ = stream.shutdown(Shutdown::Both);
        // 持锁期间绝不 join：读线程也要这把锁写 reply。
        drop(stream);
        // 有界队列下读线程可能正阻塞在 send 上。先抽空队列唤醒它，它醒来
        // 在循环顶部看到 stop 就收摊；End 事件也一并丢弃（close 不报断开）。
        // 这一步必须在 join 之前，否则 close() 会跟自己的读线程互等。
        while self.events.try_recv().is_ok() {
            self.queued.fetch_sub(1, Ordering::SeqCst);
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        self.queued.store(0, Ordering::SeqCst);
    }
}

impl TermChannel for TelnetChannel {
    fn drain(&mut self) -> Vec<u8> {
        if self.closed {
            self.pending.clear();
            self.staged.clear();
            return Vec::new();
        }
        self.collect();
        // 一帧只交预算内的字节；剩下的留在 `pending` 里下一帧再给。
        // collect 已经保证 pending <= FRAME_BUDGET，这里再夹一次是防御性的。
        let take = self.pending.len().min(FRAME_BUDGET);
        // 对端断开（over）时仍要把已到手的最后一帧数据交出去，不能丢屏。
        let out = self.pending[..take].to_vec();
        self.pending.drain(..take);
        out
    }

    fn write(&mut self, bytes: &[u8]) {
        if self.over || self.closed || bytes.is_empty() {
            return;
        }
        // RFC 854 §3：数据里的 0xFF 必须写成 IAC IAC，否则对端会把键入的
        // 字节误当命令。reply / NAWS 已经是编码好的命令，不走这里。
        let escaped = escape_iac(bytes);
        if let Err(err) = write_wire(&self.writer, &self.tx_bytes, &escaped) {
            self.end_with(format!("telnet write failed: {}: {err}", self.description));
        }
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        if self.over || self.closed {
            return;
        }
        // 与读线程共用状态机：set_window_size 记住尺寸并返回 NAWS 子协商，
        // local_enabled 决定此刻该不该真的发出去（见模块文档）。
        let naws: Option<Vec<u8>> = {
            let mut negotiator = lock(&self.negotiator);
            let encoded = negotiator.set_window_size(clamp_u16(cols), clamp_u16(rows));
            if negotiator.local_enabled(NAWS) {
                Some(encoded)
            } else {
                None
            }
        };
        if let Some(bytes) = naws {
            // 已由语义层做过 0xFF 双写，这里绝不能再转义一次。
            if let Err(err) = write_wire(&self.writer, &self.tx_bytes, &bytes) {
                self.end_with(format!("telnet write failed: {}: {err}", self.description));
            }
        }
    }

    fn poll(&mut self) -> Option<String> {
        self.collect();
        if self.closed {
            return None;
        }
        self.notice.take()
    }

    fn finished(&self) -> bool {
        self.over || self.closed
    }

    fn close(&mut self) {
        self.closed = true;
        self.over = true;
        self.notice = None;
        self.pending.clear();
        self.staged.clear();
        self.shutdown_reader();
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn counters(&self) -> Option<(u64, u64)> {
        Some((
            self.rx_bytes.load(Ordering::SeqCst),
            self.tx_bytes.load(Ordering::SeqCst),
        ))
    }

    fn status_note(&self) -> Option<String> {
        let rx = self.rx_bytes.load(Ordering::SeqCst);
        let tx = self.tx_bytes.load(Ordering::SeqCst);
        Some(format!("rx {rx} B / tx {tx} B"))
    }
}

impl Drop for TelnetChannel {
    fn drop(&mut self) {
        // 没走 close() 也要收掉读线程：测试夹具、Supervisor 提前退出都靠它。
        self.closed = true;
        self.over = true;
        self.shutdown_reader();
    }
}

/// `Mutex` 被污染时也要继续：读线程不 panic，污染只可能是别处的意外，
/// 直接吞掉会让会话永远卡住。
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 把所有出方向字节串行地写到 socket，成功才累加 TX 计数。
///
/// 返回 `io::Error` 而不是 `String`：本 crate 的对外边界错误必须是分类枚举，
/// 内部辅助函数同样不把错误拍平成字符串（4i 判据）。
fn write_wire(
    writer: &Mutex<TcpStream>,
    tx_bytes: &AtomicU64,
    bytes: &[u8],
) -> Result<(), std::io::Error> {
    if bytes.is_empty() {
        return Ok(());
    }
    let mut stream = lock(writer);
    stream.write_all(bytes)?;
    tx_bytes.fetch_add(bytes.len() as u64, Ordering::SeqCst);
    Ok(())
}

/// 数据方向转义：每个 `0xFF` 写成 `IAC IAC`（RFC 854 §3）。
fn escape_iac(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        out.push(byte);
        if byte == IAC {
            out.push(IAC);
        }
    }
    out
}

/// 终端的 `usize` 行列 → NAWS 的 `u16`，超界夹到上限而不是回绕。
fn clamp_u16(value: usize) -> u16 {
    value.min(u16::MAX as usize) as u16
}

/// 读超时 / 信号中断不是故障，继续下一轮并检查停止标志。
fn is_transient(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

/// 读线程主体：收字节 → 语义层分流 → `data` 入队、`reply` 立即写回。
///
/// `events` 是 `sync_channel`：满时下面的 `send` 阻塞，本线程停止读 socket，
/// TCP 接收窗给对端施加背压。登记水位在 send 之前，因此阻塞中的那一块也计入。
#[allow(clippy::too_many_arguments)]
fn reader_loop(
    mut stream: TcpStream,
    writer: Arc<Mutex<TcpStream>>,
    negotiator: Arc<Mutex<TelnetNegotiator>>,
    events: mpsc::SyncSender<ReaderEvent>,
    queued: Arc<AtomicUsize>,
    rx_bytes: Arc<AtomicU64>,
    tx_bytes: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    description: String,
    keep_alive: Option<Duration>,
) {
    let mut buf = [0u8; READ_CHUNK];
    let mut ending: Option<String> = None;
    // 心跳计时起点 = 连接建立时刻，而不是第一次 read 超时：对端一直不说话时
    // 也要按时发第一个 NUL。读线程每 50ms 至少醒来一次，所以精度够用。
    let mut last_keepalive = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Some(interval) = keep_alive {
            if last_keepalive.elapsed() >= interval {
                last_keepalive = Instant::now();
                if let Err(err) = write_wire(&writer, &tx_bytes, b"\0") {
                    ending = Some(format!("telnet keepalive failed: {description}: {err}"));
                    break;
                }
            }
        }
        match stream.read(&mut buf) {
            Ok(0) => {
                ending = Some(format!("telnet disconnected: {description}"));
                break;
            }
            Ok(n) => {
                rx_bytes.fetch_add(n as u64, Ordering::SeqCst);
                // 整块喂给语义层：它自己跨 feed 保留 IAC / SB 前缀状态，
                // 所以 TCP 把命令拆到两个包里也不会漏解析。
                let mut output = {
                    let mut negotiator = lock(&negotiator);
                    negotiator.feed(&buf[..n])
                };
                if !output.data.is_empty() {
                    let data = std::mem::take(&mut output.data);
                    queued.fetch_add(1, Ordering::SeqCst);
                    if events.send(ReaderEvent::Data(data)).is_err() {
                        queued.fetch_sub(1, Ordering::SeqCst);
                        break; // 通道已被丢弃
                    }
                }
                if !output.reply.is_empty() {
                    let reply = std::mem::take(&mut output.reply);
                    if let Err(err) = write_wire(&writer, &tx_bytes, &reply) {
                        ending = Some(format!("telnet write failed: {description}: {err}"));
                        break;
                    }
                }
            }
            Err(err) if is_transient(err.kind()) => {
                // read_timeout 已经让 WouldBlock/TimedOut 等了 50ms；Interrupted
                // 可能立刻返回，补一个极短的让出避免空转烧 CPU。
                thread::sleep(Duration::from_millis(1));
            }
            Err(err) => {
                ending = Some(format!("telnet read failed: {description}: {err}"));
                break;
            }
        }
    }
    // close() 主动收摊时不报「断开」——那不是用户需要处理的事件。
    if stop.load(Ordering::SeqCst) {
        return;
    }
    let why = ending.unwrap_or_else(|| format!("telnet closed: {description}"));
    queued.fetch_add(1, Ordering::SeqCst);
    if events.send(ReaderEvent::End(why)).is_err() {
        queued.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_iac_doubles_only_0xff() {
        assert_eq!(escape_iac(b"ls\r\n"), b"ls\r\n".to_vec());
        assert_eq!(
            escape_iac(&[b'a', 0xFF, b'b']),
            vec![b'a', 0xFF, 0xFF, b'b']
        );
        assert_eq!(escape_iac(&[0xFF, 0xFF]), vec![0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn keepalive_zero_means_off_and_other_values_are_seconds() {
        // 出厂 0 = 不发；SSH 把同一字段解释成 ServerAliveInterval，Telnet 这里
        // 必须逐秒照用，不能自己夹一个「最小 10 秒」之类的值。
        assert_eq!(keepalive_interval(0), None);
        assert_eq!(keepalive_interval(1), Some(Duration::from_secs(1)));
        assert_eq!(keepalive_interval(3600), Some(Duration::from_secs(3600)));
    }

    #[test]
    fn clamp_u16_saturates_at_u16_max() {
        assert_eq!(clamp_u16(0), 0);
        assert_eq!(clamp_u16(80), 80);
        assert_eq!(clamp_u16(u16::MAX as usize), u16::MAX);
        assert_eq!(clamp_u16(usize::MAX), u16::MAX);
    }

    #[test]
    fn telnet_error_display_is_actionable() {
        let err = TelnetError::Connect {
            host: "127.0.0.1".to_string(),
            port: 23,
            detail: "Connection refused".to_string(),
        };
        let text = err.to_string();
        assert!(text.contains("127.0.0.1:23"), "{text}");
        assert!(text.contains("Connection refused"), "{text}");
        assert!(TelnetError::MissingHost.to_string().contains("主机名"));
    }

    /// `apply_tcp_options` 必须把配置里的两个 socket 开关真正设到底层 fd 上。
    /// 这是「控件写回配置 → 配置影响运行时」这条链的最后半截：勾了框却没设，
    /// 端点上读回来的值就是 false。
    #[test]
    fn applied_tcp_options_are_readable_back_from_the_socket() {
        // 一对回环连接：不对外服务，纯本地 socket。
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (server, _) = listener.accept().unwrap();

        let sock = socket2::SockRef::from(&client);
        let mut config = SessionConfig::new(Protocol::Telnet);
        config.tcp_keep_alive = true;
        config.tcp_low_delay = true;
        apply_tcp_options(&client, &config);
        assert_eq!(sock.keepalive().unwrap(), true, "SO_KEEPALIVE 没设上");
        assert_eq!(sock.tcp_nodelay().unwrap(), true, "TCP_NODELAY 没设上");

        // 关掉同样要生效：从 true 翻回 false，证明不是「只能开不能关」。
        config.tcp_keep_alive = false;
        config.tcp_low_delay = false;
        apply_tcp_options(&client, &config);
        assert_eq!(sock.keepalive().unwrap(), false);
        assert_eq!(sock.tcp_nodelay().unwrap(), false);

        drop(server);
    }
}
