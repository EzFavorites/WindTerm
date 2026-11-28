use super::*;

use serde_json::{json, Value};
use term_core::script_caps::{capabilities_from, AppScope, CapRequest};
use term_core::surface_error::ErrorKind;

/// 回显后端：门面放行时它一定成功，所以任何 Err 都来自门本身。
struct EchoSurface;

impl Surface for EchoSurface {
    fn call(&self, method: &str, _params: &Value) -> Result<Value, SurfaceError> {
        Ok(json!({ "method": method, "ok": true }))
    }
}

fn gated(caps: Capabilities) -> CapsGate<EchoSurface> {
    CapsGate::new(EchoSurface, caps)
}

#[test]
fn command_session_open_needs_process_but_plain_open_does_not() {
    let gate = gated(Capabilities::NONE);
    let err = gate
        .call("session_open", &json!({ "command": "ls" }))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Locked);
    assert!(err.message.contains("process"), "{err}");
    assert!(
        gate.call("session_open", &json!({})).is_ok(),
        "不带 command 的会话不是起外部进程"
    );

    let allowed = gated(capabilities_from(&[CapRequest::Process]));
    assert!(allowed.call("session_open", &json!({ "command": "ls" })).is_ok());
}

#[test]
fn log_start_is_limited_to_an_authorized_write_root() {
    let dir = std::fs::canonicalize("/tmp").unwrap_or_else(|_| std::path::PathBuf::from("/tmp"));
    let mut caps = Capabilities::NONE;
    caps.grant(&CapRequest::FsWrite(dir.clone()));
    let gate = gated(caps);
    let params = json!({ "dir": dir.to_string_lossy(), "session": "x" });
    assert!(gate.call("log_start", &params).is_ok(), "写根内允许落日志");
    let err = gate
        .call("log_start", &json!({ "dir": "/etc", "session": "x" }))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Locked);
    assert!(err.message.contains("fs.write"), "{err}");
}

#[test]
fn fs_and_app_verbs_obey_their_own_tiers() {
    let none = gated(Capabilities::NONE);
    assert!(none.call("fs_read", &json!({ "path": "/tmp/a" })).is_err());
    assert!(none.call("fs_write", &json!({ "path": "/tmp/a" })).is_err());
    assert!(none.call("app_state", &json!({})).is_err());

    let caps = capabilities_from(&[
        CapRequest::FsRead(std::path::PathBuf::from("/tmp")),
        CapRequest::App(AppScope::Configure),
    ]);
    let gate = gated(caps);
    assert!(gate.call("fs_read", &json!({ "path": "/tmp/a" })).is_ok());
    assert!(gate.call("fs_write", &json!({ "path": "/tmp/a" })).is_err());
    assert!(gate.call("app_state", &json!({})).is_ok());
    assert!(gate.call("app_configure", &json!({})).is_ok());
}

#[test]
fn terminal_interaction_verbs_pass_through() {
    let gate = gated(Capabilities::NONE);
    for method in ["describe", "session_list", "write", "keys", "read", "screen"] {
        assert!(gate.call(method, &json!({})).is_ok(), "{method} 不该被 caps 门拦住");
    }
}
