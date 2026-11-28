//! `DeskSurface` 的能力面翻译层回归：方法形状、错误分档、ADR-0023 的漂移防线。
//!
//! 单独成文件（由 `surface.rs` 的 `#[cfg(test)] #[path = "surface_tests.rs"]` 引入），
//! 与 `lock_tests.rs` 同一条理由：夹具与断言占的篇幅不该顶爆单文件上限，
//! 而且 `#[path]` 引入的纯测试模块不会污染门禁对生产代码的扫描。

use super::*;
// 之后新 shell 走 `new_local_shell`，bin 目标不再需要 `Protocol`；
// 只有这里的断言还按协议造夹具，所以导入落在测试模块里。
use term_core::session::Protocol;
use term_bridge::error::ErrorKind;
use term_script::{HostEnv, ScriptWorkspace};
use term_session::OpenError;

use crate::script_host::PooledSessions;
use crate::session_open::OpenFailure;

use std::time::Duration;

fn surface() -> DeskSurface {
    DeskSurface::new(Arc::new(SessionPool::new()))
}

fn kind(err: &SurfaceError) -> ErrorKind {
    err.kind
}

#[test]
fn wait_is_capped_to_the_schema_maximum_on_every_front_end() {
    // CLI / 裸 RPC / MCP 都走这一处服务端收口：schema 声明 maximum，执行按同一常量。
    let max = term_core::surface::WAIT_TIMEOUT_MAX_MS;
    assert_eq!(max, 8_000);
    assert_eq!(wait_timeout_ms(None), max, "省略时按统一上限执行");
    assert_eq!(wait_timeout_ms(Some(500)), 500, "低于上限按原值");
    assert_eq!(wait_timeout_ms(Some(max)), max);
    assert_eq!(wait_timeout_ms(Some(999_999)), max, "超大值按上限执行，不是失败");
    let spec = term_core::surface::find("wait").expect("wait 在能力面");
    let schema: serde_json::Value =
        serde_json::from_str(spec.params_schema).expect("合法 schema");
    assert_eq!(schema["properties"]["timeout_ms"]["maximum"], serde_json::json!(max));
}

#[derive(Clone, Default)]
struct RecordedWrites(Arc<Mutex<Vec<u8>>>);

impl term_core::channel::TermChannel for RecordedWrites {
    fn drain(&mut self) -> Vec<u8> { Vec::new() }
    fn write(&mut self, bytes: &[u8]) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(bytes);
    }
    fn resize(&mut self, _cols: usize, _rows: usize) {}
    fn poll(&mut self) -> Option<String> { None }
    fn finished(&self) -> bool { false }
    fn close(&mut self) {}
    fn description(&self) -> &str { "surface regression channel" }
}

/// 一条带独立仲裁器与写记录器的会话，用来观察「失效许可是否真的没写」。
fn surface_with_writes() -> (DeskSurface, u64, RecordedWrites, Arc<Mutex<term_core::automation::Arbitrator>>) {
    let pool = Arc::new(SessionPool::new());
    let writes = RecordedWrites::default();
    let id = pool.open_with_channel(
        &SessionConfig::new(Protocol::Shell),
        80,
        24,
        Box::new(writes.clone()),
    );
    let arbiter = Arc::new(Mutex::new(term_core::automation::Arbitrator::new()));
    (
        DeskSurface::with_arbiter(Arc::clone(&pool), Arc::clone(&arbiter)),
        id,
        writes,
        arbiter,
    )
}

#[test]
fn a_grant_invalidated_before_landing_never_writes_and_is_reported_busy() {
    let (surface, id, writes, arbiter) = surface_with_writes();
    let key = arbiter_session(&surface.pool, id);
    let grant = arbiter
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .request(key, "api:write", term_core::automation::Priority::P2Explicit, false)
        .expect("许可应放行");
    // 排队之后、落地之前发生 P0 按键：epoch 前进，旧许可作废。
    arbiter.lock().unwrap_or_else(|e| e.into_inner()).user_key_pressed(key);
    assert!(!arbiter.lock().unwrap_or_else(|e| e.into_inner()).is_valid(key, &grant));

    let name = surface.pool.name(id).expect("会话名");
    let err = surface
        .invoke_granted("write", &json!({ "session": name, "text": "x" }), &grant)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Busy, "失效许可应是可重试的 Busy：{err}");
    assert_eq!(err.code, -32005);
    assert!(err.message.contains("未写入"));
    assert!(
        writes.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty(),
        "TOCTOU：失效许可绝不能把字节写进 PTY"
    );
}

