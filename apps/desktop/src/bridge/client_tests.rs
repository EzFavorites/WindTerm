//! `bridge/client.rs` 的薄客户端回归：三帧握手顺序、错误三元组透传、
//! at-most-once 与锁屏拒绝帧。
//!
//! 单独成文件（由 `client.rs` 的 `#[cfg(test)] #[path = "client_tests.rs"]` 引入），
//! 与 `mod_tests.rs` / `surface_tests.rs` 同一条理由：夹具与断言占的篇幅不该顶爆
//! 单文件上限，而 `#[path]` 引入的纯测试模块不会污染门禁对生产代码的扫描。
//!
//! # 确定性边界
//!
//! 所有依赖握手的用例共用一对助手：`fake_server` 占唯一端口、accept 环里只对
//! 「等挑战」设短超时（主线程被调度延迟就作废这条连接等重连）、证明 / 拒绝帧
//! 一次序列化后整体写出、先读请求行再回包、回完继续读到客户端关闭；
//! `connect_until_proof` 走生产 `Client::connect`，只在「服务端抢先关连接」这类
//! 瞬时失败上重连，拿到 proof 或明确拒绝就原样交回断言，并带墙钟上限。
//! 断言语义一字不改：锁屏仍是 `Err(Rpc{kind,code:-32003})` 且不发任何凭证，坏证明
//! 仍是 `Err(Auth)`，写后失联仍是 `PossiblyExecuted`，错误三元组逐字透传。
//! 生产 at-most-once / 握手语义不在本文件里改动。

use super::*;
use crate::bridge::control::KEY_FIELD;
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// 服务端脚本。证明签名 / 拒绝帧都在这里一次备好，夹具里不再临时拼 JSON。
struct Script {
    /// 坏证明：签名固定为 "00"，生产客户端必须报 Auth。
    bad_proof: bool,
    /// 附在证明帧上的结构化拒绝字段（预序列化的 JSON 字面量）。
    reject: Option<&'static str>,
    /// 请求行必须包含的动词。
    method: &'static str,
    /// 请求行之后的回包；None 表示读完请求就断连（写后失联）。
    reply: Option<&'static str>,
}

impl Script {
    fn good(method: &'static str, reply: &'static str) -> Self {
        Self { bad_proof: false, reject: None, method, reply: Some(reply) }
    }

    fn bad_proof() -> Self {
        Self { bad_proof: true, reject: None, method: "wait", reply: None }
    }

    fn locked() -> Self {
        Self {
            bad_proof: false,
            reject: Some(r#"{"kind":"locked","code":-32003,"message":"屏幕已锁定"}"#),
            method: "wait",
            reply: None,
        }
    }

    fn lost_after_write() -> Self {
        Self { bad_proof: false, reject: None, method: "write", reply: None }
    }
}

/// 服务端观测值。断言全部留在主线程：服务端只记账，不在工作线程里 panic。
#[derive(Clone, Default)]
struct Seen {
    /// 读到合法挑战帧的连接数（短超时作废的连接不计）。
    challenges: Arc<AtomicUsize>,
    /// 收到 `auth.key` 帧的次数。新客户端**永远**是 0：key 不上线，
    /// 这条计数器就是「key 没过线」的判据（拒绝 / 坏证明后同样应为 0）。
    key_frames: Arc<AtomicUsize>,
    /// 收到客户端证明帧的次数（准入路径应恰好 1）。
    proofs: Arc<AtomicUsize>,
    /// 客户端证明与本端期望不符的次数。
    wrong_proofs: Arc<AtomicUsize>,
    /// 最近一次挑战的 nonce 长度。
    nonce_len: Arc<AtomicUsize>,
    /// 收到的请求行数。
    requests: Arc<AtomicUsize>,
    /// 回包之后又收到的请求行数（重发）。
    retransmits: Arc<AtomicUsize>,
}

fn count(counter: &Arc<AtomicUsize>) -> usize {
    counter.load(Ordering::SeqCst)
}

/// 唯一的临时服务端助手：唯一端口 + accept 环 + 预序列化帧 + 先读请求再回包 +
/// 保持连接直到客户端关闭。返回端口与观测值供主线程断言。
fn fake_server(script: Script) -> (u16, Seen) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
    let port = listener.local_addr().expect("地址").port();
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || loop {
        let (mut stream, _) = listener.accept().expect("accept");
        // 短超时只套在「等挑战」这一步：主线程被调度延迟时这一条连接作废，
        // 回到 accept 等确定性助手重连，而不是 panic 把连接关掉。
        stream
            .set_read_timeout(Some(control::AUTH_TIMEOUT))
            .expect("认证短超时");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let challenge = match read_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            _ => continue,
        };
        log.challenges.fetch_add(1, Ordering::SeqCst);
        let nonce = challenge[CHALLENGE_FIELD]["nonce"].as_str().expect("nonce");
        log.nonce_len.store(nonce.len(), Ordering::SeqCst);
        // 握手之后给足调度余量：并行全量下主线程可能在 connect 返回后才
        // 被调度到写请求行，5s 短超时会再把这条连接作废。
        stream.set_read_timeout(Some(Duration::from_secs(15))).expect("超时");

