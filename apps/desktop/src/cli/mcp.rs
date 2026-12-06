//! `term-desk mcp` —— stdio MCP server，把前台能力面暴露成一组 tools。
//!
//! # 工具从哪来
//!
//! **只有 describe**。启动连上前台控制端点后先发一条 `describe`，把每个方法的
//! `params_schema` 原样变成 MCP tool 的 `inputSchema`，`summary` 变成
//! `description`。一方法一工具；没有任何手写的第二份动词表。
//! `describe` 本身来自 `term_core::surface::METHODS` 的 RPC 投影，所以脚本
//! 专用动词（`fs_*` / `proc_run` / `app_quit` / `window` / `clipboard_*`）
//! **不会**出现在这里——"API 默认全开"不等于放宽可见性。
//!
//! # 调用边界
//!
//! - `session` 一律显式传，不自动绑定当前会话；
//! - `wait` 的 `timeout_ms` 上限由 `term_core::surface` 的 schema（maximum=8000）
//!   与服务端实现共同声明 / 执行：MCP **不静默改写入参**，三前端一个口径；
//!   其余方法**不设墙钟**——at-most-once 语义下，宿主单方面超时会让回包与执行错位；
//! - 工具错误除可读文本外还带 `structuredContent`（kind / code / possiblyExecuted），
//!   客户端按 kind 分支，不 match 中文文案；
//! - 没有 resources / prompts / logging / 推送 / 订阅，capabilities 只有 tools。
//!
//! 前台没起来时启动即失败退出，绝不自建会话池。

use std::io::{BufRead, BufReader, BufWriter, Write};

use serde_json::{json, Value};

use super::args;
use super::launch;
use crate::bridge::client::{Client, ClientError};

/// 与 `cli/api` 同一份端点描述：端口 + key 文件 + 挑战证明，CLI 侧不硬编码
/// 端口，也不再提 socket 路径 / 命名管道。
fn usage() -> String {
    format!(
        "\
term-desk mcp

  stdio MCP server：工具由前台 describe 的 params_schema 生成，一方法一工具。
  连前台窗口的 {}；前台未运行时明确报错退出；不提供推送 / 订阅 / 其它 capability。
  key 文件在 ~/.zterm/control-key.local-<port>，auth.challenge 是传输外壳，
  不是能力面方法。
",
        crate::bridge::endpoint_description()
    )
}

/// 从 describe 的结果生成 MCP tools。纯函数：便于证明「没有第二份清单」。
pub fn tools_from_describe(described: &Value) -> Vec<Value> {
    let Some(methods) = described.get("methods").and_then(Value::as_array) else {
        return Vec::new();
    };
    methods
        .iter()
        .filter_map(|method| {
            let name = method["name"].as_str()?;
            let summary = method["summary"].as_str().unwrap_or(name);
            let input = method["params_schema"].clone();
            if !input.is_object() {
                return None;
            }
            Some(json!({
                "name": name,
                "description": format!(
                    "{summary}\n\n会话参数 session 必须显式传入；本工具不会自动绑定当前会话。"
                ),
                "inputSchema": input,
            }))
        })
        .collect()
}

/// 工具失败同时给两样东西：给人读的原文本，和给客户端分支的机器可读字段。
/// `structuredContent` 是 MCP 的结构化结果；`content` 里再嵌一份 JSON，兼容
/// 只读 `content[].text` 的旧客户端。**至少 PossiblyExecuted 必须可判定**：
/// 请求已经写出，客户端绝不能因为「看起来失败了」就重发。
fn error_content(err: &ClientError) -> Value {
    let text = err.to_string();
    let structured = json!({
        "kind": err.wire_kind(),
        "code": err.rpc_code(),
        "possiblyExecuted": err.possibly_executed(),
        "message": text,
    });
    let embedded = serde_json::to_string(&structured).unwrap_or_else(|_| structured.to_string());
    json!({
        "content": [
            {"type": "text", "text": text},
            {"type": "text", "text": embedded},
        ],
        "structuredContent": structured,
        "isError": true,
    })
}

/// 未知方法：通知没有 id、客户端不期待回包，照 MCP 语义静默丢弃；
/// 真正的调用回一个带 `kind` 的 -32601，让客户端去 `describe` 而不是猜。
fn unknown_method(method: &str, id: Value, notification: bool) -> Option<Value> {
    if notification {
        return None;
    }
    Some(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32601,
            "message": format!("未知 MCP 方法 {method}"),
            "kind": "method_not_found",
        },
    }))
}

/// 处理一条 MCP 消息；`None` = 通知，不回包。
fn handle(client: &mut Client, tools: &[Value], message: &Value) -> Option<Value> {
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    let notification = message.get("id").is_none();
    let method = message["method"].as_str().unwrap_or("");
    let params = message.get("params").cloned().unwrap_or(json!({}));

    let reply = match method {
        "notifications/initialized" | "notifications/cancelled" => {
            if notification {
                return None;
            }
            json!({})
        }
        "initialize" => json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "windterm-control", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools}),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let mut arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            if !arguments.is_object() {
                arguments = json!({});
            }
            // 不再静默 clamp：schema 已声明 maximum，服务端按同一常量封顶。
            match client.call(name, &arguments) {
                Ok(value) => {
                    let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
                    json!({"content": [{"type": "text", "text": text}]})
                }
                Err(err) => error_content(&err),
            }
        }
        _ => return unknown_method(method, id, notification),
    };
    if notification {
        return None;
    }
    Some(json!({"jsonrpc": "2.0", "id": id, "result": reply}))
}