#[test]
fn arbitration_busy_is_a_retryable_kind_not_the_locked_screen() {
    let (surface, id, _writes, arbiter) = surface_with_writes();
    let key = arbiter_session(&surface.pool, id);
    {
        let mut guard = arbiter.lock().unwrap_or_else(|e| e.into_inner());
        guard.set_phase(key, term_core::automation::Phase::Connecting);
        guard.request(key, "auth", term_core::automation::Priority::P1Auth, true).expect("连接期 owner");
    }
    let name = surface.pool.name(id).expect("会话名");
    let err = surface
        .call("write", &json!({ "session": name, "text": "x", "exclusive": true }))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Busy);
    assert_eq!(err.code, -32005);
    assert_ne!(err.kind, ErrorKind::Locked, "稍后重试 ≠ 锁屏 / 保险库未解锁");
}

#[test]
fn cancelling_a_connection_ends_a_pending_wait_before_its_timeout() {
    let pool = Arc::new(SessionPool::new());
    let id = pool.open_exec("sleep 5", 80, 24).expect("一条不输出的会话");
    let name = pool.name(id).expect("会话名");
    let cancel = term_script::CancelToken::new();
    let surface = Arc::new(DeskSurface::with_cancel(
        Arc::clone(&pool),
        ScriptSessions::new(),
        cancel.clone(),
    ));
    let worker = {
        let surface = Arc::clone(&surface);
        let name = name.clone();
        std::thread::spawn(move || {
            surface
                .call("wait", &json!({ "session": name, "pattern": "NEVER", "timeout_ms": 5000 }))
                .unwrap_err()
        })
    };
    std::thread::sleep(Duration::from_millis(80));
    let started = std::time::Instant::now();
    cancel.cancel();
    let err = worker.join().expect("等待线程");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "断连取消必须远早于 5000ms 的 wait 上限：{:?}",
        started.elapsed()
    );
    assert_eq!(err.kind, ErrorKind::Cancelled, "取消不是超时：{err}");
    assert_eq!(err.code, -32004);
    assert!(pool.close(id));
}

#[test]
fn cancelling_a_connection_ends_a_pending_read_before_its_timeout() {
    let pool = Arc::new(SessionPool::new());
    let id = pool.open_exec("sleep 5", 80, 24).expect("一条不输出的会话");
    let name = pool.name(id).expect("会话名");
    let cancel = term_script::CancelToken::new();
    let surface = Arc::new(DeskSurface::with_cancel(
        Arc::clone(&pool),
        ScriptSessions::new(),
        cancel.clone(),
    ));
    let worker = {
        let surface = Arc::clone(&surface);
        let name = name.clone();
        std::thread::spawn(move || {
            surface
                .call("read", &json!({ "session": name, "timeout_ms": 5000 }))
                .unwrap_err()
        })
    };
    std::thread::sleep(Duration::from_millis(80));
    cancel.cancel();
    let err = worker.join().expect("读取线程");
    assert_eq!(err.kind, ErrorKind::Cancelled, "取消的 read 不是超时也不是空串：{err}");
    assert!(pool.close(id));
}

/// stdio 端「断连即取消」的整条链：reader EOF → 传输层钩子 → 真 CancelToken
/// → DeskSurface 的 wait 登记被取消。wait 远早于 5000ms 上限返回 `cancelled`，
/// 且回包仍是纯 JSON 三元组（stdout 不写日志）。
#[test]
fn stdio_eof_cancels_a_real_blocked_wait_long_before_its_timeout() {
    use std::io::{BufReader, Read};
    use std::time::Instant;

    /// 先吐一条 wait 请求，再故意晚 150ms 才 EOF，确保派发线程已经登记并卡住。
    struct DelayedEofReader {
        first: Vec<u8>,
        offset: usize,
        waited: bool,
    }
    impl Read for DelayedEofReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.offset < self.first.len() {
                let n = (self.first.len() - self.offset).min(buf.len());
                buf[..n].copy_from_slice(&self.first[self.offset..self.offset + n]);
                self.offset += n;
                return Ok(n);
            }
            if !self.waited {
                self.waited = true;
                std::thread::sleep(Duration::from_millis(150));
            }
            Ok(0)
        }
    }

    let pool = Arc::new(SessionPool::new());
    let id = pool.open_exec("sleep 5", 80, 24).expect("不输出的会话");
    let name = pool.name(id).expect("会话名");
    let cancel = CancelToken::new();
    let surface = DeskSurface::with_cancel(
        Arc::clone(&pool),
        ScriptSessions::new(),
        cancel.clone(),
    );
    let request = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"wait\",\"params\":{{\"session\":\"{name}\",\"pattern\":\"NEVER\",\"timeout_ms\":5000}}}}\n"
    );
    let reader = BufReader::new(DelayedEofReader {
        first: request.into_bytes(),
        offset: 0,
        waited: false,
    });
    let on_disconnect = {
        let token = cancel.clone();
        move || token.cancel()
    };

    let started = Instant::now();
    let mut out = Vec::new();
    term_bridge::serve_stdio_cancellable(&surface, reader, &mut out, on_disconnect)
        .expect("EOF 后桥接应正常收场");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "断连取消必须远早于 5000ms 的 wait 上限：{:?}",
        started.elapsed()
    );

    let text = String::from_utf8(out).expect("回包是 UTF-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "stdout 只有一行 JSON：{text}");
    let value: Value = serde_json::from_str(lines[0]).expect("合法 JSON");
    assert_eq!(value["id"], 3, "id 必须回显");
    assert_eq!(value["error"]["kind"], "cancelled", "断连是取消而非超时：{value}");
    assert_eq!(value["error"]["code"], -32004);
    assert!(pool.close(id));
}

