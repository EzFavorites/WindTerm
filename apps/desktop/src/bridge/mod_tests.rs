//! `bridge/mod.rs` 的测试：loopback 绑定 / key 文件权限 / HMAC 挑战 /
//! 行限 / 锁屏门 / 真 TCP 端到端。
//!
//! 单独成文件（与 `surface_tests.rs` / `lock_tests.rs` 同一条理由）：夹具与
//! 断言占的篇幅不该顶爆单文件上限，而 `#[path]` 引入的纯测试模块
//! 不会污染门禁对生产代码的扫描。

use super::*;
use std::io::{BufReader, Cursor, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use term_bridge::error::ErrorKind;

use super::control::{
    client_proof_message, constant_time_eq, hmac_hex, ip_is_loopback, key_path, parse_port,
    random_hex, read_capped_line, read_frame, read_key, serve_bound_with_gate, serve_lines,
    server_proof_message, write_frame, write_key_file, ConnectionGate, LineRead, RequestLine,
    AUTH_TIMEOUT, CHALLENGE_FIELD, DEFAULT_CONTROL_PORT, FIRST_REQUEST_TIMEOUT, KEY_FIELD,
    KEY_FILE_PREFIX, LINE_LIMIT, MAX_CONCURRENT_CONNECTIONS, MAX_NONCE_LEN, PROOF_FIELD,
    REJECT_FIELD,
};

struct NeverLocked;
impl lock::LockProbe for NeverLocked {
    fn locked(&self) -> Option<bool> {
        Some(false)
    }
}

struct AlwaysLocked;
impl lock::LockProbe for AlwaysLocked {
    fn locked(&self) -> Option<bool> {
        Some(true)
    }
}

static SCRATCH_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "zterm-control-{}-{}",
        std::process::id(),
        SCRATCH_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("临时目录");
    dir
}

// ---- 端口与 key 文件 ----

#[test]
fn the_control_port_is_fixed_with_an_env_override() {
    assert_eq!(DEFAULT_CONTROL_PORT, 47_653);
    assert_eq!(parse_port(" 50001 "), Some(50001));
    assert_eq!(parse_port("0"), None, "端口 0 不能当固定端点");
    assert_eq!(parse_port("不是数字"), None);
    let path = key_path(DEFAULT_CONTROL_PORT).expect("能定位本机用户");
    assert!(
        path.file_name().and_then(|s| s.to_str()).unwrap().starts_with(KEY_FILE_PREFIX),
        "key 文件名必须带端口：{path:?}"
    );
    assert!(endpoint_description().contains("47653"));
    assert!(endpoint_description().contains("WINDTERM_CONTROL_PORT"));
}

#[test]
#[cfg(unix)]
fn the_key_file_is_owner_only_and_is_deleted_on_drop() {
    use std::os::unix::fs::PermissionsExt;

    let path = scratch_dir().join(format!("{KEY_FILE_PREFIX}47653"));
    let key = random_hex().expect("随机 key");
    assert_eq!(key.len(), 64, "256-bit = 32 字节 = 64 位 hex");
    assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
    write_key_file(&path, &key).expect("写 key");
    let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "key 文件只有主人可读写");
    assert_eq!(read_key(&path).expect("读回 key"), key);

    let bound = Bound::from_parts(
        TcpListener::bind(("127.0.0.1", 0)).expect("临时 listener"),
        key.clone(),
        path.clone(),
    );
    drop(bound);
    assert!(!path.exists(), "退出时尽力删掉 key 文件");
}

#[test]
fn a_malformed_key_file_is_refused() {
    constant_time_compare_is_length_aware();
    let path = scratch_dir().join(format!("{KEY_FILE_PREFIX}1"));
    std::fs::write(&path, "半截 key").expect("写坏 key");
    assert!(read_key(&path).is_err(), "格式不对的 key 不能拿去认证");
}