        // 服务端这一侧的 nonce：客户端证明的签名输入里必须有它，否则客户端
        // 回出来的证明可以被重放到下一次连接上。
        let server_nonce = "b".repeat(64);
        let signature = if script.bad_proof {
            "00".to_string()
        } else {
            good_proof(nonce, &server_nonce)
        };
        let mut proof = json!({PROOF_FIELD: {
            "alg": "hmac-sha256",
            "signature": signature,
            "nonce": server_nonce,
        }});
        if let Some(reject) = script.reject {
            let reject: Value = serde_json::from_str(reject).expect("预序列化拒绝帧");
            proof[REJECT_FIELD] = reject;
        }
        // 证明 / 拒绝帧一次序列化、整体写出：accept 之后不再有让出 CPU 的工作。
        let frame = serde_json::to_string(&proof).expect("证明帧序列化");
        stream.write_all(frame.as_bytes()).expect("回证明");
        stream.write_all(b"\n").expect("回证明换行");
        stream.flush().expect("冲刷证明");

        if script.bad_proof || script.reject.is_some() {
            // 拒绝后客户端绝不能回证明：短超时应读到 EOF，读到任何帧都记账，
            // 由主线程断言「不泄露 key」。
            stream.set_read_timeout(Some(control::AUTH_TIMEOUT)).expect("超时");
            if let Ok(Some(frame)) = read_frame(&mut reader) {
                if frame.get(KEY_FIELD).is_some() {
                    log.key_frames.fetch_add(1, Ordering::SeqCst);
                }
                if frame.get(PROOF_FIELD).is_some() {
                    log.proofs.fetch_add(1, Ordering::SeqCst);
                }
            }
            break;
        }

        // 读完客户端证明才能继续回协议行：顺带核一遍签名，证明「客户端真的
        // 按 (服务端 nonce, 客户端 nonce) 签了」而不是随便回了个非空串。
        if let Some(reply) = read_frame(&mut reader).expect("读客户端证明") {
            if reply.get(KEY_FIELD).is_some() {
                log.key_frames.fetch_add(1, Ordering::SeqCst);
            }
            log.proofs.fetch_add(1, Ordering::SeqCst);
            let signature = reply[PROOF_FIELD]["signature"].as_str().unwrap_or_default();
            if signature != good_client_proof(&server_nonce, nonce) {
                log.wrong_proofs.fetch_add(1, Ordering::SeqCst);
            }
        }
        // 先把请求行收下再回包：原来回完就立刻 drop，客户端若晚一点写请求，
        // 写会吃 BrokenPipe，或 close 时未读的请求触发 RST 把已写的 reply
        // 一起抹掉，read_line 返回 Err → 误报 PossiblyExecuted。这里不该
        // 改变生产 at-most-once 语义：EOF / 断连仍然照实报 PossiblyExecuted。
        let mut line = String::new();
        reader.read_line(&mut line).expect("读请求");
        log.requests.fetch_add(1, Ordering::SeqCst);
        assert!(
            line.contains(&format!("\"method\":\"{}\"", script.method)),
            "读到的是：{line}"
        );
        match script.reply {
            Some(reply) => {
                stream.write_all(reply.as_bytes()).expect("回包");
                stream.flush().expect("冲刷");
                // 保持连接直到客户端关闭；若客户端重发请求，记一笔供断言。
                let mut again = String::new();
                if reader.read_line(&mut again).unwrap_or(0) > 0 {
                    log.retransmits.fetch_add(1, Ordering::SeqCst);
                }
            }
            // 读完请求就断连：写已落地但回包前失联，交给生产客户端报 PossiblyExecuted。
            None => {}
        }
        break;
    });
    (port, seen)
}

