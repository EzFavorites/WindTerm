//! `bridge/client.rs` 的薄客户端回归：三帧握手顺序、错误三元组透传、
//! at-most-once 与锁屏拒绝帧。
//!
//! 单独成文件（由 `client.rs` 的 `#[cfg(test)] #[path = "client_tests.rs"]` 引入），
//! 与 `mod_tests.rs` / `surface_tests.rs` 同一条理由：夹具与断言占的篇幅不该顶爆
//! 单文件上限，而 `#[path]` 引入的纯测试模块不会污染门禁对生产代码的扫描。

use super::*;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// 临时服务端：只跑三帧握手，然后按脚本回一条协议行。返回客户端连接到的端口。
fn fake_server(
    proof: impl Fn(&str) -> String + Send + 'static,
    reply: &'static str,
) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
    let port = listener.local_addr().expect("地址").port();
    std::thread::spawn(move || loop {
        let (mut stream, _) = listener.accept().expect("accept");
        // 短超时只套在「等挑战」这一步：主线程被调度延迟时这一条连接作废，
        // 回到 accept 等确定性助手重连，而不是 panic 把连接关掉。
        stream.set_read_timeout(Some(Duration::from_millis(200))).expect("超时");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let challenge = match read_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            _ => continue,
        };
        // 握手之后给足调度余量：并行全量下主线程可能在 connect 返回后才
        // 被调度到写请求行，5s 短超时会再把这条连接作废。
        stream.set_read_timeout(Some(Duration::from_secs(15))).expect("超时");
        let nonce = challenge[CHALLENGE_FIELD]["nonce"].as_str().expect("nonce");
        write_frame(&mut stream, &json!({PROOF_FIELD: {"alg":"hmac-sha256","signature":proof(nonce)}}))
            .expect("回证明");
        // 假服务端不需要验证客户端 key，但要读完这一帧才能继续回协议行。
        let _ = read_frame(&mut reader).expect("读 key 帧");
        // 先把请求行收下再回包：原来回完就立刻 drop，客户端若晚一点写请求，
        // 写会吃 BrokenPipe，或 close 时未读的请求触发 RST 把已写的 reply
        // 一起抹掉，read_line 返回 Err → 误报 PossiblyExecuted。这里不该
        // 改变生产 at-most-once 语义：EOF / 断连仍然照实报 PossiblyExecuted。
        let mut line = String::new();
        reader.read_line(&mut line).expect("读请求");
        assert!(line.contains("\"method\":\"wait\""), "读到的是：{line}");
        stream.write_all(reply.as_bytes()).expect("回包");
        stream.flush().expect("冲刷");
        // 等客户端读完回包并关连接再退，避免尾部 RST 抢占回包。
        let mut again = String::new();
        let _ = reader.read_line(&mut again);
        break;
    });
    port
}

fn good_proof(nonce: &str) -> String {
    hmac_hex(KEY.as_bytes(), &proof_message(nonce)).expect("HMAC")
}

