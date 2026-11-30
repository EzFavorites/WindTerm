use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use term_core::session::{AuthMethod, Protocol};

/// 每个测试一个独立目录：不碰真实配置，也不会互相看到对方的库。
static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn tmp_file() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "windterm-persist-{}-{}-{}",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir.join(SESSIONS_FILE)
}

fn sample() -> (Vec<String>, Vec<SessionConfig>) {
    let groups = vec!["Servers".to_string(), "Home".to_string()];
    let mut s = SessionConfig::new(Protocol::Ssh);
    s.name = "prod".to_string();
    s.host = "10.0.0.1".to_string();
    s.port = 2222;
    s.username = "admin".to_string();
    s.auth = AuthMethod::PublicKey;
    s.group = "Servers".to_string();
    s.forwards = vec!["L 8080:db.internal:5432".to_string()];
    (groups, vec![s])
}

#[test]
fn round_trip_save_and_load() {
    let path = tmp_file();
    let (groups, sessions) = sample();
    assert!(load_from(&path).is_none(), "还没保存过就该是 None");
    save_to(&path, &groups, &sessions);
    assert!(path.is_file(), "sessions.db 没被建出来");
    let (g2, s2) = load_from(&path).expect("load 失败");
    assert_eq!(g2, groups);
    assert_eq!(s2.len(), 1);
    assert_eq!(s2[0].name, "prod");
    assert_eq!(s2[0].host, "10.0.0.1");
    assert_eq!(s2[0].port, 2222);
    assert_eq!(s2[0].auth, AuthMethod::PublicKey);
    // 转发规则跟着会话一起活下来。
    assert_eq!(s2[0].forwards, vec!["L 8080:db.internal:5432".to_string()]);
}

#[test]
fn a_missing_store_is_none_not_an_empty_list() {
    let path = tmp_file();
    assert!(load_from(&path).is_none());
    assert!(!path.exists(), "读一次不该把库建出来");
}

#[test]
fn a_corrupt_store_falls_back_instead_of_panicking() {
    let path = tmp_file();
    std::fs::write(&path, "this is not a sqlite file").unwrap();
    assert!(load_from(&path).is_none());
}

#[test]
fn an_empty_store_gets_one_local_shell_so_a_fresh_window_opens_running() {
    let (groups, sessions) = normalize(Vec::new(), Vec::new());
    assert!(groups.is_empty());
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].protocol, Protocol::Shell);
}

#[test]
fn a_group_only_referenced_by_a_session_is_filled_in() {
    let mut s = SessionConfig::new(Protocol::Ssh);
    s.group = "Gone".to_string();
    let (groups, _) = normalize(vec!["Default".to_string()], vec![s]);
    assert_eq!(groups, vec!["Default".to_string(), "Gone".to_string()]);
}

#[test]
fn the_credential_reference_is_kept_across_a_list_save() {
    let path = tmp_file();
    let (groups, sessions) = sample();
    save_to(&path, &groups, &sessions);
    {
        let mut store = term_store::Store::open(&path).unwrap();
        assert!(store.set_vault_entry("prod", Some("prod")).unwrap());
    }
    // 再存一次列表（用户改了个分组名）：引用必须还在。
    save_to(&path, &groups, &sessions);
    let store = term_store::Store::open(&path).unwrap();
    assert_eq!(store.vault_entry("prod").unwrap().as_deref(), Some("prod"));
}

#[test]
fn the_vault_file_is_written_atomically_and_read_back() {
    // 走**生产**写路径（`save_vault` 只认全局 `vault_path()`，重定向不了，
    // 所以调它的路径无关形态）。断言不再绑死某个固定的 `.tmp` 名，而是扫
    // 目录里有没有残留的临时文件——原来那条测试手工模拟了一遍
    // `write` + `rename`，测的是测试自己，不是产品代码。
    let dir = tmp_file();
    let vault = dir.parent().unwrap().join(VAULT_FILE);
    assert!(save_vault_to(&vault, b"sealed"));
    assert!(vault.is_file());
    assert!(tmp_leftovers(vault.parent().unwrap()).is_empty(), "临时文件不该留下");
    assert_eq!(std::fs::read(&vault).unwrap(), b"sealed");

    // 写第二次也不许留下临时文件，且内容是最后一次（rename 没被抢走）。
    assert!(save_vault_to(&vault, b"sealed-again"));
    assert!(tmp_leftovers(vault.parent().unwrap()).is_empty());
    assert_eq!(std::fs::read(&vault).unwrap(), b"sealed-again");

    // Windows 语义：非 Unix 分支必须在**写句柄**上刷盘。旧实现写完再用
    // `File::open`（只读）重新打开 sync_all，FlushFileBuffers 要求
    // GENERIC_WRITE，Windows 上必失败，整条原子写链（含 clean-exit 标记）全红。
    #[cfg(not(unix))]
    {
        let tmp = unique_tmp(&vault);
        assert!(write_tmp_private(&tmp, b"windows-sync"), "写句柄刷盘必须成功");
        assert_eq!(std::fs::read(&tmp).unwrap(), b"windows-sync");
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(unix)]
#[test]
fn the_vault_file_and_its_directory_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let path = tmp_file();
    let parent = path.parent().unwrap();
    // 故意先把目录放开，确认保存路径会把它收紧（不只是新建时才 0700）。
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let vault = parent.join(VAULT_FILE);
    assert!(save_vault_to(&vault, b"sealed"));
    let mode = std::fs::metadata(&vault).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "vault 文件只能属主读写");
    let dir_mode = std::fs::metadata(parent).unwrap().permissions().mode();
    assert_eq!(dir_mode & 0o777, 0o700, "profile 目录只能属主进入");
    assert!(tmp_leftovers(parent).is_empty(), "临时文件不该留下");
}