fn good_proof(client_nonce: &str, server_nonce: &str) -> String {
    hmac_hex(
        KEY.as_bytes(),
        &server_proof_message(client_nonce, server_nonce),
    )
    .expect("HMAC")
}

fn good_client_proof(server_nonce: &str, client_nonce: &str) -> String {
    hmac_hex(
        KEY.as_bytes(),
        &client_proof_message(server_nonce, client_nonce),
    )
    .expect("HMAC")
}

/// 唯一的客户端握手助手：走生产 `Client::connect`，连上即由生产握手发挑战，
/// 只在「服务端在挑战证明前关闭了连接」/ 瞬时 IO 上重连，直到拿到 proof、
/// 拿到明确拒绝（含 Rpc/locked）或到达墙钟上限。
///
/// 并行全量下测试主线程可能被调度延迟，服务端 accept 侧的短读超时会抢先关
/// 连接，一次定生死就会误报 `Auth` / `Io`。这里只让「握手建立」这一步确定：
/// 验过 HMAC 才回证明（key 从不上线）、锁屏 `Rpc{kind:locked,code:-32003}`、坏证明 `Auth` 的
/// 顺序与断言一字不改；认证超时本身由 mod_tests 单独验证，生产超时也不放宽。
fn connect_until_proof(port: u16, key: &str) -> Result<Client, ClientError> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match Client::connect(port, key) {
            Err(ClientError::Auth(why))
                if why == "服务端在挑战证明前关闭了连接"
                    || why == "服务端没有回 HMAC-SHA256 证明" => {}
            Err(ClientError::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) => {}
            // 明确结果（Ok / 坏证明 Auth / 锁屏 Rpc / NotRunning）原样交回断言。
            other => return other,
        }
        assert!(Instant::now() < deadline, "短超时内始终连不上（port={port}）");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_three_frames_come_in_proof_then_key_order() {
    let (port, seen) = fake_server(Script::good(
        "describe",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n",
    ));
    let mut client = connect_until_proof(port, KEY).expect("连接");
    assert_eq!(client.call("describe", &json!({})).expect("结果"), json!({"ok": true}));
    assert_eq!(count(&seen.challenges), 1, "挑战帧");
    assert_eq!(count(&seen.nonce_len), 64, "nonce 长度");
    assert_eq!(count(&seen.key_frames), 0, "key 从不过线");
    assert_eq!(count(&seen.proofs), 1, "客户端证明帧");
    assert_eq!(count(&seen.wrong_proofs), 0, "证明必须按两个 nonce 签");
    assert_eq!(count(&seen.requests), 1, "请求行");
    assert_eq!(count(&seen.retransmits), 0, "绝不重发");
}

fn a_wrong_proof_never_reveals_the_key() {
    let (port, seen) = fake_server(Script::bad_proof());
    assert!(matches!(connect_until_proof(port, KEY), Err(ClientError::Auth(_))));
    assert_eq!(count(&seen.challenges), 1, "挑战帧");
    assert_eq!(count(&seen.key_frames), 0, "坏证明后不得发任何凭证");
    assert_eq!(count(&seen.proofs), 0, "坏证明后不得回证明");
}

#[test]
fn an_rpc_error_keeps_code_message_and_kind_verbatim() {
    a_missing_front_end_is_reported_without_starting_a_pool();
    let (port, seen) = fake_server(Script::good(
        "wait",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32602,\"message\":\"坏参数\",\"kind\":\"invalid_params\"}}\n",
    ));
    let mut client = connect_until_proof(port, KEY).expect("连接");
    match client.call("wait", &json!({})) {
        Err(ClientError::Rpc { code, message, kind }) => {
            assert_eq!(code, -32602);
            assert_eq!(message, "坏参数");
            assert_eq!(kind, "invalid_params");
        }
        other => panic!("错误三元组必须逐字带回来：{other:?}"),
    }
    assert_eq!(count(&seen.requests), 1, "绝不重发");
}