fn constant_time_compare_is_length_aware() {
    assert!(constant_time_eq(b"abcd", b"abcd"));
    assert!(!constant_time_eq(b"abcd", b"abce"));
    assert!(!constant_time_eq(b"abcd", b"abc"));
}

// ---- loopback 对端校验 ----

#[test]
fn only_loopback_peers_are_admitted() {
    assert!(ip_is_loopback("127.0.0.1".parse::<IpAddr>().unwrap()));
    assert!(ip_is_loopback("127.42.1.9".parse::<IpAddr>().unwrap()), "127/8 整段都算");
    assert!(ip_is_loopback("::1".parse::<IpAddr>().unwrap()));
    assert!(!ip_is_loopback("10.0.0.1".parse::<IpAddr>().unwrap()));
    assert!(!ip_is_loopback("192.168.1.1".parse::<IpAddr>().unwrap()));
    assert!(!ip_is_loopback("::ffff:10.0.0.1".parse::<IpAddr>().unwrap()));
}

// ---- 行限与超时口径 ----

#[test]
fn an_oversized_line_is_detected_before_it_grows_without_bound() {
    a_normal_line_still_reads_to_the_newline();
    let bytes = vec![b'x'; LINE_LIMIT + 64];
    let mut reader = Cursor::new(bytes);
    let mut line = Vec::new();
    assert_eq!(read_capped_line(&mut reader, &mut line).expect("读"), LineRead::TooLong);
    assert!(line.len() <= LINE_LIMIT, "不能无界累积");
    assert_eq!(FIRST_REQUEST_TIMEOUT, Duration::from_secs(30));
}

fn a_normal_line_still_reads_to_the_newline() {
    let mut reader = Cursor::new(&b"{\"id\":1}\n"[..]);
    let mut line = Vec::new();
    assert_eq!(read_capped_line(&mut reader, &mut line).expect("读"), LineRead::Line);
    assert_eq!(line, b"{\"id\":1}\n");
    line.clear();
    assert_eq!(read_capped_line(&mut reader, &mut line).expect("读"), LineRead::Eof);
}

// ---- 并发上限与短认证超时（P1-1 DoS） ----

#[test]
fn the_auth_timeout_is_short_and_below_the_first_request_timeout() {
    assert_eq!(FIRST_REQUEST_TIMEOUT, Duration::from_secs(30));
    assert!(
        AUTH_TIMEOUT >= Duration::from_secs(1) && AUTH_TIMEOUT <= Duration::from_secs(2),
        "认证超时必须在 1–2s 之间：{AUTH_TIMEOUT:?}"
    );
    assert!(AUTH_TIMEOUT < FIRST_REQUEST_TIMEOUT, "认证超时必须远短于首请求上限");
    assert!(
        (32..=64).contains(&MAX_CONCURRENT_CONNECTIONS),
        "并发上限应落在建议区间：{MAX_CONCURRENT_CONNECTIONS}"
    );
}

#[test]
fn the_connection_gate_refuses_beyond_the_cap_and_recycles_permits() {
    let gate = Arc::new(ConnectionGate::new(2));
    let first = gate.try_acquire().expect("第一格");
    let second = gate.try_acquire().expect("第二格");
    assert!(gate.try_acquire().is_none(), "满额后必须立刻拒绝，不能排队");
    assert_eq!(gate.active(), 2);
    drop(first);
    assert_eq!(gate.active(), 1, "permit drop 必须归还名额");
    let third = gate.try_acquire().expect("归还后应能再拿");
    assert_eq!(gate.active(), 2);
    drop(second);
    drop(third);
    assert_eq!(gate.active(), 0);
}

fn wait_until<F: Fn() -> bool>(condition: F, deadline: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    condition()
}

