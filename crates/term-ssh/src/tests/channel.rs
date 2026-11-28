//! `channel.rs` 的单元测试。放在 `src/tests/` 下既保留 crate 内私有项的访问权，
//! 又不计入 4j 的「单文件代码行」门禁（该门禁用 `*/tests/*` 排除测试文件）。

use std::time::{Duration, Instant};

use super::*;
use crate::options::AuthMethod;

#[test]
fn a_clean_remote_exit_has_no_code_in_the_text() {
    assert_eq!(finish(Some(0), false), " exited");
    assert_eq!(finish(Some(0), true), " exited");
}

#[test]
fn a_failing_remote_exit_carries_its_number() {
    assert_eq!(finish(Some(3), false), " exited with code 3");
}

#[test]
fn a_signal_is_not_reported_as_an_exit_code() {
    assert_eq!(finish(None, true), " stopped");
}

#[test]
fn a_plain_close_without_status_says_so() {
    assert_eq!(finish(None, false), " connection closed");
}

#[test]
fn a_dropped_connection_is_never_worded_like_a_finished_command() {
    assert_eq!(finish_lost(None), " connection lost");
    // 已知退出码时，仍然报那个码：命令真的跑完了，只是连接随后断了。
    assert_eq!(finish_lost(Some(7)), " exited with code 7");
    assert!(!finish_lost(None).contains("exited"));
}

#[test]
fn a_closed_port_is_reported_as_a_connect_failure() {
    // 先占一个端口再放掉：这个端口此刻一定没人监听，连接会被立刻拒绝。
    // 不用伪造域名——那要靠 DNS 不解析，而 DNS 在 CI 里是最不可靠的一环。
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port();
    let mut opts = SshOptions::new(
        "127.0.0.1",
        "root",
        AuthMethod::Password {
            password: "x".to_string(),
        },
    );
    opts.port = port;
    opts.connect_timeout = Duration::from_secs(5);
    let e = connect(opts).unwrap_err();
    assert!(matches!(e, SshError::Connect(_)), "{e:?}");
    assert!(e.to_string().contains("无法连接"), "{e}");
}

#[test]
fn an_incomplete_option_fails_before_any_thread_starts() {
    let mut opts = SshOptions::new(
        "",
        "root",
        AuthMethod::Password {
            password: "x".to_string(),
        },
    );
    opts.host.clear();
    let e = connect(opts).unwrap_err();
    assert!(matches!(e, SshError::Config(_)), "{e:?}");
}

#[test]
fn a_zero_connect_timeout_uses_the_handshake_fallback() {
    let mut opts = SshOptions::new(
        "h",
        "u",
        AuthMethod::Password {
            password: "x".into(),
        },
    );
    opts.connect_timeout = Duration::ZERO;
    assert_eq!(handshake_budget(&opts), HANDSHAKE_FALLBACK);
    opts.connect_timeout = Duration::from_secs(7);
    assert_eq!(handshake_budget(&opts), Duration::from_secs(7));
}

#[test]
fn credentials_are_wiped_after_the_handshake() {
    use crate::options::{OutboundProxy, ProxyAuth, ProxyKind};
    let mut opts = SshOptions::new(
        "h",
        "u",
        AuthMethod::Password {
            password: "secret".into(),
        },
    );
    opts.auth_chain = vec![
        AuthMethod::PrivateKey {
            path: "/tmp/key".into(),
            passphrase: Some("phrase".into()),
        },
        AuthMethod::KeyboardInteractive {
            answers: vec!["answer".into()],
        },
    ];
    opts.outbound_proxy = Some(OutboundProxy {
        kind: ProxyKind::Http,
        host: "proxy".into(),
        port: 8080,
        auth: Some(ProxyAuth {
            username: "p".into(),
            password: "proxy-secret".into(),
        }),
        dns_over_proxy: true,
    });

    opts.scrub_credentials();

    assert!(matches!(&opts.auth, AuthMethod::Password { password } if password.is_empty()));
    assert!(matches!(
        &opts.auth_chain[0],
        AuthMethod::PrivateKey { passphrase: None, .. }
    ));
    assert!(matches!(
        &opts.auth_chain[1],
        AuthMethod::KeyboardInteractive { answers } if answers.iter().all(String::is_empty)
    ));
    assert!(opts
        .outbound_proxy
        .as_ref()
        .and_then(|p| p.auth.as_ref())
        .is_some_and(|a| a.password.is_empty()));
    // 非凭据字段不能被顺手清掉：worker 之后还要用 timeout / 尺寸这些。
    assert_eq!(opts.host, "h");
    assert_eq!(opts.port, 22);
}