#[cfg(unix)]
#[test]
fn a_preexisting_loose_tmp_file_is_tightened_to_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let path = tmp_file();
    let tmp = unique_tmp(&path);
    std::fs::write(&tmp, b"old").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(write_tmp_private(&tmp, b"new"), "显式 chmod 不能失败");
    let mode = std::fs::metadata(&tmp).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "预置的宽松临时文件也必须收紧到 0600");
    assert_eq!(std::fs::read(&tmp).unwrap(), b"new");
}

#[cfg(unix)]
#[test]
fn a_symlink_tmp_file_is_refused_instead_of_followed() {
    let path = tmp_file();
    let tmp = unique_tmp(&path);
    let victim = path.with_file_name("victim.txt");
    std::fs::write(&victim, b"keep").unwrap();
    std::os::unix::fs::symlink(&victim, &tmp).unwrap();
    assert!(!write_tmp_private(&tmp, b"overwrite"));
    assert_eq!(
        std::fs::read(&victim).unwrap(),
        b"keep",
        "不得穿透符号链接写别处"
    );
}

/// 命名规则本身的钉子：同一进程里连着两次取临时名，必须**不同**且**同目录**。
/// 下面那条并发用例是概率性的（固定名偶尔也能碰巧跑绿），这条是确定性的——
/// 把 `unique_tmp` 退回固定名，或删掉 `TMP_SEQ`，它立刻红。
#[test]
fn unique_tmp_differs_for_two_writers_in_one_process() {
    let path = tmp_file();
    let a = unique_tmp(&path);
    let b = unique_tmp(&path);
    assert_ne!(a, b, "两个写者不能抢同一个临时文件");
    assert_eq!(a.parent(), path.parent(), "必须与目标同目录，rename 才原子");
    assert!(a.file_name().unwrap().to_string_lossy().contains(".tmp-"));
    assert!(b.file_name().unwrap().to_string_lossy().contains(".tmp-"));
}

/// 共享 profile 目录下的**并发写**：两个线程对同一路径写不同内容，
/// 最终文件必须是其中一份完整可解析的内容，目录里不许有 tmp 残留。
///
/// 这是「固定 .tmp 名 → 唯一名」这条口径唯一真正被测试覆盖的地方：
/// 固定名时 A 的 rename 会改名掉 B 刚写的临时文件，于是最终文件可能是
/// 半截的、或干脆是另一份内容；唯一名让两次 rename 互不相干。
#[test]
fn deleting_the_plaintext_history_is_idempotent() {
    let dir = tmp_file();
    let path = dir.parent().unwrap().join(COMMAND_HISTORY_FILE);
    // 文件不存在也算成功（迁移可能重复触发）。
    assert!(delete_history_file_at(&path));
    std::fs::write(&path, b"[]").unwrap();
    assert!(path.is_file());
    assert!(delete_history_file_at(&path));
    assert!(!path.is_file());
}

#[test]
fn two_writers_to_one_history_file_leave_one_complete_file() {
    let dir = tmp_file();
    let path = dir.parent().unwrap().join(COMMAND_HISTORY_FILE);
    let mut alpha = term_core::command_history::CommandHistory::new(100, 0);
    alpha.push("alpha", 1);
    let mut beta = term_core::command_history::CommandHistory::new(100, 0);
    beta.push("beta", 2);
    let json_alpha = alpha.to_json();
    let json_beta = beta.to_json();
    let (path_a, path_b) = (path.clone(), path.clone());
    let a = std::thread::spawn(move || write_atomic(&path_a, json_alpha.as_bytes()));
    let b = std::thread::spawn(move || write_atomic(&path_b, json_beta.as_bytes()));
    a.join().unwrap();
    b.join().unwrap();

    let back = load_command_history_from(&path).expect("并发写之后文件必须完整可解析");
    let recent = back.recent(10);
    assert!(
        recent == vec!["alpha"] || recent == vec!["beta"],
        "最终文件必须是两份之一，不能是拼坏的混合体：{recent:?}"
    );
    assert!(
        tmp_leftovers(path.parent().unwrap()).is_empty(),
        "并发写不许留下临时文件"
    );
}