/// 照 `mod_tests::admit_until_proof` 的确定性握手助手：挑战帧先序列化好，
/// 连上立刻发；拿不到 proof 就重连重试，直到墙钟上限。并行全量下测试主线程
/// 可能被调度延迟，服务端 accept 侧的 200/300ms 短读超时会抢先关连接，
/// 一次定生死就会误报 `Auth("服务端在挑战证明前关闭了连接")`。这里只让
/// 「握手建立」这一步确定：验过 HMAC 才发 key 的顺序与断言一字不改，
/// 生产超时也不放宽（认证超时本身由 mod_tests 单独验证）。
fn connect_after_proof(port: u16, key: &str) -> Client {
    let nonce = control::random_hex().expect("nonce");
    let challenge = json!({CHALLENGE_FIELD: {"nonce": &nonce}});
    let expected = hmac_hex(key.as_bytes(), &proof_message(&nonce)).expect("HMAC");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let mut writer = TcpStream::connect(("127.0.0.1", port)).expect("连接");
        writer.set_read_timeout(Some(Duration::from_secs(5))).expect("超时");
        // 挑战已预序列化：connect 之后没有任何可能让出 CPU 的工作。
        let sent = write_frame(&mut writer, &challenge);
        let mut reader = BufReader::new(writer.try_clone().expect("clone"));
        let proof = sent.ok().and_then(|_| read_frame(&mut reader).ok().flatten());
        match proof {
            Some(proof) => {
                let signature = proof
                    .get(PROOF_FIELD)
                    .and_then(|field| field.get("signature").or(Some(field)))
                    .and_then(Value::as_str)
                    .expect("服务端回 HMAC-SHA256 证明");
                assert!(constant_time_eq(signature.as_bytes(), expected.as_bytes()),
                    "服务端 HMAC-SHA256 证明不匹配");
                assert!(proof.get(REJECT_FIELD).is_none(), "正常握手不该带拒绝帧");
                // 证明通过之前绝不发 key：这一行不能挪到校验之前。
                write_frame(&mut writer, &json!({KEY_FIELD: {"key": key}})).expect("发 key");
                writer.set_read_timeout(None).expect("解除首包超时");
                return Client { reader, writer, next_id: 0 };
            }
            None => {
                drop(reader);
                drop(writer);
                assert!(Instant::now() < deadline, "短超时内始终拿不到 proof（port={port}）");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// 锁屏用例要验的是生产 `Client::connect` 的拒绝映射本身，不能换成夹具里
/// 重写的握手；因此只对「服务端在挑战证明前关闭了连接」这一竞态重连，
/// 其它结果（含 Rpc/locked）原样交回断言。
fn connect_until_proof(port: u16, key: &str) -> Result<Client, ClientError> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match Client::connect(port, key) {
            Err(ClientError::Auth(why)) if why == "服务端在挑战证明前关闭了连接" => {
                assert!(Instant::now() < deadline, "短超时内始终连不上（port={port}）");
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

#[test]
fn the_three_frames_come_in_proof_then_key_order() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
    let port = listener.local_addr().expect("地址").port();
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen_by_server = Arc::clone(&seen);
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let challenge = read_frame(&mut reader).expect("读挑战").expect("有挑战");
        seen_by_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(challenge[CHALLENGE_FIELD]["nonce"].as_str().unwrap().len(), 64);
        let nonce = challenge[CHALLENGE_FIELD]["nonce"].as_str().unwrap();
        write_frame(&mut stream, &json!({PROOF_FIELD: {"alg":"hmac-sha256","signature":good_proof(nonce)}}))
            .expect("回证明");
        assert_eq!(seen_by_server.load(std::sync::atomic::Ordering::SeqCst), 1,
            "客户端必须等证明到手才发 key");
        let key_frame = read_frame(&mut reader).expect("读 key").expect("有 key");
        assert_eq!(key_frame[KEY_FIELD]["key"].as_str(), Some(KEY));
        seen_by_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        stream.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n").expect("回包");
    });
    let mut client = Client::connect(port, KEY).expect("连接");
    assert_eq!(client.call("describe", &json!({})).expect("结果"), json!({"ok": true}));
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
}

fn a_wrong_proof_never_reveals_the_key() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
    let port = listener.local_addr().expect("地址").port();
    std::thread::spawn(move || loop {
        let (mut stream, _) = listener.accept().expect("accept");
        stream.set_read_timeout(Some(Duration::from_millis(200))).expect("超时");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        match read_frame(&mut reader) {
            Ok(Some(_)) => {}
            _ => continue,
        };
        write_frame(&mut stream, &json!({PROOF_FIELD: {"alg":"hmac-sha256","signature":"00"}}))
            .expect("回一个错的证明");
        let mut line = String::new();
        // 证明没通过，客户端绝不能发 key：这里应该什么也读不到。
        assert_eq!(reader.read_line(&mut line).unwrap_or(0), 0, "错证明后不得发 key：{line}");
        break;
    });
    assert!(matches!(Client::connect(port, KEY), Err(ClientError::Auth(_))));
}

#[test]
fn an_rpc_error_keeps_code_message_and_kind_verbatim() {
a_missing_front_end_is_reported_without_starting_a_pool();
    let port = fake_server(
        good_proof,
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32602,\"message\":\"坏参数\",\"kind\":\"invalid_params\"}}\n",
    );
    let mut client = connect_after_proof(port, KEY);
    match client.call("wait", &json!({})) {
        Err(ClientError::Rpc { code, message, kind }) => {
            assert_eq!(code, -32602);
            assert_eq!(message, "坏参数");
            assert_eq!(kind, "invalid_params");
        }
        other => panic!("错误三元组必须逐字带回来：{other:?}"),
    }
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

/// 临时服务端：跑完握手、记下收到的请求行数、回一条脚本协议行，再看有没有重发。
fn counted_server(reply: &'static str) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
    let port = listener.local_addr().expect("地址").port();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    std::thread::spawn(move || loop {
        let (mut stream, _) = listener.accept().expect("accept");
        // 与 fake_server 同一条确定性边界：超时作废当前连接，重连再来。
        stream.set_read_timeout(Some(Duration::from_millis(300))).expect("超时");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let challenge = match read_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            _ => continue,
        };
        stream.set_read_timeout(Some(Duration::from_secs(5))).expect("超时");
        let nonce = challenge[CHALLENGE_FIELD]["nonce"].as_str().expect("nonce");
        write_frame(&mut stream, &json!({PROOF_FIELD: {"alg":"hmac-sha256","signature":good_proof(nonce)}}))
            .expect("回证明");
        let _ = read_frame(&mut reader).expect("读 key 帧");
        let mut line = String::new();
        reader.read_line(&mut line).expect("读请求");
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        stream.write_all(reply.as_bytes()).expect("回包");
        stream.flush().expect("冲刷");
        let mut again = String::new();
        if reader.read_line(&mut again).unwrap_or(0) > 0 {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        break;
    });
    (port, count)
}

fn count(count: &Arc<std::sync::atomic::AtomicUsize>) -> usize {
    count.load(std::sync::atomic::Ordering::SeqCst)
}

#[test]
fn an_unparsable_reply_after_the_write_is_possibly_executed_not_malformed() {
    // 请求行已经写出：半截 / 垃圾回包不能当「协议错」重发，写可能已落地。
    let (port, seen) = counted_server("这不是 JSON\n");
    let mut client = connect_after_proof(port, KEY);
    assert!(matches!(
        client.call("write", &json!({})),
        Err(ClientError::PossiblyExecuted)
    ));
    assert_eq!(count(&seen), 1, "绝不重发");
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
        let (port, seen) = counted_server(reply);
        let mut client = connect_after_proof(port, KEY);
        match client.call("wait", &json!({})) {
            Err(ClientError::Malformed(_)) => {}
            other => panic!("坏信封必须报 Malformed，不能当成功：{other:?} / {reply}"),
        }
        assert_eq!(count(&seen), 1, "绝不重发：{reply}");
    }
}

#[test]
fn a_locked_admission_is_reported_as_a_locked_kind_without_revealing_the_key() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
    let port = listener.local_addr().expect("地址").port();
    let saw_no_key = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&saw_no_key);
    let server = std::thread::spawn(move || loop {
        let (mut stream, _) = listener.accept().expect("accept");
        stream.set_read_timeout(Some(Duration::from_millis(200))).expect("超时");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        // 等挑战超时就作废这条连接，等生产客户端重连，而不是 panic 关连接。
        let challenge = match read_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            _ => continue,
        };
        let nonce = challenge[CHALLENGE_FIELD]["nonce"].as_str().expect("nonce");
        write_frame(&mut stream, &json!({
            PROOF_FIELD: {"alg":"hmac-sha256","signature":good_proof(nonce)},
            REJECT_FIELD: {"kind":"locked","code":-32003,"message":"屏幕已锁定"}
        })).expect("回带结构化拒绝的证明");
        let mut line = String::new();
        assert_eq!(reader.read_line(&mut line).unwrap_or(0), 0, "锁屏拒绝后不得发 key：{line}");
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        break;
    });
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
    server.join().expect("假服务端收尾");
    assert_eq!(count(&saw_no_key), 1);
}

