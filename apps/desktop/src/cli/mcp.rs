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
//! - 只有 `wait` 的 `timeout_ms` 在 schema 与实参两侧被压到 8000ms；其余方法
//!   **不设墙钟**——at-most-once 语义下，宿主单方面超时会让回包与执行错位；
//! - 没有 resources / prompts / logging / 推送 / 订阅，capabilities 只有 tools。
//!
//! 前台没起来时启动即失败退出，绝不自建会话池。

use std::io::{BufRead, BufReader, BufWriter, Write};

use serde_json::{json, Value};

use crate::bridge::client::{Client, ClientError};

/// `wait` 的等待上限（毫秒）。**只有 wait 被 clamp**：其它方法不设墙钟，
/// 宿主不因为客户端等不及就判定调用失败（那会破坏 at-most-once 语义）。
const MAX_WAIT_TIMEOUT_MS: u64 = 8_000;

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
            let mut input = method["params_schema"].clone();
            if !input.is_object() {
                return None;
            }
            if name == "wait" {
                cap_wait_timeout(&mut input);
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

/// 把 `wait` 的 `timeout_ms` 上限写进 schema：客户端自己就别填超时的值。
/// 其它方法原样透传，没有墙钟可写。
fn cap_wait_timeout(schema: &mut Value) {
    if let Some(timeout) = schema.get_mut("properties").and_then(|p| p.get_mut("timeout_ms")) {
        timeout["maximum"] = json!(MAX_WAIT_TIMEOUT_MS);
        timeout["description"] = json!(format!(
            "等待上限（毫秒）；只有 wait 被 clamp 到 {MAX_WAIT_TIMEOUT_MS}ms，其它方法不设墙钟"
        ));
    }
}

/// 实参侧再压一次：手写客户端绕过 schema 时也不会把 wait 拖过上限。
fn clamp_wait_arguments(method: &str, arguments: &mut Value) {
    if method != "wait" {
        return;
    }
    let too_long = arguments
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .is_some_and(|ms| ms > MAX_WAIT_TIMEOUT_MS);
    if too_long {
        arguments["timeout_ms"] = json!(MAX_WAIT_TIMEOUT_MS);
    }
}

fn error_content(err: &ClientError) -> Value {
    json!({
        "content": [{"type": "text", "text": err.to_string()}],
        "isError": true,
    })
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
            clamp_wait_arguments(name, &mut arguments);
            match client.call(name, &arguments) {
                Ok(value) => {
                    let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
                    json!({"content": [{"type": "text", "text": text}]})
                }
                Err(err) => error_content(&err),
            }
        }
        _ => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("未知 MCP 方法 {method}"),
                    "kind": "method_not_found",
                },
            }))
        }
    };
    if notification {
        return None;
    }
    Some(json!({"jsonrpc": "2.0", "id": id, "result": reply}))
}

/// 启动即连前台并拉 describe；前台不在就报错退出，不进 stdio 循环。
pub fn run(rest: &[String]) -> i32 {
    if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{}", usage());
        return 0;
    }
    if !rest.is_empty() {
        eprintln!("mcp 不接受参数\n\n{}", usage());
        return 2;
    }
    let mut client = match Client::connect_default() {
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
            if spec.name != "wait" {
                assert_eq!(tool["inputSchema"], described, "{} 的 schema 未逐字透传", spec.name);
            }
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
    fn only_wait_is_capped_and_no_wall_clock_is_installed() {
        assert_eq!(MAX_WAIT_TIMEOUT_MS, 8_000);
        let tools = tools_from_describe(&term_core::contract::describe_value());
        let wait = tools.iter().find(|t| t["name"] == "wait").expect("wait 工具");
        assert_eq!(wait["inputSchema"]["properties"]["timeout_ms"]["maximum"], json!(MAX_WAIT_TIMEOUT_MS));
        let description = wait["inputSchema"]["properties"]["timeout_ms"]["description"]
            .as_str()
            .expect("timeout_ms 的说明");
        assert!(description.contains("只有 wait 被 clamp") && description.contains("不设墙钟"),
            "说明必须按事实写：{description}");
        // 其它方法的 schema 里没有 timeout_ms 上限，也没有任何墙钟字段。
        for tool in tools.iter().filter(|t| t["name"] != "wait") {
            assert!(tool["inputSchema"].get("properties").and_then(|p| p.get("timeout_ms")).and_then(|t| t.get("maximum")).is_none(),
                "{} 不该被写墙钟上限", tool["name"]);
        }
        let mut args = json!({"timeout_ms": 999_999});
        clamp_wait_arguments("wait", &mut args);
        assert_eq!(args["timeout_ms"], json!(MAX_WAIT_TIMEOUT_MS));
        let mut other = json!({"timeout_ms": 999_999});
        clamp_wait_arguments("read", &mut other);
        assert_eq!(other["timeout_ms"], json!(999_999), "只压 wait");
    }

    #[test]
    fn a_rpc_failure_becomes_an_is_error_tool_result() {
        let err = ClientError::Rpc {
            code: -32000,
            message: "等待超时".to_string(),
            kind: "timeout".to_string(),
        };
        let result = error_content(&err);
        assert_eq!(result["isError"], json!(true));
        assert_eq!(result["content"][0]["text"], json!("[timeout:-32000] 等待超时"));
    }
}