/// 启动即连前台并拉 describe；前台不在就报错退出，不进 stdio 循环。
pub fn run(rest: &[String]) -> i32 {
    let client_args = match args::client_from_args(rest) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("{err}\n\n{}", usage());
            return 2;
        }
    };
    if client_args.command.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{}", usage());
        return 0;
    }
    if !client_args.command.is_empty() {
        eprintln!("mcp 不接受参数\n\n{}", usage());
        return 2;
    }
    let mut client = match launch::connect(&client_args) {
        Ok(client) => client,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let described = match client.call("describe", &json!({})) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("读取前台 describe 失败：{err}");
            return 1;
        }
    };
    let tools = tools_from_describe(&described);

    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut writer = BufWriter::new(stdout.lock());
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return 0,
            Ok(_) => {}
            Err(err) => {
                eprintln!("读 MCP 请求失败：{err}");
                return 1;
            }
        }
        let message: Value = match serde_json::from_str(line.trim()) {
            Ok(value) => value,
            Err(err) => {
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {"code": -32700, "message": err.to_string(), "kind": "parse_error"},
                });
                if write_reply(&mut writer, &reply).is_err() {
                    return 1;
                }
                continue;
            }
        };
        if let Some(reply) = handle(&mut client, &tools, &message) {
            if write_reply(&mut writer, &reply).is_err() {
                return 1;
            }
        }
    }
}

