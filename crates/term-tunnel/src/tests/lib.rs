//! `lib.rs` 的单元测试。放在 `src/tests/` 下保留 crate 内私有项的访问权，
//! 又不计入 4j 的「单文件代码行」门禁（该门禁用 `*/tests/*` 排除测试文件）。

use super::*;
use std::time::Instant;

fn opts() -> SshOptions {
    SshOptions::new(
        "127.0.0.1",
        "root",
        term_ssh::AuthMethod::Password {
            password: "x".into(),
        },
    )
}

/// 活性由「SSH 连接 + 每条规则监听」共同决定：单独一条监听挂掉不能
/// 冒充 SSH 断了，SSH 断了也不能靠「监听还在 accept」被判成活着。
#[test]
fn liveness_combines_ssh_connection_and_each_rule_listener() {
    let live = Liveness::new(2);
    assert!(live.is_alive());
    live.rules[0].store(false, Ordering::Relaxed);
    assert!(!live.is_alive(), "一条规则挂了整条隧道就不算活着");
    // 其它规则不受影响：把那条恢复，SSH 仍然好着。
    live.rules[0].store(true, Ordering::Relaxed);
    assert!(live.is_alive());
    live.ssh.store(false, Ordering::Relaxed);
    assert!(!live.is_alive(), "SSH 关了才算真的断了");
    // close() 把两类旗一起收，重复调用安全。
    live.close();
    assert!(!live.is_alive());
}

#[test]
fn a_tunnel_needs_at_least_one_rule() {
    let e = Tunnel::start(opts(), Vec::new()).unwrap_err();
    assert!(matches!(e, TunnelError::Config(_)), "{e:?}");
}

#[test]
fn a_bad_rule_is_refused_before_any_thread_starts() {
    // 端口 0 的本地监听：规则本身就错，连不上网络就该被挡下。
    let e = Tunnel::start(opts(), vec![Forward::local("127.0.0.1:0", "db", 5432)]).unwrap_err();
    assert!(matches!(e, TunnelError::Config(_)), "{e:?}");
}

#[test]
fn a_remote_connection_without_a_matching_rule_goes_nowhere() {
    let rules = vec![("127.0.0.1".to_string(), 9000u16, Target::new("localhost", 3000))];
    assert_eq!(pick_target(&rules, 1234), None);
}

#[test]
fn a_single_remote_rule_is_used_even_when_the_server_reports_port_zero() {
    let rules = vec![("127.0.0.1".to_string(), 0u16, Target::new("localhost", 3000))];
    assert_eq!(pick_target(&rules, 0), Some(Target::new("localhost", 3000)));
}

#[test]
fn the_port_is_what_decides_between_two_remote_rules() {
    let rules = vec![
        ("127.0.0.1".to_string(), 9000u16, Target::new("localhost", 3000)),
        ("127.0.0.1".to_string(), 9001u16, Target::new("db.internal", 5432)),
    ];
    assert_eq!(pick_target(&rules, 9001), Some(Target::new("db.internal", 5432)));
    assert_eq!(pick_target(&rules, 9000), Some(Target::new("localhost", 3000)));
}

/// 监听任务死掉必须**同时**记死和叫醒主任务；少 notify 那一下，SSH 连接
/// 会被主任务一直抱着（这正是 P2-2 的故障形状）。
#[tokio::test]
async fn a_dead_listener_wakes_the_worker_after_marking_itself_dead() {
    let alive = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(Notify::new());
    let notified = stop.notified();
    tokio::pin!(notified);
    listener_gone(&alive, &stop);
    tokio::time::timeout(std::time::Duration::from_secs(1), notified)
        .await
        .expect("监听任务退出必须叫醒主任务");
    assert!(!alive.load(Ordering::Relaxed), "叫醒之前旗已经该是 false");
}

/// 可控分片的模拟流：chunk=1 是逐字节到达，chunk 很大则整段一起到达。
struct ChunkedReader {
    bytes: Vec<u8>,
    pos: usize,
    chunk: usize,
}

impl AsyncRead for ChunkedReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos >= self.bytes.len() {
            return std::task::Poll::Ready(Ok(()));
        }
        let n = self.chunk.min(self.bytes.len() - self.pos);
        buf.put_slice(&self.bytes[self.pos..self.pos + n]);
        self.pos += n;
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn a_greeting_fed_one_byte_at_a_time_is_read_in_full() {
    // VER / NMETHODS=3 / 三个方法，无认证在第 2 个：拆成 5 次 read。
    let mut src = ChunkedReader {
        bytes: vec![5, 3, 2, 0, 1],
        pos: 0,
        chunk: 1,
    };
    let mut buf = [0u8; 512];
    let mut filled = 0usize;
    let (no_auth, used) = read_complete(&mut src, &mut buf, &mut filled, socks5::read_greeting)
        .await
        .expect("半包 greeting 不该被当成协议错误");
    assert!(no_auth);
    assert_eq!(used, 5);
    assert_eq!(filled, 5, "整条 greeting 都在缓冲里");
}

