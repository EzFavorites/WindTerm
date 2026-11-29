//! 前台控制端点的薄客户端（`cli/api` 与 `cli/mcp` 共用）。
//!
//! 全平台一套：连 `host:port`（默认 `127.0.0.1`，`--api-host` / `--api-port`
//! 可覆盖），先跑传输级三帧挑战证明，再发一行 JSON-RPC，把
//! `{code, message, kind}` 错误还原成可读诊断。**不建会话池、不装配 HostEnv、
//! 不认识会话实现**。前台没起来就明确报错退出，绝不私自拉起进程——那属于
//! CLI 显式 `--launch` 的职责。
//!
//! # 握手时序（传输外壳，不是能力面的 `auth` 方法）
//!
//! 1. 客户端从 `~/.zterm/control-key.local-<port>` 读 key；
//! 2. `auth.challenge{"nonce": "<hex>"}` —— 客户端先发随机数；
//! 3. `auth.proof{"alg":"hmac-sha256","signature":"<hex>"}` —— 服务端用
//!    HMAC-SHA256 证明它持有同一把 key；
//! 4. 客户端验过证明**之后**才发 `auth.key{"key":"<hex>"}`；服务端比对一致
//!    才进入能力面。这三帧没有 `jsonrpc` / `id` 字段，不进 `describe`。
//!
//! # at-most-once
//!
//! 请求行一旦写出，就再也不重发：写失败或等回包时失联，一律报「可能已执行」。
//! 对 `wait` / `session_open` / `write` 这类有副作用的动词，重发会重复执行。

use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;

use serde_json::{json, Value};
use term_core::surface_error::ErrorKind;

use super::control::{
    self, constant_time_eq, hmac_hex, proof_message, read_frame, write_frame, CHALLENGE_FIELD,
    Config, KEY_FIELD, LOOPBACK_IP, PROOF_FIELD, REJECT_FIELD,
};