/// 带自定义并发上限的真 loopback 服务：返回（端口、key、共享闸门）。
fn spawn_limited_server(max: usize) -> (u16, String, Arc<ConnectionGate>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("绑定临时端口");
    let port = listener.local_addr().expect("地址").port();
    let key = random_hex().expect("随机 key");
    let key_path = scratch_dir().join(format!("{KEY_FILE_PREFIX}{port}"));
    write_key_file(&key_path, &key).expect("写 key");
    let bound = Bound::from_parts(listener, key.clone(), key_path);
    let gate = Arc::new(ConnectionGate::new(max));
    let server_gate = Arc::clone(&gate);
    std::thread::spawn(move || {
        let _ = serve_bound_with_gate(
            bound,
            Arc::new(NeverLocked),
            Arc::new(SessionPool::new()),
            term_script::ScriptSessions::new(),
            server_gate,
        );
    });
    (port, key, gate)
}

#[test]
fn an_idle_unauthenticated_connection_closes_after_the_short_auth_timeout() {
    let (port, _key) = spawn_server(Arc::new(NeverLocked));
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接");
    // 客户端超时远小于首请求 30s：服务端若仍用 30s 就会超时报错而非读到 EOF。
    stream.set_read_timeout(Some(Duration::from_secs(10))).expect("超时");
    let start = Instant::now();
    let mut buf = [0u8; 8];
    assert_eq!(stream.read(&mut buf).expect("未认证连接应在短超时后静默关闭"), 0);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "认证阶段必须走短超时：{:?}",
        start.elapsed()
    );
}

#[test]
fn connections_over_the_cap_are_closed_without_occupying_a_worker() {
    let limit = 3; // 小上限，避免开几十条连接拖慢测试
    let (port, key, gate) = spawn_limited_server(limit);
    // 占满名额：用完成挑战证明握手的真实连接，而不是靠未认证连接的 2s 短超时。
    // `admitted()` 只有在服务端发回 proof 之后才返回，而 proof 是在 accept 循环
    // 拿到 permit、spawn 连接线程之后才可能发出的——所以握手本身就是显式同步点：
    // 它返回时这条连接的 permit 必然已经计入 `active()`。认证后的连接不再受
    // 2s 认证超时约束，名额一直持有到我们主动关闭，彻底消除原先用「2s 内
    // 恰好数到 limit」造成的竞态（慢机器上 accept / 主线程被调度延迟时，
    // permit 可能在轮询窗口内被取到又释放，断言读到 0）。
    let held: Vec<TcpStream> = (0..limit).map(|_| admitted(port, &key)).collect();
    assert!(
        wait_until(|| gate.active() == limit, Duration::from_secs(5)),
        "名额应被占满：{}",
        gate.active()
    );

    // 超限连接必须被 accept 循环直接 drop：立刻 EOF，且不增加在册 worker。
    let mut extra = TcpStream::connect(("127.0.0.1", port)).expect("连接");
    extra.set_read_timeout(Some(Duration::from_secs(2))).expect("超时");
    let mut buf = [0u8; 1];
    assert_eq!(extra.read(&mut buf).expect("超限连接应立刻关闭"), 0, "超限连接不能回一个字节");
    assert_eq!(gate.active(), limit, "被拒连接不能占用 worker 名额");

    // 连接关闭后 permit 覆盖的整个生命周期结束，名额应全部归还。
    drop(held);
    assert!(
        wait_until(|| gate.active() == 0, Duration::from_secs(6)),
        "连接结束应归还全部名额，当前 {}",
        gate.active()
    );
}

// ---- 锁屏门（能力面） ----

#[test]
fn a_locked_screen_turns_every_call_into_locked() {
    a_locked_screen_also_refuses_to_open_new_sessions();
    let gate = LockedGate {
        inner: surface::DeskSurface::new(Arc::new(SessionPool::new())),
        probe: Arc::new(AlwaysLocked),
    };
    let err = gate.call("session_list", &json!({})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Locked);
    assert_eq!(err.code, -32003);
}