#[test]
fn bounded_join_detaches_a_worker_that_never_signals_done() {
    // 模拟卡在内核里、永远不发完成信号的 worker。
    let (release_tx, release_rx) = channel::<()>();
    let worker = std::thread::spawn(move || {
        let _ = release_rx.recv();
    });
    let (_keep_done_alive, done_rx) = channel::<()>();
    let started = Instant::now();
    assert!(!bounded_join(worker, done_rx, Duration::from_millis(30)));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "有界 join 不能把调用方钉住"
    );
    let _ = release_tx.send(());
}

#[test]
fn bounded_join_reaps_a_worker_that_finishes() {
    let (done_tx, done_rx) = channel::<()>();
    let worker = std::thread::spawn(move || {
        let _ = done_tx.send(());
    });
    assert!(bounded_join(worker, done_rx, Duration::from_secs(1)));
}

/// 取消点必须在握手里被观察到：取消优先于一个 60 秒都不会完成的握手。
#[tokio::test]
async fn a_cancelled_handshake_returns_promptly() {
    let cancel = Cancel::new();
    let late_cancel = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        late_cancel.fire();
    });
    let stuck = async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        Ok::<_, SshError>(())
    };
    let started = Instant::now();
    let err = await_handshake(Duration::from_secs(60), stuck, &cancel)
        .await
        .expect_err("取消必须赢过握手");
    assert!(matches!(err, SshError::Channel(_)), "{err:?}");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "取消后不该等握手兜底"
    );
}

/// 取消后的 worker 必须能**回收**（不是 detach），且它的 `SshOptions` 已清零。
#[test]
fn a_cancelled_worker_is_joined_and_clears_its_options() {
    let cancel = Cancel::new();
    let worker_cancel = cancel.clone();
    let (done_tx, done_rx) = channel();
    let (secret_tx, secret_rx) = channel::<bool>();
    let mut opts = SshOptions::new(
        "h",
        "u",
        AuthMethod::Password {
            password: "secret".into(),
        },
    );
    let worker = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("建测试运行时");
        rt.block_on(worker_cancel.wait());
        opts.scrub_credentials();
        let empty =
            matches!(&opts.auth, AuthMethod::Password { password } if password.is_empty());
        let _ = secret_tx.send(empty);
        let _ = done_tx.send(());
    });

    cancel.fire();
    assert!(
        bounded_join(worker, done_rx, Duration::from_secs(1)),
        "取消后 worker 必须被回收"
    );
    assert!(
        secret_rx.recv_timeout(Duration::from_millis(100)).unwrap(),
        "退出路径上的凭据必须清掉"
    );
}

/// 端到端判据：外层 ready 超时（不是内层握手超时）时，取消位被点亮，
/// worker 清凭据后退出，有界 join 回收它——不留带密码的线程。
#[test]
fn a_timed_out_connect_is_cancelled_scrubbed_and_reaped() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (release_tx, release_rx) = channel::<()>();
    // 接受连接但不说 SSH：让握手永远拿不到结果。非阻塞 + 放行通道保证测试
    // 结束时这个替身线程一定能收摊，不会反过来拖住测试。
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

    let mut opts = SshOptions::new(
        "127.0.0.1",
        "root",
        AuthMethod::Password {
            password: "secret".into(),
        },
    );
    opts.port = addr.port();
    opts.connect_timeout = Duration::from_millis(300);
    let baseline = SCRUB_CALLS.load(Ordering::Relaxed);
    let started = Instant::now();
    // 30ms 的外层预算抢在内层 300ms 之前：稳稳走到超时分支。
    let err = connect_inner(opts, Some(Duration::from_millis(30))).unwrap_err();
    assert!(matches!(err, SshError::Channel(_)), "{err:?}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "超时分支不能把调用方钉住"
    );
    assert!(
        SCRUB_CALLS.load(Ordering::Relaxed) > baseline,
        "超时退出路径也必须清凭据"
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while ACTIVE_WORKERS.load(Ordering::Relaxed) != 0 {
        assert!(
            Instant::now() < deadline,
            "超时后仍有 worker 残留（detach 掉了带密码的线程）"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let _ = release_tx.send(());
    let _ = hold.join();
}