/// 客户端侧的失败。区分「前台没起」「准入失败」「可能已执行」与「请求失败」：
/// 各自给用户的动作不同。
#[derive(Debug)]
pub enum ClientError {
    NoHome,
    NotRunning { host: String, port: u16 },
    Io(io::Error),
    /// 传输级挑战证明失败（含服务端 HMAC 签名不匹配）。
    Auth(String),
    /// 请求行已写出但对端失联：可能已执行，绝不重发。
    PossiblyExecuted,
    /// 前台如实回上来的失败三元组，一位都不改。
    Rpc {
        code: i32,
        message: String,
        kind: String,
    },
    Malformed(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::NoHome => write!(f, "定位不到家目录，无法读取控制 key 文件"),
            ClientError::NotRunning { host, port } => write!(
                f,
                "前台未运行：{host}:{port} 不可连接（或 key 文件不存在）。\
                  请先启动带 --api-port 的 WindTerm 窗口，或给 api / mcp 加 --launch；\
                  本命令不会自行创建会话池"
            ),
            ClientError::Io(err) => write!(f, "控制端点 IO 失败：{err}"),
            ClientError::Auth(why) => write!(f, "控制端点准入失败：{why}"),
            ClientError::PossiblyExecuted => write!(
                f,
                "请求已写出但对端失联，可能已执行；本客户端不重发"
            ),
            ClientError::Rpc { code, message, kind } => {
                write!(f, "[{kind}:{code}] {message}")
            }
            ClientError::Malformed(why) => write!(f, "控制端点回包不合协议：{why}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl ClientError {
    /// 服务端如实带回的机器可读种类（`ErrorKind::as_str`）。没有 Rpc 错误
    /// 时是 `None`。CLI / MCP 按它分支，绝不 match 中文 `message`。
    pub fn rpc_kind(&self) -> Option<&str> {
        match self {
            ClientError::Rpc { kind, .. } => Some(kind.as_str()),
            _ => None,
        }
    }

    /// 服务端带回的错误码；本端自己判定的失败没有业务码。
    pub fn rpc_code(&self) -> Option<i32> {
        match self {
            ClientError::Rpc { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// 请求行已经写出，动词可能已执行：客户端必须按这个标记拒绝重发。
    pub fn possibly_executed(&self) -> bool {
        matches!(self, ClientError::PossiblyExecuted)
    }

    /// 稳定的机器可读种类。服务端如实回的错误沿用它的 `kind`；本端错误
    /// 用固定标签。CLI / MCP 按这里分支，绝不 match 中文 `message`。
    pub fn wire_kind(&self) -> String {
        match self {
            ClientError::NoHome => "no_home".to_string(),
            ClientError::NotRunning { .. } => "not_running".to_string(),
            ClientError::Io(_) => "io".to_string(),
            ClientError::Auth(_) => "auth".to_string(),
            ClientError::PossiblyExecuted => "possibly_executed".to_string(),
            // Rpc 的 kind 是服务端如实带回的，一个字不改。
            ClientError::Rpc { kind, .. } => kind.clone(),
            ClientError::Malformed(_) => "malformed".to_string(),
        }
    }
}

impl From<std::io::Error> for ClientError {
    fn from(err: std::io::Error) -> Self {
        ClientError::Io(err)
    }
}

pub struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    next_id: u64,
}

impl Client {
    /// 回环连接的便捷入口（测试与默认路径共用）。
    pub fn connect(port: u16, key: &str) -> Result<Self, ClientError> {
        Self::connect_to(LOOPBACK_IP, port, key)
    }

    /// 用调用方给的 host / port / key 连上并跑完挑战证明。
    /// 前台不在（连接被拒 / 没有 key 文件）时**明确**报「前台未运行」。
    pub fn connect_to(host: &str, port: u16, key: &str) -> Result<Self, ClientError> {
        let writer = TcpStream::connect((host, port)).map_err(|err| match err.kind() {
            io::ErrorKind::ConnectionRefused
            | io::ErrorKind::NotFound
            | io::ErrorKind::TimedOut => ClientError::NotRunning {
                host: host.to_string(),
                port,
            },
            _ => ClientError::Io(err),
        })?;
        // 握手与首条回包共用 30 秒上限；握手完成后解除（wait 可能等很久）。
        writer.set_read_timeout(Some(control::FIRST_REQUEST_TIMEOUT))?;
        let mut client = Self {
            reader: BufReader::new(writer.try_clone()?),
            writer,
            next_id: 0,
        };
        client.handshake(key)?;
        Ok(client)
    }

    /// 按解析出的端点连接：key 文件仍按端口命名，host 只决定连哪儿。
    pub fn connect_endpoint(cfg: &Config) -> Result<Self, ClientError> {
        let path = control::key_path(cfg.port).ok_or(ClientError::NoHome)?;
        let key = control::read_key(&path).map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => ClientError::NotRunning {
                host: cfg.host.clone(),
                port: cfg.port,
            },
            _ => ClientError::Io(err),
        })?;
        Self::connect_to(&cfg.host, cfg.port, &key)
    }

    /// 生产默认：回环地址 + `WINDTERM_CONTROL_PORT`（或 47653）。
    pub fn connect_default() -> Result<Self, ClientError> {
        Self::connect_endpoint(&Config::defaulted())
    }

    /// 三帧传输外壳。服务端证明通过前绝不发 key —— 下面的 `auth.key` 写点
    /// 只在 HMAC 校验通过之后才执行到。
    fn handshake(&mut self, key: &str) -> Result<(), ClientError> {
        let nonce = control::random_hex().map_err(ClientError::Io)?;
        write_frame(
            &mut self.writer,
            &json!({CHALLENGE_FIELD: {"nonce": nonce}}),
        )?;
        let proof = read_frame(&mut self.reader)?.ok_or_else(|| {
            ClientError::Auth("服务端在挑战证明前关闭了连接".to_string())
        })?;
        let signature = proof
            .get(PROOF_FIELD)
            .and_then(|field| field.get("signature").or(Some(field)))
            .and_then(Value::as_str)
            .ok_or_else(|| ClientError::Auth("服务端没有回 HMAC-SHA256 证明".to_string()))?;
        let expected = hmac_hex(key.as_bytes(), &proof_message(&nonce))?;
        if !constant_time_eq(signature.as_bytes(), expected.as_bytes()) {
            return Err(ClientError::Auth("服务端 HMAC-SHA256 证明不匹配".to_string()));
        }
        // 锁屏等准入拒绝与证明同一帧回来。先验证 HMAC 再读它，任何伪造的
        // locked 帧都过不了上面那道签名校验。客户端按 kind 报告，不回 key。
        if let Some(reject) = proof.get(REJECT_FIELD) {
            let kind = reject["kind"].as_str().unwrap_or("locked").to_string();
            let code = reject["code"]
                .as_i64()
                .unwrap_or(ErrorKind::Locked.code() as i64) as i32;
            let message = reject["message"]
                .as_str()
                .unwrap_or("前台在锁屏期间拒绝控制面准入")
                .to_string();
            return Err(ClientError::Rpc { code, message, kind });
        }
        // 证明通过之前绝不发 key：这一行绝对不能挪到上面的校验之前。
        write_frame(&mut self.writer, &json!({KEY_FIELD: {"key": key}}))?;
        self.writer.set_read_timeout(None)?;
        Ok(())
    }

    /// 发一条带 id 的请求并等它的回包。能力面没有 `auth` 方法：第一条就是普通方法。
    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, ClientError> {
        self.next_id += 1;
        let request_id = self.next_id;
        let request = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": method,
            "params": params,
        });
        let line = serde_json::to_string(&request)
            .map_err(|err| ClientError::Io(io::Error::other(err)))?;
        // at-most-once：写出之后无论发生什么都不会再写第二遍。
        if self.writer.write_all(line.as_bytes()).is_err()
            || self.writer.write_all(b"\n").is_err()
            || self.writer.flush().is_err()
        {
            return Err(ClientError::PossiblyExecuted);
        }
        let mut reply_line = String::new();
        match self.reader.read_line(&mut reply_line) {
            Ok(0) | Err(_) => return Err(ClientError::PossiblyExecuted),
            Ok(_) => {}
        }
        // 请求已写出：解析失败不能再当「协议错」重发——那正是 at-most-once
        // 的反面。半截回包可能对应一次已经落地的写，和写失败 / EOF 同一类。
        let reply: Value = serde_json::from_str(reply_line.trim())
            .map_err(|_| ClientError::PossiblyExecuted)?;
        // JSON 合法也不等于回包可信：版本、id、result/error 三分量缺一或同时
        // 出现都不能当成功空结果（那会把「没执行」「执行了但没回」混成成功）。
        if reply.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(ClientError::Malformed("回包 jsonrpc 不是 2.0".to_string()));
        }
        if reply.get("id").and_then(Value::as_i64) != Some(request_id as i64) {
            return Err(ClientError::Malformed(format!(
                "回包 id 与请求 id {request_id} 不一致"
            )));
        }
        let has_error = reply.get("error").is_some();
        let has_result = reply.get("result").is_some();
        if has_error == has_result {
            return Err(ClientError::Malformed(
                "回包必须恰有 result / error 之一".to_string(),
            ));
        }
        if has_error {
            let err = &reply["error"];
            return Err(ClientError::Rpc {
                code: err["code"].as_i64().unwrap_or(-32603) as i32,
                message: err["message"].as_str().unwrap_or("").to_string(),
                kind: err["kind"].as_str().unwrap_or("internal").to_string(),
            });
        }
        Ok(reply["result"].clone())
    }
}

// 分开写两个 cfg（等价于 `all(test, unix)`）：4p 按第一个 `#[cfg(test)]`
// 截断生产段，合成一个属性时这一整块测试会被算进生产 panic 预算。
#[cfg(test)]
mod tests {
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
}
