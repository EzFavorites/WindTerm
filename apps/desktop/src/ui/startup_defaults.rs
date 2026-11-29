//! 窗口的默认会话列表：纯函数拆分，便于证明「已有会话库时绝不探测」。
//!
//! `TerminalWindow::new` 只在 `persist::load()` 返回 `None` 时走这里：那可能是
//! 首次启动（文件不存在），也可能是库坏了。后者**不是静默回退**——`persist`
//! 在读盘失败时已把坏文件按字节另存、留下诊断上屏（见 `main.rs` 的首帧取数），
//! 这里仍用默认会话把窗口开起来，只是用户看得见报错、找得到副本。
//!
//! 输入里的 `loaded` 是「要么原样交回、要么完全不碰」的那一份用户数据；
//! `detect` / `login` 都是闭包，测试可以传一个会 panic 的闭包来证明读库成功时
//! 一行探测都没执行。真正的宿主读取在 `term_io::host_shells`，这里只把结果
//! 投影成会话配置。

use term_core::session::SessionConfig;
use term_io::host_shells::DetectedShell;

/// 原版会话树里的分组名（`SPEC.md` / `design-spec.md` 的 `Shell sessions`）。
pub(in crate::ui) const SHELL_GROUP: &str = "Shell sessions";

/// 已读到的会话库 + 注入的探测器 → 窗口启动时用的分组与会话。
///
/// `loaded` 有值时**逐字交回**，不追加、不覆盖、不探测（用户数据优先）。
/// 否则按探测顺序造本地 Shell 会话：名字是 shell 显示名，用户名取宿主
/// 登录名，路径写进 `shell_command`；只造 `Shell sessions` 一组——这次启动
/// 没有 SSH 会话，预留空的 `Servers` 组只会在会话树上多出一行空分组。
/// 用户日后真建 SSH 会话时分组会被自动加回，不需要在这里提前占位。
pub(in crate::ui) fn startup_defaults(
    loaded: Option<(Vec<String>, Vec<SessionConfig>)>,
    detect: impl FnOnce() -> Vec<DetectedShell>,
    login: impl FnOnce() -> String,
) -> (Vec<String>, Vec<SessionConfig>) {
    if let Some(found) = loaded {
        return found;
    }
    let login = login();
    let sessions = detect()
        .into_iter()
        .map(|shell| {
            let mut cfg = SessionConfig::new_local_shell(&login);
            cfg.name = shell.name;
            cfg.group = SHELL_GROUP.to_string();
            cfg.shell_command = shell.path;
            cfg
        })
        .collect();
    (vec![SHELL_GROUP.to_string()], sessions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_core::session::Protocol;

    fn detected(name: &str, path: &str) -> DetectedShell {
        DetectedShell {
            name: name.to_string(),
            path: path.to_string(),
        }
    }

    #[test]
    fn a_loaded_library_is_returned_as_is_without_probing() {
        let mut ssh = SessionConfig::new(Protocol::Ssh);
        ssh.name = "prod".to_string();
        let loaded = Some((vec!["My Group".to_string()], vec![ssh.clone()]));
        let got = startup_defaults(
            loaded,
            || panic!("已有会话库时不许探测"),
            || panic!("已有会话库时不许读登录名"),
        );
        assert_eq!(got, (vec!["My Group".to_string()], vec![ssh]));
    }

    #[test]
    fn first_start_builds_one_local_shell_per_detected_shell() {
        let (groups, sessions) = startup_defaults(
            None,
            || vec![detected("zsh", "/bin/zsh"), detected("bash", "/bin/bash")],
            || "alice".to_string(),
        );
        assert_eq!(groups, [SHELL_GROUP]);
        assert_eq!(sessions.len(), 2);
        for (cfg, (name, path)) in sessions
            .iter()
            .zip([("zsh", "/bin/zsh"), ("bash", "/bin/bash")])
        {
            assert_eq!(cfg.protocol, Protocol::Shell);
            assert_eq!(cfg.name, name);
            assert_eq!(cfg.group, SHELL_GROUP);
            assert_eq!(cfg.username, "alice");
            assert_eq!(cfg.shell_command, path);
        }
    }

    #[test]
    fn first_start_does_not_reserve_an_empty_servers_group() {
        // 没有探测到任何 SSH 会话，就不该凭空多出一个空的 `Servers` 分组。
        // 真建 SSH 会话时 sidebar 会按 cfg.group 把分组加回来。
        let (groups, sessions) = startup_defaults(
            None,
            || vec![detected("zsh", "/bin/zsh")],
            || "alice".to_string(),
        );
        assert_eq!(groups, [SHELL_GROUP]);
        assert!(sessions.iter().all(|cfg| cfg.group == SHELL_GROUP));
    }

    #[test]
    fn first_start_rows_have_real_spawn_plans() {
        // 从探测结果到 spawn 计划整条纯函数链钉死：每条默认会话都带着
        // 自己的路径，不能再出现「选了别条却仍起 $SHELL」的假控件。
        let (_, sessions) = startup_defaults(
            None,
            || vec![detected("sh", "/bin/sh"), detected("bash", "/bin/bash")],
            || "alice".to_string(),
        );
        for cfg in &sessions {
            match cfg.spawn_plan().expect("Shell 计划总能构造") {
                term_core::session::SpawnPlan::ShellProgram(path) => {
                    assert_eq!(path, cfg.shell_command);
                }
                _ => panic!("默认会话必须带显式启动路径"),
            }
        }
    }

    #[test]
    fn first_start_never_fabricates_an_ssh_entry() {
        let (_, sessions) = startup_defaults(
            None,
            || vec![detected("sh", "/bin/sh")],
            || "alice".to_string(),
        );
        assert_eq!(sessions.len(), 1);
        assert!(sessions.iter().all(|cfg| cfg.protocol == Protocol::Shell));
        assert!(sessions.iter().all(|cfg| cfg.host.is_empty()));
    }
}