fn write_reply<W: Write>(writer: &mut BufWriter<W>, reply: &Value) -> std::io::Result<()> {
    serde_json::to_writer(&mut *writer, reply).map_err(std::io::Error::other)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::control;
    use std::io::BufRead;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// 假前台：跑完三帧握手，记下 tools/call 真正发出的 timeout_ms，再回成功。
    fn wait_argument_server() -> (u16, Arc<Mutex<Option<Value>>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("临时端口");
        let port = listener.local_addr().expect("地址").port();
        let captured = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&captured);
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let challenge = control::read_frame(&mut reader).expect("读挑战").expect("有挑战");
            let nonce = challenge[control::CHALLENGE_FIELD]["nonce"].as_str().expect("nonce");
            let server_nonce = "c".repeat(64);
            let proof = control::hmac_hex(
                KEY.as_bytes(),
                &control::server_proof_message(nonce, &server_nonce),
            )
            .expect("HMAC");
            control::write_frame(
                &mut stream,
                &json!({control::PROOF_FIELD: {
                    "alg":"hmac-sha256", "signature":proof, "nonce":server_nonce
                }}),
            )
            .expect("回证明");
            let client_proof = control::read_frame(&mut reader).expect("读客户端证明");
            let expected = control::hmac_hex(
                KEY.as_bytes(),
                &control::client_proof_message(&server_nonce, nonce),
            )
            .expect("HMAC");
            assert_eq!(
                client_proof.expect("客户端必须回证明")[control::PROOF_FIELD]["signature"],
                json!(expected),
                "客户端回的是 HMAC 证明，key 不过线"
            );
            let mut line = String::new();
            reader.read_line(&mut line).expect("读请求");
            let request: Value = serde_json::from_str(line.trim()).expect("请求是 JSON");
            *sink.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(request["params"]["timeout_ms"].clone());
            stream
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"text_upto\":\"ok\"}}\n")
                .expect("回包");
            stream.flush().expect("冲刷");
        });
        (port, captured)
    }

    #[test]
    fn mcp_passes_wait_arguments_through_without_silent_clamping() {
        let (port, captured) = wait_argument_server();
        let mut client = Client::connect(port, KEY).expect("连接");
        let tools = tools_from_describe(&term_core::contract::describe_value());
        let reply = handle(
            &mut client,
            &tools,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "wait",
                    "arguments": {"session": "s", "pattern": "p", "timeout_ms": 999_999}
                }
            }),
        )
        .expect("回包");
        assert_eq!(reply["result"]["content"][0]["text"], json!("{\"text_upto\":\"ok\"}"));
        assert_eq!(
            captured.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            Some(json!(999_999)),
            "上限由服务端按 schema 执行，MCP 不改写入参"
        );
    }

    #[test]
    fn tools_come_only_from_describe_and_never_expose_script_only_verbs() {
        let described = term_core::contract::describe_value();
        let tools = tools_from_describe(&described);
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().expect("name"))
            .collect();
        assert_eq!(names, term_core::surface::names(), "工具表必须逐项等于 describe");
        for hidden in [
            "fs_read", "fs_write", "fs_list", "proc_run", "app_quit", "window",
            "clipboard_get", "clipboard_set",
        ] {
            assert!(!names.contains(&hidden), "脚本专用动词不得进 MCP：{hidden}");
        }
        // 每个 inputSchema 都是 describe 原样带来的对象，不是另一份手写清单。
        for (tool, spec) in tools.iter().zip(term_core::surface::rpc_specs()) {
            assert_eq!(tool["inputSchema"]["type"], json!("object"));
            let described: Value = serde_json::from_str(spec.params_schema).expect("合法 schema");
            assert_eq!(tool["inputSchema"], described, "{} 的 schema 未逐字透传", spec.name);
        }
        // write 的 exclusive 与前台派发同源：能力面漏写会让 MCP 客户端看不到它，
        // 或让规则装载期把合法调用判成参数形状不符（P2-5 漂移防线）。
        let write = tools.iter().find(|t| t["name"] == "write").expect("write 工具");
        let exclusive = &write["inputSchema"]["properties"]["exclusive"];
        assert_eq!(exclusive["type"], json!("boolean"));
        assert_eq!(exclusive["default"], json!(false));
        assert!(
            !write["inputSchema"]["required"]
                .as_array()
                .expect("required")
                .iter()
                .any(|v| v == "exclusive"),
            "exclusive 是可选参数，不得进 required"
        );
    }

    #[test]
    fn session_is_an_explicit_argument_not_an_implicit_binding() {
        let tools = tools_from_describe(&term_core::contract::describe_value());
        let wait = tools.iter().find(|t| t["name"] == "wait").expect("wait 工具");
        let required = wait["inputSchema"]["required"].as_array().expect("required");
        assert!(required.iter().any(|v| v == "session"), "session 必须显式传");
        assert!(
            wait["description"]
                .as_str()
                .expect("description")
                .contains("必须显式传入"),
            "工具说明要说清不会自动绑定"
        );
    }

    #[test]
    fn wait_cap_is_declared_by_the_contract_not_a_silent_client_rewrite() {
        let max = term_core::surface::WAIT_TIMEOUT_MAX_MS;
        assert_eq!(max, 8_000);
        let tools = tools_from_describe(&term_core::contract::describe_value());
        let wait = tools.iter().find(|t| t["name"] == "wait").expect("wait 工具");
        assert_eq!(wait["inputSchema"]["properties"]["timeout_ms"]["maximum"], json!(max));
        let description = wait["inputSchema"]["properties"]["timeout_ms"]["description"]
            .as_str()
            .expect("timeout_ms 的说明");
        assert!(description.contains("三前端统一封顶"), "说明按契约写：{description}");
        // 其它方法的 schema 里没有墙钟上限：只有 wait 被封顶。
        for tool in tools.iter().filter(|t| t["name"] != "wait") {
            assert!(tool["inputSchema"].get("properties").and_then(|p| p.get("timeout_ms")).and_then(|t| t.get("maximum")).is_none(),
                "{} 不该被写墙钟上限", tool["name"]);
        }
        // 服务端按同一常量执行（surface_tests 里另有 wait_timeout_ms 的逐值断言）。
        assert_eq!(crate::bridge::surface::wait_timeout_ms(Some(999_999)), max);
    }

    #[test]
    fn an_rpc_failure_is_readable_and_machine_branchable() {
        let err = ClientError::Rpc {
            code: -32000,
            message: "等待超时".to_string(),
            kind: "timeout".to_string(),
        };
        let result = error_content(&err);
        assert_eq!(result["isError"], json!(true));
        assert_eq!(result["content"][0]["text"], json!("[timeout:-32000] 等待超时"));
        assert_eq!(result["structuredContent"]["kind"], json!("timeout"));
        assert_eq!(result["structuredContent"]["code"], json!(-32000));
        assert_eq!(result["structuredContent"]["possiblyExecuted"], json!(false));
        // 旧客户端只读 content[].text 也能拿到同一份结构化 JSON。
        let embedded: Value =
            serde_json::from_str(result["content"][1]["text"].as_str().expect("内嵌 JSON"))
                .expect("合法 JSON");
        assert_eq!(embedded, result["structuredContent"]);
    }

    #[test]
    fn a_possibly_executed_failure_is_machine_readable_and_never_says_retry() {
        let result = error_content(&ClientError::PossiblyExecuted);
        assert_eq!(result["structuredContent"]["kind"], json!("possibly_executed"));
        assert_eq!(result["structuredContent"]["possiblyExecuted"], json!(true));
        assert!(result["structuredContent"]["code"].is_null());
        assert!(result["content"][0]["text"].as_str().expect("文本").contains("不重发"));
    }

    #[test]
    fn unknown_notifications_get_no_reply_but_unknown_calls_get_a_kinded_error() {
        assert!(unknown_method("no/such", Value::Null, true).is_none(), "通知不回包");
        let reply = unknown_method("no/such", json!(7), false).expect("调用要回包");
        assert_eq!(reply["id"], json!(7));
        assert_eq!(reply["error"]["code"], json!(-32601));
        assert_eq!(reply["error"]["kind"], json!("method_not_found"));
    }
}