#[tokio::test]
async fn greeting_and_request_in_one_segment_leaves_the_request_bytes_for_phase_two() {
    let mut wire = vec![5, 1, 0]; // greeting
    wire.extend_from_slice(&[5, 1, 0, 1, 10, 0, 0, 7, 0x1F, 0x90]); // request
    let mut src = ChunkedReader {
        bytes: wire,
        pos: 0,
        chunk: 512,
    };
    let mut buf = [0u8; 512];
    let mut filled = 0usize;
    let (no_auth, used) = read_complete(&mut src, &mut buf, &mut filled, socks5::read_greeting)
        .await
        .expect("greeting");
    assert!(no_auth);
    buf.copy_within(used..filled, 0);
    filled -= used;
    assert_eq!(filled, 10, "greeting 之后的请求字节不能被吞掉");
    let (req, _) = read_complete(&mut src, &mut buf, &mut filled, socks5::read_request)
        .await
        .expect("请求应当直接从未消费字节里解析出来");
    assert_eq!(req.host, "10.0.0.7");
    assert_eq!(req.port, 8080);
}

/// 外层 ready 超时（不是 `Authenticated::connect` 自己失败）时必须点亮
/// 取消位、有界回收 worker，而不是 notify 一下就返回 Err 留着线程和 fd。
#[test]
fn a_timed_out_start_cancels_and_reaps_the_worker() {
    // 接受 TCP 但从不说 SSH：让建链一直悬着。
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let ssh_addr = listener.local_addr().expect("addr");
    let (release_tx, release_rx) = channel::<()>();
    let hold = std::thread::spawn(move || {
        let _ = listener.set_nonblocking(true);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut kept = None;
        while kept.is_none() && Instant::now() < deadline {
            match listener.accept() {
                Ok((stream, _)) => kept = Some(stream),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
        let _ = release_rx.recv();
        drop(kept);
    });

    // 规则本身有效：端口此刻空闲，只有 worker 真去 bind 才会占上。
    let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("probe bind");
    let listen_port = probe.local_addr().expect("probe addr").port();
    drop(probe);

    let mut options = opts();
    options.port = ssh_addr.port();
    options.connect_timeout = Duration::from_millis(300);
    let started = Instant::now();
    let err = Tunnel::start_inner(
        options,
        vec![Forward::local(format!("127.0.0.1:{listen_port}"), "db", 5432)],
        Duration::from_millis(30),
    )
    .unwrap_err();
    assert!(matches!(err, TunnelError::Config(_)), "{err:?}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "超时分支不能把调用方钉住"
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while ACTIVE_WORKERS.load(Ordering::Relaxed) != 0 {
        assert!(Instant::now() < deadline, "超时后仍有隧道 worker 残留");
        std::thread::sleep(Duration::from_millis(5));
    }
    // worker 退出后 runtime 一并收摊：没有任何监听 fd 留在那个端口上。
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", listen_port)).is_ok(),
        "超时路径不能留下已绑定的监听"
    );
    let _ = release_tx.send(());
    let _ = hold.join();
}

/// 取消位在建链之前就点亮时，worker 直接收摊：不连 SSH、不 bind 任何端口。
#[test]
fn a_pre_cancelled_worker_never_connects_or_binds() {
    let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("probe bind");
    let port = probe.local_addr().expect("probe addr").port();
    drop(probe);

    let alive = Liveness::new(1);
    let (ready_tx, ready_rx) = channel();
    run(
        opts(),
        vec![Forward::local(format!("127.0.0.1:{port}"), "db", 5432)],
        Arc::new(Notify::new()),
        alive.clone(),
        Arc::new(Mutex::new(Vec::new())),
        ready_tx,
        {
            let cancel = Cancel::new();
            cancel.fire();
            cancel
        },
    );
    assert!(matches!(
        ready_rx.try_recv(),
        Ok(Err(TunnelError::Config(_)))
    ));
    assert!(!alive.is_alive());
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", port)).is_ok(),
        "取消后的 worker 不该 bind 监听"
    );
}
