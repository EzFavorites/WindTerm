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
//! 3. `auth.proof{"alg":"hmac-sha256","signature":"<hex>","nonce":"<hex>"}` ——
//!    服务端用 HMAC-SHA256 证明它持有同一把 key，并带上自己这一侧的 nonce；
//! 4. 客户端验过证明**之后**回一份 HMAC 证明（服务端 nonce + 客户端 nonce），
//!    服务端验过才进入能力面。**key 本身从不过线**：这条连接上跑的是两份
//!    互相绑定的证明，抓到也重放不了（服务端 nonce 每次连接新生成）。
//!    这三帧没有 `jsonrpc` / `id` 字段，不进 `describe`。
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
    self, client_proof_message, constant_time_eq, hmac_hex, read_frame, server_proof_message,
    write_frame, CHALLENGE_FIELD, Config, LOOPBACK_IP, PROOF_FIELD, REJECT_FIELD,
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

    /// 三帧传输外壳。服务端证明通过前绝不回自己的证明 —— 最后那次写点
    /// 只在 HMAC 校验通过之后才执行到。整条连接上**没有** key 这个字面量。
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
        // 服务端 nonce 是「这份证明属于本次连接」的唯一凭据：没有它，客户端
        // 回出去的证明可以被原样重放到另一次连接上（同一 key、同一 nonce）。
        let server_nonce = proof
            .get(PROOF_FIELD)
            .and_then(|field| field.get("nonce"))
            .and_then(Value::as_str)
            .ok_or_else(|| ClientError::Auth("服务端证明里缺少 nonce".to_string()))?;
        let expected = hmac_hex(
            key.as_bytes(),
            &server_proof_message(&nonce, server_nonce),
        )?;
        if !constant_time_eq(signature.as_bytes(), expected.as_bytes()) {
            return Err(ClientError::Auth("服务端 HMAC-SHA256 证明不匹配".to_string()));
        }
        // 锁屏等准入拒绝与证明同一帧回来。先验证 HMAC 再读它，任何伪造的
        // locked 帧都过不了上面那道签名校验。客户端按 kind 报告，不回证明。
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
        // 证明通过之前绝不发自己的证明：这一行绝对不能挪到上面的校验之前。
        // 回的是 HMAC 而不是 key —— 即使这条链路被完整抓包，也没有凭证可复用。
        let client_signature = hmac_hex(
            key.as_bytes(),
            &client_proof_message(server_nonce, &nonce),
        )?;
        write_frame(
            &mut self.writer,
            &json!({PROOF_FIELD: {"alg": "hmac-sha256", "signature": client_signature}}),
        )?;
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
#[path = "client_tests.rs"]
mod tests;