#[test]
fn rpc_kinds_let_a_client_separate_busy_suppressed_and_locked() {
    // 仲裁的 Busy（稍后重试）/ Suppressed（没产生写）与锁屏 / 保险库的
    // Locked（重试无用）走不同的 kind，客户端拿这一位就能分支。
    for (kind, code) in [("busy", -32005), ("suppressed", -32006), ("locked", -32003)] {
        let err = ClientError::Rpc {
            code,
            message: "诊断文本".into(),
            kind: kind.into(),
        };
        assert_eq!(err.rpc_kind(), Some(kind));
        assert!(err.to_string().contains(kind));
    }
    assert_eq!(
        ClientError::NotRunning { host: LOOPBACK_IP.to_string(), port: 1 }.rpc_kind(),
        None
    );
}

#[test]
fn an_unparsable_reply_after_the_write_is_possibly_executed_not_malformed() {
    // 请求行已经写出：半截 / 垃圾回包不能当「协议错」重发，写可能已落地。
    let (port, seen) = fake_server(Script::good("write", "这不是 JSON\n"));
    let mut client = connect_until_proof(port, KEY).expect("连接");
    assert!(matches!(
        client.call("write", &json!({})),
        Err(ClientError::PossiblyExecuted)
    ));
    assert_eq!(count(&seen.requests), 1, "绝不重发");
}

#[test]
fn an_invalid_envelope_never_becomes_an_empty_success() {
    // JSON 合法但信封不对，一律不能当成功空结果——那会把「没执行」
    // 和「执行了却没回对」混成一个形状。
    for reply in [
        "{\"jsonrpc\":\"1.0\",\"id\":1,\"result\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":999,\"result\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":1}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{},\"error\":{\"code\":-1}}\n",
    ] {
        let (port, seen) = fake_server(Script::good("wait", reply));
        let mut client = connect_until_proof(port, KEY).expect("连接");
        match client.call("wait", &json!({})) {
            Err(ClientError::Malformed(_)) => {}
            other => panic!("坏信封必须报 Malformed，不能当成功：{other:?} / {reply}"),
        }
        assert_eq!(count(&seen.requests), 1, "绝不重发：{reply}");
    }
}

#[test]
fn a_locked_admission_is_reported_as_a_locked_kind_without_revealing_the_key() {
    let (port, seen) = fake_server(Script::locked());
    match connect_until_proof(port, KEY) {
        Err(ClientError::Rpc { kind, code, message }) => {
            assert_eq!(kind, "locked");
            assert_eq!(code, -32003);
            assert!(message.contains("锁定"));
        }
        other => panic!(
            "锁屏拒绝必须是可判定的 Rpc/locked：{}",
            match other {
                Ok(_) => "意外连上了".to_string(),
                Err(err) => err.to_string(),
            }
        ),
    }
    assert_eq!(count(&seen.challenges), 1, "挑战帧");
    assert_eq!(count(&seen.key_frames), 0, "锁屏拒绝后不得发任何凭证");
    assert_eq!(count(&seen.proofs), 0, "锁屏拒绝后不得回证明");
}

#[test]
fn a_lost_connection_after_write_is_reported_as_possibly_executed() {
    a_wrong_proof_never_reveals_the_key();
    let (port, seen) = fake_server(Script::lost_after_write());
    let mut client = connect_until_proof(port, KEY).expect("连接");
    assert!(matches!(
        client.call("write", &json!({})),
        Err(ClientError::PossiblyExecuted)
    ));
    assert_eq!(count(&seen.challenges), 1, "挑战帧");
    assert_eq!(count(&seen.requests), 1, "绝不重发");
}

fn a_missing_front_end_is_reported_without_starting_a_pool() {
    // 占一个临时端口再放掉，拿到一个确定关闭的端口。并行用例若恰好抢走同一
    // 端口就换一个重试：断言仍是「必须报 NotRunning」，不放宽成其它结果。
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("占一个端口");
        let port = listener.local_addr().expect("地址").port();
        drop(listener);
        match connect_until_proof(port, KEY) {
            Err(ClientError::NotRunning { .. }) => return,
            _ => {}
        }
        assert!(Instant::now() < deadline, "始终拿不到一个关闭的端口");
    }
}