fn a_locked_screen_also_refuses_to_open_new_sessions() {
    let pool = Arc::new(SessionPool::new());
    let gate = LockedGate {
        inner: surface::DeskSurface::new(Arc::clone(&pool)),
        probe: Arc::new(AlwaysLocked),
    };
    for params in [json!({ "command": "echo hi" }), json!({ "name": "prod" })] {
        let err = gate.call("session_open", &params).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Locked, "session_open({params}) 应被拒");
        assert_eq!(err.code, -32003);
    }
    assert!(pool.list().is_empty(), "锁屏态下不许留下任何会话");
}

// ---- 真 TCP 端到端 ----

/// 起一个真 loopback 服务，返回（端口、key）。服务端与测试共享同一个池。
fn spawn_server(probe: Arc<dyn lock::LockProbe>) -> (u16, String) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("绑定临时端口");
    let port = listener.local_addr().expect("地址").port();
    let key = random_hex().expect("随机 key");
    let key_path = scratch_dir().join(format!("{KEY_FILE_PREFIX}{port}"));
    write_key_file(&key_path, &key).expect("写 key");
    let bound = Bound::from_parts(listener, key.clone(), key_path);
    let pool = Arc::new(SessionPool::new());
    std::thread::spawn(move || {
        let _ = serve_on_with_pool(bound, probe, pool, term_script::ScriptSessions::new());
    });
    (port, key)
}