#[test]
fn command_history_round_trips_through_a_file() {
    let path = tmp_file().with_file_name(COMMAND_HISTORY_FILE);
    let mut h = term_core::command_history::CommandHistory::new(100, 0);
    h.push("ls", 1);
    h.push("pwd", 2);
    assert!(save_command_history_to(&path, &h));
    let back = load_command_history_from(&path).expect("应可读回");
    assert_eq!(back.recent(10), vec!["pwd", "ls"]);
}

fn backups_of(path: &Path) -> Vec<PathBuf> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let prefix = format!("{name}.bad-");
    std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
        })
        .collect()
}

fn diagnostics_contain(needle: &str) -> bool {
    DIAGNOSTICS
        .lock()
        .unwrap()
        .iter()
        .any(|m| m.contains(needle))
}

#[test]
fn a_broken_command_history_is_backed_up_and_reported() {
    let path = tmp_file().with_file_name(COMMAND_HISTORY_FILE);
    std::fs::write(&path, "not json").unwrap();
    assert!(load_command_history_from(&path).is_none());
    let backups = backups_of(&path);
    assert_eq!(backups.len(), 1, "坏文件必须原样留一份");
    assert_eq!(std::fs::read(&backups[0]).unwrap(), b"not json");
    assert!(
        diagnostics_contain(&path.display().to_string()),
        "坏文件必须显式报错（启动横幅），不能静默清零"
    );
    // 再读一次不重复备份：同一份坏内容只留一份。
    assert!(load_command_history_from(&path).is_none());
    assert_eq!(backups_of(&path).len(), 1);
}

#[test]
fn saving_over_a_bad_command_history_keeps_a_copy() {
    let path = tmp_file().with_file_name(COMMAND_HISTORY_FILE);
    std::fs::write(&path, "{broken").unwrap();
    let mut h = term_core::command_history::CommandHistory::new(100, 0);
    h.push("ls", 1);
    // 这次运行没走过 load，写口自己也必须先保全。
    assert!(save_command_history_to(&path, &h));
    assert_eq!(load_command_history_from(&path).unwrap().recent(10), vec!["ls"]);
    let backups = backups_of(&path);
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(&backups[0]).unwrap(), b"{broken");
}

#[test]
fn a_corrupt_sessions_db_is_backed_up_and_reported() {
    let path = tmp_file();
    std::fs::write(&path, "this is not a sqlite file").unwrap();
    assert!(load_from(&path).is_none());
    let backups = backups_of(&path);
    assert_eq!(backups.len(), 1, "必须与『文件不存在』分开：坏库要留副本");
    assert_eq!(std::fs::read(&backups[0]).unwrap(), b"this is not a sqlite file");
    assert!(diagnostics_contain(&path.display().to_string()));
}

#[test]
fn a_stale_session_baseline_refuses_to_overwrite() {
    let path = tmp_file();
    let (groups, sessions) = sample();
    save_to(&path, &groups, &sessions);
    let baseline = loaded_revision(&path).expect("保存后要记下基线");

    // 另一个连接（模拟另一个进程）先写了一条会话。
    let mut other = term_store::Store::open(&path).unwrap();
    let rev = other.revision().unwrap();
    let mut changed = sessions.clone();
    changed[0].name = "other".to_string();
    other.save_checked(&groups, &changed, Some(rev)).unwrap();

    assert_eq!(
        save_to_checked(&path, &groups, &sessions, Some(baseline)),
        Err(SessionSaveError::Conflict {
            found: rev + 1,
            expected: baseline,
        })
    );
    let back = load_from(&path).unwrap();
    assert_eq!(back.1[0].name, "other", "冲突写不许覆盖别人的改动");

    // 刷新基线后正常写。
    assert!(save_to_checked(&path, &groups, &sessions, Some(rev + 1)).is_ok());
}

#[test]
fn a_best_effort_conflict_check_refuses_an_overwritten_baseline() {
    let path = tmp_file().with_file_name("prefs.json");
    let first = write_atomic_if_unchanged(&path, None, b"{\"language\":\"en\"}").unwrap();
    assert_eq!(Some(first), file_fingerprint(&path), "指纹必须对应刚写下的字节");

    // 基线吻合：正常推进。
    let second =
        write_atomic_if_unchanged(&path, Some(first), b"{\"language\":\"zh-CN\"}").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"language\":\"zh-CN\"}");
    assert_ne!(second, first);

    // 基线过期（别人已经写进新内容）：拒写，且原文件内容一字不动。
    assert_eq!(
        write_atomic_if_unchanged(&path, Some(first), b"{\"font_size\":20.0}"),
        Err(AtomicWriteError::Conflict)
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"language\":\"zh-CN\"}");
    assert!(tmp_leftovers(path.parent().unwrap()).is_empty(), "拒写不许留下临时文件");

    // 文件被删掉也算基线过期（`Some` 期望的是那份内容，不是「不存在」）。
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        write_atomic_if_unchanged(&path, Some(second), b"{}"),
        Err(AtomicWriteError::Conflict)
    );
    assert!(!path.exists());
}