#[test]
fn a_lost_connection_after_write_is_reported_as_possibly_executed() {
a_wrong_proof_never_reveals_the_key();
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
    let port = listener.local_addr().expect("地址").port();
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen_by_server = Arc::clone(&seen);
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let challenge = read_frame(&mut reader).expect("读挑战").expect("有挑战");
        let nonce = challenge[CHALLENGE_FIELD]["nonce"].as_str().expect("nonce");
        write_frame(&mut stream, &json!({PROOF_FIELD: {"alg":"hmac-sha256","signature":good_proof(nonce)}}))
            .expect("回证明");
        let _ = read_frame(&mut reader).expect("读 key 帧");
        let mut line = String::new();
        reader.read_line(&mut line).expect("读请求");
        assert!(line.contains("\"method\":\"write\""), "读到的是：{line}");
        seen_by_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drop(stream); // 请求写出了，但回包前失联
    });
    let mut client = Client::connect(port, KEY).expect("连接");
    assert!(matches!(
        client.call("write", &json!({})),
        Err(ClientError::PossiblyExecuted)
    ));
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1, "绝不重发");
}

fn a_missing_front_end_is_reported_without_starting_a_pool() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("占一个端口");
    let port = listener.local_addr().expect("地址").port();
    drop(listener);
    assert!(matches!(Client::connect(port, KEY), Err(ClientError::NotRunning { .. })));
}