/// 建连并拿到服务端的 proof；返回（连接, 读端, 客户端 nonce, 服务端 nonce），
/// 此时尚未回证明。两个 nonce 都要留着——客户端证明的签名输入是两者拼接。
///
/// 认证阶段服务端只有 2s 短超时：并行跑几百个用例时，测试主线程可能在
/// `connect()` 之后被调度延迟超过 2s，挑战帧还没写出去服务端就超时关连接了
/// （客户端表现成 BrokenPipe 或读不到 proof）。原来「连上→发挑战→读一次」
/// 的瞬时断言因此会偶发失败。这里把挑战帧预序列化、连上立刻发，并在
/// 「服务端抢先关连接」时重连重试，直到拿到 proof 或到达墙钟上限。认证超时
/// 本身的语义由 an_idle_unauthenticated_connection_closes_after_the_short_auth_timeout
/// 单独验证；这里只是让「握手建立」这一步变得确定，不放宽任何断言。
fn admit_until_proof(
    port: u16,
    key: &str,
) -> (TcpStream, BufReader<TcpStream>, String, String) {
    let nonce = random_hex().expect("nonce");
    let challenge = json!({CHALLENGE_FIELD: {"nonce": &nonce}});
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接");
        stream.set_read_timeout(Some(Duration::from_secs(5))).expect("超时");
        // 先发挑战、再读 proof：保留「验过服务端证明才回自己的证明」的安全语义。
        let sent = write_frame(&mut stream, &challenge);
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let proof = sent.ok().and_then(|_| read_frame(&mut reader).ok().flatten());
        match proof {
            Some(proof) => {
                assert_eq!(proof[PROOF_FIELD]["alg"], json!("hmac-sha256"));
                // 服务端 nonce 每次连接新生成：客户端那份证明只对本次连接有效。
                let server_nonce = proof[PROOF_FIELD]["nonce"]
                    .as_str()
                    .expect("服务端证明必须带自己的 nonce")
                    .to_string();
                let expected = hmac_hex(
                    key.as_bytes(),
                    &server_proof_message(&nonce, &server_nonce),
                )
                .expect("HMAC");
                assert_eq!(
                    proof[PROOF_FIELD]["signature"], json!(expected),
                    "服务端必须证明持有 key"
                );
                return (stream, reader, nonce.clone(), server_nonce);
            }
            None => {
                // 服务端在短认证超时里抢先关了连接：重连重试，而不是一次定生死。
                drop(reader);
                drop(stream);
                assert!(Instant::now() < deadline, "认证短超时内始终拿不到 proof（port={port}）");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// 完整跑一遍传输外壳：challenge → 服务端证明 → 客户端证明。返回已准入的连接。
fn admitted(port: u16, key: &str) -> TcpStream {
    let (mut stream, _reader, client_nonce, server_nonce) = admit_until_proof(port, key);
    // 客户端这一侧回的是 HMAC，不是 key：整条连接上没有 key 字面量。
    let signature = hmac_hex(
        key.as_bytes(),
        &client_proof_message(&server_nonce, &client_nonce),
    )
    .expect("HMAC");
    write_frame(&mut stream, &json!({PROOF_FIELD: {"alg": "hmac-sha256", "signature": signature}}))
        .expect("发证明");
    stream
}

fn request(stream: &mut TcpStream, value: &Value) -> Value {
    let line = serde_json::to_string(value).expect("请求序列化");
    stream.write_all(format!("{line}\n").as_bytes()).expect("写请求");
    stream.flush().expect("冲刷");
    // 逐字节读到换行：不在测试夹具里再用一层 BufReader。
    let mut out = Vec::new();
    let mut byte = [0u8; 1];
    while stream.read(&mut byte).expect("读回包") == 1 {
        out.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
    }
    assert!(!out.is_empty(), "服务端没有回包（请求：{value}）");
    let text = String::from_utf8(out).expect("回包是 UTF-8");
    serde_json::from_str::<Value>(&text).unwrap_or_else(|err| panic!("回包不是 JSON：{err} / {text}"))
}

#[test]
fn the_first_request_is_an_ordinary_method_not_an_auth_handshake() {
    a_real_connection_drives_a_session_on_the_gui_pool();
    let (port, key) = spawn_server(Arc::new(NeverLocked));
    let mut stream = admitted(port, &key);
    let reply = request(&mut stream, &json!({"jsonrpc":"2.0","id":1,"method":"session_list"}));
    assert_eq!(reply["id"], json!(1));
    assert_eq!(reply["result"], json!({"sessions": []}), "首条就是普通方法：{reply}");
    assert!(reply.get("error").is_none(), "不该有 auth 这一层");

    let described = request(&mut stream, &json!({"jsonrpc":"2.0","id":2,"method":"describe"}));
    let methods = described["result"]["methods"].as_array().expect("方法清单");
    assert!(methods.iter().all(|m| m["name"].as_str() != Some("auth")),
        "auth 是传输外壳，不是能力面方法");
}

/// 拿错 key 的客户端：服务端证明是真的（它只有服务端那份），但客户端回不出
/// 正确的 HMAC → 静默关，不进能力面。
fn a_wrong_client_proof_is_rejected_before_any_rpc() {
    let (port, key) = spawn_server(Arc::new(NeverLocked));
    let (mut stream, _reader, client_nonce, server_nonce) = admit_until_proof(port, &key);
    let wrong = "f".repeat(64);
    let signature = hmac_hex(
        wrong.as_bytes(),
        &client_proof_message(&server_nonce, &client_nonce),
    )
    .expect("HMAC");
    write_frame(&mut stream, &json!({PROOF_FIELD: {"signature": signature}})).expect("发错证明");
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    assert!(buf.is_empty(), "准入失败必须静默关：{buf:?}");
}

/// 未认证连接塞一个 1 MiB 的 nonce，不该逼服务端为它 HMAC 一兆字节。
/// 上限之外的 nonce 直接静默关，连证明帧都不回。
#[test]
fn an_oversized_nonce_is_rejected_without_a_proof() {
    let (port, _key) = spawn_server(Arc::new(NeverLocked));
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接");
    stream.set_read_timeout(Some(Duration::from_secs(5))).expect("超时");
    write_frame(
        &mut stream,
        &json!({CHALLENGE_FIELD: {"nonce": "x".repeat(MAX_NONCE_LEN + 1)}}),
    )
    .expect("发超长 nonce");
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    assert!(buf.is_empty(), "超长 nonce 必须静默拒绝：{buf:?}");
}

/// 抓到一条连接的客户端证明，原样回放到下一条连接必须无效。
///
/// 这条是「服务端 nonce 每次新生成」的可证伪形式：只要哪天有人把 nonce 改成
/// 常量 / 去掉，重放就会直接准入，而不是等到有人真去利用。
#[test]
fn a_replayed_client_proof_does_not_admit_a_fresh_connection() {
    let (port, key) = spawn_server(Arc::new(NeverLocked));
    let (_stolen_from, _r, client_nonce, server_nonce) = admit_until_proof(port, &key);
    let stolen = hmac_hex(
        key.as_bytes(),
        &client_proof_message(&server_nonce, &client_nonce),
    )
    .expect("HMAC");

    // 第二条连接有自己的服务端 nonce；上一条的证明对它不是合法签名。
    let (mut fresh, _r2, _cn, _sn) = admit_until_proof(port, &key);
    write_frame(&mut fresh, &json!({PROOF_FIELD: {"signature": stolen}})).expect("发重放证明");
    let mut buf = Vec::new();
    let _ = fresh.read_to_end(&mut buf);
    assert!(buf.is_empty(), "重放的证明必须被拒（且静默）：{buf:?}");

    // 服务端没有因为这次拒绝而坏掉：新连接照常准入。
    let mut ok = admitted(port, &key);
    let reply = request(&mut ok, &json!({"jsonrpc":"2.0","id":1,"method":"session_list"}));
    assert_eq!(reply["result"], json!({"sessions": []}));
}

/// 旧 CLI 只会回 `auth.key`：双端回环时仍然放行（key 不经过任何网络接口），
/// 这是刻意的兼容窗口，不是漏掉的分支——删它之前先确认 CLI 已随应用升级。
///
/// 反过来，非回环绑定下这个分支必须拒绝；那条路径没有可注入的对端，只能靠
/// 读代码确认（见 `admit` 的 `loopback_peer` 判定与它上面那段注释）。
fn a_legacy_client_that_sends_the_key_is_still_admitted_on_loopback() {
    let (port, key) = spawn_server(Arc::new(NeverLocked));
    let (mut stream, _reader, _client_nonce, _server_nonce) = admit_until_proof(port, &key);
    write_frame(&mut stream, &json!({KEY_FIELD: {"key": key}})).expect("发 key");
    let reply = request(&mut stream, &json!({"jsonrpc":"2.0","id":1,"method":"session_list"}));
    assert_eq!(reply["result"], json!({"sessions": []}), "回环兼容路径应准入");
}

#[test]
fn a_locked_screen_refuses_admission_with_a_machine_readable_kind() {
    a_wrong_client_proof_is_rejected_before_any_rpc();
    a_legacy_client_that_sends_the_key_is_still_admitted_on_loopback();
    let (port, key) = spawn_server(Arc::new(AlwaysLocked));
    let nonce = random_hex().expect("nonce");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接");
    stream.set_read_timeout(Some(Duration::from_secs(5))).expect("超时");
    write_frame(&mut stream, &json!({CHALLENGE_FIELD: {"nonce": &nonce}})).expect("发挑战");
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let frame = read_frame(&mut reader).expect("读准入帧").expect("锁屏也要回一帧");
    // 拒绝帧同样要能通过客户端的校验：签名覆盖服务端自己这次连接的 nonce。
    let server_nonce = frame[PROOF_FIELD]["nonce"].as_str().expect("服务端 nonce");
    let expected = hmac_hex(key.as_bytes(), &server_proof_message(&nonce, server_nonce))
        .expect("HMAC");
    assert_eq!(frame[PROOF_FIELD]["signature"], json!(expected), "拒绝帧仍带真证明");
    assert_eq!(frame[REJECT_FIELD]["kind"], json!("locked"));
    assert_eq!(frame[REJECT_FIELD]["code"], json!(-32003));
    // 服务端在拒绝之后关连接：不再等 key。
    let mut buf = [0u8; 1];
    assert_eq!(stream.read(&mut buf).unwrap_or(0), 0, "拒绝后应关连接");

    // 真客户端拿到的是 Rpc/locked（可判定），不是模糊的 Auth 文本。
    assert!(matches!(
        client::Client::connect(port, &key),
        Err(client::ClientError::Rpc { kind, code, .. }) if kind == "locked" && code == -32003
    ));
}

#[test]
fn an_oversized_request_gets_a_parse_error_and_closes_the_connection() {
    let (port, key) = spawn_server(Arc::new(NeverLocked));
    let mut fresh = admitted(port, &key);
    let bytes = vec![b'x'; LINE_LIMIT + 16];
    fresh.write_all(&bytes).expect("写超长行");
    fresh.write_all(b"\n").expect("换行");
    fresh.flush().expect("冲刷");
    let mut out = Vec::new();
    let mut byte = [0u8; 1];
    while fresh.read(&mut byte).expect("读回包") == 1 {
        out.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
    }
    let text = String::from_utf8(out).expect("UTF-8");
    let bad: Value = serde_json::from_str(text.trim()).expect("回包是 JSON");
    assert_eq!(bad["error"]["kind"], "parse_error", "超限回解析错误：{text}");
    assert!(bad["id"].is_null());
    let mut rest = Vec::new();
    let _ = fresh.read_to_end(&mut rest);
    assert!(rest.is_empty(), "回完解析错误必须关连接：{rest:?}");
}

// ---- 断连即取消（transport → surface） ----

#[test]
fn a_closed_request_channel_cancels_every_pending_wait() {
    let cancel = term_script::CancelToken::new();
    let (tx, rx) = std::sync::mpsc::channel();
    drop(tx); // 读线程看见 EOF：发送端没了
    let mut writer = Vec::new();
    serve_lines(
        rx,
        &mut writer,
        Arc::new(SessionPool::new()),
        cancel.clone(),
        Arc::new(NeverLocked),
    )
    .expect("工作线程收尾");
    assert!(cancel.is_cancelled(), "EOF 必须请求取消，不能等 wait 的 timeout_ms 到期");
}

struct FailingWriter;
impl Write for FailingWriter {
    fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("对端已断"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("对端已断"))
    }
}

#[test]
fn an_io_error_while_replying_cancels_the_connection() {
    let cancel = term_script::CancelToken::new();
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(RequestLine::Line(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"session_list\"}\n".to_vec()))
        .expect("投递请求");
    drop(tx);
    let mut writer = FailingWriter;
    let result = serve_lines(
        rx,
        &mut writer,
        Arc::new(SessionPool::new()),
        cancel.clone(),
        Arc::new(NeverLocked),
    );
    assert!(result.is_err(), "写出失败必须向上传播，不能伪装成功");
    assert!(cancel.is_cancelled(), "IO 错误同样要取消这条连接的阻塞等待");
}

fn a_real_connection_drives_a_session_on_the_gui_pool() {
    let (port, key) = spawn_server(Arc::new(NeverLocked));
    let mut stream = admitted(port, &key);
    let opened = request(
        &mut stream,
        &json!({"jsonrpc":"2.0","id":2,"method":"session_open",
                "params":{"command":"sh -c 'printf ready'"}}),
    );
    let session = opened["result"]["name"].as_str().expect("会话名");
    let state = request(
        &mut stream,
        &json!({"jsonrpc":"2.0","id":3,"method":"state","params":{"session":session}}),
    );
    assert!(state["result"]["alive"].is_boolean(), "真会话要有状态：{state}");
    let closed = request(
        &mut stream,
        &json!({"jsonrpc":"2.0","id":4,"method":"session_close","params":{"session":session}}),
    );
    assert_eq!(closed["result"]["closed"], json!(true));
}