#[test]
fn describe_lists_the_same_methods_as_the_protocol_table() {
    let value = surface().call("describe", &json!({})).expect("describe");
    let methods: Vec<&str> = value["methods"]
        .as_array()
        .expect("methods 数组")
        .iter()
        .map(|m| m["name"].as_str().expect("name 是字符串"))
        .collect();
    for name in ["session_open", "write", "keys", "wait", "wait_idle", "screen", "state", "facets"] {
        assert!(methods.contains(&name), "describe 里缺 {name}");
    }
}

#[test]
fn an_unknown_method_is_method_not_found_not_an_empty_success() {
    let err = surface().call("session_teleport", &json!({})).unwrap_err();
    assert_eq!(kind(&err), ErrorKind::MethodNotFound);
    assert_eq!(err.code, -32601);
}

#[test]
fn an_empty_pool_lists_no_sessions() {
    let surface = surface();
    let value = surface.call("session_list", &json!({})).expect("session_list");
    assert_eq!(value, json!({ "sessions": [] }));
    // 仲裁 scope 按池隔离：地址会在池释放后被复用，旧实现拿它当 scope，
    // 于是旧池残留的 owner 会压住新池同号会话的写。单调 scope 号不会复用。
    let other = Arc::new(SessionPool::new());
    assert_ne!(arbiter_session(&surface.pool, 1), arbiter_session(&other, 1), "同号会话跨池必须隔离");
    assert_eq!(arbiter_session(&surface.pool, 1), arbiter_session(&surface.pool, 1), "同池同会话必须稳定");
    assert_ne!(arbiter_session(&surface.pool, 1), arbiter_session(&surface.pool, 2), "同池不同会话必须隔离");
}

#[test]
fn a_missing_session_is_not_found_and_names_it() {
    for method in ["state", "screen", "facets", "session_close"] {
        let err = surface().call(method, &json!({ "session": "ghost" })).unwrap_err();
        assert_eq!(kind(&err), ErrorKind::NotFound, "{method} 应报 not_found");
        assert_eq!(err.code, -32002);
        assert!(
            err.message.contains("ghost"),
            "{method} 的文案要点名是哪个名字：{}",
            err.message
        );
    }
}

#[test]
fn missing_or_wrong_params_are_invalid_params() {
    let surface = surface();
    // 缺 session
    assert_eq!(
        kind(&surface.call("write", &json!({ "text": "ls" })).unwrap_err()),
        ErrorKind::InvalidParams
    );
    // 有 session 没 text：**参数形状先于会话存在性**——即便这条会话不存在，
    // 也该先报「缺 text」，客户端改起来才直接。
    assert_eq!(
        kind(&surface.call("write", &json!({ "session": "ghost" })).unwrap_err()),
        ErrorKind::InvalidParams
    );
    // 空名字与数字 id 都不是合法寻址（ADR-0024 决策 4：不留 id 逃生门）
    for bad in [json!(""), json!(0)] {
        assert_eq!(
            kind(
                &surface
                    .call("write", &json!({ "session": bad, "text": "ls" }))
                    .unwrap_err()
            ),
            ErrorKind::InvalidParams,
            "{bad} 不该被当成会话名"
        );
    }
    // 空 pattern：立刻命中任何输出，必须拒
    assert_eq!(
        kind(
            &surface
                .call("wait", &json!({ "session": "ghost", "pattern": "" }))
                .unwrap_err()
        ),
        ErrorKind::InvalidParams
    );
}


// 内置 SSH 注入点与 ADR-0023 动词对账按内聚边界拆到子模块（断言原样搬运）。
// 文件名沿用 `*_tests.rs` 约定：纯测试模块不进 4p 的生产 panic 预算。
#[path = "surface_contract_tests.rs"]
mod contract;
