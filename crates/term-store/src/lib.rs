//! `term-store` — SQLite 会话库。
//!
//! ```text
//! sessions.db
//! ├─ groups    ：分组与顺序
//! ├─ sessions  ：身份列 + 整份 JSON
//! │              └ vault_entry_id ─▶ term-vault 的条目
//! └─ meta      ：schema 版本
//! ```
//!
//! 三条边界：
//! 1. **纯同步、无运行时**。依赖表里没有 tokio、没有 UI、没有 term-runtime。
//! 2. **不认识保险库的内容，只记引用**。密码永远不进这个库；库里只有
//!    `vault_entry_id`（一个字符串）。所以「保险库没解锁」时会话列表照样能读
//!    ——ADR-0017 §未决问题 2 的理由之一。
//! 3. **不猜**：schema 版本对不上就报错，不认识的行宁可失败也不猜着一个默认值写回去。
//!
//! 没有迁移代码：库只认自己这一种格式（用户拍板「不留历史包袱」，旧 JSON 不再读）。
//!
//! 为什么全量重写而不是增量：会话列表最多几百条，一次事务写几百行是毫秒级；
//! 增量要维护「哪些行没了」，而 UI 的编辑模型本来就是「一份完整列表」。
//! 全量写还有个好处——它天然是幂等的，崩在中间事务不会提交。
//!
//! 全量写的代价是「load-modify-save」跨进程会静默回退：两个进程都读到同一份
//! 旧列表，各改一条，后写者把先写者整份盖回去。所以 `meta.revision` 是每次
//! 成功写推进的乐观锁计数：[`Store::save_checked`] 在**同一个事务里**读版本、
//! 比对调用方 load 时记下的基线、写数据与推进版本。版本对不上就报
//! [`SaveCheckedError::Conflict`]，绝不覆盖别人的改动。
//!
//! 落盘用 `synchronous=FULL`：WAL 模式下每次提交都 fsync，断电不会丢最后一个
//! 事务（NORMAL 在断电时可能丢掉已提交的事务）。会话库小，这一步的代价可以
//! 忽略；JSON 文件那一侧的 fsync 在 `term-profile::persist`。

mod error;
mod schema;

pub use error::StoreError;

use std::fmt;

use rusqlite::{Connection, params};
use schema::{DDL, REVISION_KEY, SCHEMA_VERSION, Row_, session_of};
use term_core::session::SessionConfig;

/// [`Store::save_checked`] 的失败原因。单独定义而不是往 `StoreError` 加变体：
/// 冲突是「调用方的基线过期」，不是「库损坏」，上层要给的用户提示也完全不同
/// （「请重做这次修改」 vs 「库读不出来」）。
#[derive(Debug)]
pub enum SaveCheckedError {
    /// 盘上的 revision 已经不是调用方 load 时见到的那一个。
    Conflict { found: u64, expected: u64 },
    /// 磁盘 / SQLite 层面的失败。
    Store(StoreError),
}

// `StoreError` 自带的 io::Error 不能比较，所以这里只把「冲突」做成可比——
// 单测要断言的正是那一种结果；IO 失败用 `matches!` 看类别即可。
impl PartialEq for SaveCheckedError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Conflict { found: a, expected: x },
                Self::Conflict { found: b, expected: y },
            ) => a == b && x == y,
            _ => false,
        }
    }
}

impl Eq for SaveCheckedError {}

impl fmt::Display for SaveCheckedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { found, expected } => write!(
                f,
                "会话库已被其它进程改过（基线 {expected}，盘上 {found}），本次没有保存，请重做这次修改"
            ),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl From<rusqlite::Error> for SaveCheckedError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

/// 这个错误是不是「别人正拿着库」（busy / locked）。
///
/// 与「库坏了」必须分开：库坏了可以另存一份再重写，被别的进程占用时重写只会
/// 失败或抢锁，而且那份字节并没有坏——保全它再覆盖是帮倒忙。
pub fn is_busy(err: &StoreError) -> bool {
    match err {
        StoreError::Sql(rusqlite::Error::SqliteFailure(e, _)) => {
            e.code == rusqlite::ErrorCode::DatabaseBusy
                || e.code == rusqlite::ErrorCode::DatabaseLocked
        }
        _ => false,
    }
}

/// 一次读出的完整会话列表。
///
/// 不派生 `PartialEq`：`SessionConfig` 没有实现它（那边的类型只为序列化服务），
/// 而为了一个测试断言去给核心类型加 trait，是把测试的便利塞进语义层。
/// 要比较就比字段——测试里本来也是这么写的。
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub groups: Vec<String>,
    pub sessions: Vec<SessionConfig>,
}

/// 会话库。`open()` 建表并核对版本；之后的读写都在这个连接上。
pub struct Store {
    conn: Connection,
}

impl Store {
    /// 打开（或新建）一个库文件。目录不存在时**不**替你建——
    /// 建目录是调用方的事，悄悄建到别处比报错更难查。
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        let conn = Connection::open(path).map_err(|e| StoreError::Io {
            path: path.display().to_string(),
            source: std::io::Error::other(e.to_string()),
        })?;
        Self::prepare(conn)
    }

    /// 全内存库：测试用。
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(conn: Connection) -> Result<Self, StoreError> {
        // WAL：读不阻塞写。会话列表的读者（UI）与写者（保存）在同一进程，
        // 但 WAL 也让「另一个进程正在读」不至于把保存卡住。
        // busy_timeout 兜住短暂争用——会话保存失败一次的代价是丢掉用户改动。
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             PRAGMA busy_timeout=2000;",
        )?;
        conn.execute_batch(DDL)?;
        let store = Self { conn };
        store.check_version()?;
        Ok(store)
    }

    fn check_version(&self) -> Result<(), StoreError> {
        let found: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'version'", [], |row| {
                row.get(0)
            })
            .ok();
        match found {
            None => {
                self.conn.execute(
                    "INSERT INTO meta(key, value) VALUES('version', ?1)",
                    params![SCHEMA_VERSION.to_string()],
                )?;
                Ok(())
            }
            Some(v) if v == SCHEMA_VERSION.to_string() => Ok(()),
            Some(v) => Err(StoreError::Schema {
                found: v,
                expected: SCHEMA_VERSION,
            }),
        }?;
        // 版本行与 revision 行一起维护：老库（本版本内早期写出的）缺这一行时
        // 补 0，不把它当成「版本不符」——revision 是乐观锁的计数，不是格式版本。
        if self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![REVISION_KEY],
                |row| row.get::<_, String>(0),
            )
            .is_err()
        {
            self.conn.execute(
                "INSERT INTO meta(key, value) VALUES(?1, '0')",
                params![REVISION_KEY],
            )?;
        }
        Ok(())
    }

    /// 当前 revision。读库时由 `term-profile` 一并带出，作为随后保存的基线。
    pub fn revision(&self) -> Result<u64, StoreError> {
        Ok(revision_of(&self.conn)?)
    }

    /// 读出全部会话与分组。**不需要保险库**：密码不在这个库里。
    pub fn load(&self) -> Result<Snapshot, StoreError> {
        let mut group_stmt = self
            .conn
            .prepare("SELECT name FROM groups ORDER BY position, name")?;
        let groups = group_stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;

        let mut sess_stmt = self.conn.prepare(
            "SELECT name, group_name, protocol, host, port, username, vault_entry_id, position, config
             FROM sessions ORDER BY position, name",
        )?;
        let sessions = sess_stmt
            .query_map([], session_of)?
            .collect::<rusqlite::Result<Vec<SessionConfig>>>()?;

        Ok(Snapshot { groups, sessions })
    }

    /// 用一个完整列表替换库内容（单事务，不带冲突检测）。
    ///
    /// 保留每条的 `vault_entry_id`：那一列不属于「会话列表」，是凭据引用，
    /// 由 `set_vault_entry` 独立维护——保存列表不该把密码引用抹掉。
    ///
    /// 没有基线的调用方（脚本、测试、首次保存）走这里；有基线的 load-modify-save
    /// 必须走 [`Store::save_checked`]，否则第二个进程会静默覆盖第一个。
    pub fn save(&mut self, groups: &[String], sessions: &[SessionConfig]) -> Result<(), StoreError> {
        match self.save_impl(groups, sessions, None) {
            Ok(_) => Ok(()),
            Err(SaveCheckedError::Store(e)) => Err(e),
            // expected = None 时不会做版本比对，这一臂不可达；不 panic 是为了
            // 将来若有人给 save 加默认基线，这里退化成「正常保存」而不是崩窗口。
            Err(SaveCheckedError::Conflict { .. }) => Ok(()),
        }
    }

    /// 带乐观锁的保存：只有盘上 revision 仍等于 `expected` 时才写。
    ///
    /// 返回写完后的新 revision，调用方把它记成下一次的基线。`expected = None`
    /// 等价于普通 `save`（没有可过期的快照）。
    pub fn save_checked(
        &mut self,
        groups: &[String],
        sessions: &[SessionConfig],
        expected: Option<u64>,
    ) -> Result<u64, SaveCheckedError> {
        self.save_impl(groups, sessions, expected)
    }

    fn save_impl(
        &mut self,
        groups: &[String],
        sessions: &[SessionConfig],
        expected: Option<u64>,
    ) -> Result<u64, SaveCheckedError> {
        let tx = self.conn.transaction()?;
        // 版本、凭据引用、数据、推进版本全在**同一个事务**里：此前 kept 在
        // 事务外读，另一个连接正好在两句之间改了引用时就会把新引用抹掉。
        let rev = revision_of(&tx)?;
        if let Some(want) = expected {
            if rev != want {
                return Err(SaveCheckedError::Conflict {
                    found: rev,
                    expected: want,
                });
            }
        }
        let kept = kept_entries(&tx)?;
        tx.execute("DELETE FROM groups", [])?;
        tx.execute("DELETE FROM sessions", [])?;
        for (position, name) in groups.iter().enumerate() {
            tx.execute(
                "INSERT INTO groups(position, name) VALUES(?1, ?2)",
                params![position as i64, name],
            )?;
        }
        // 一条凭据引用只给一条会话：按身份找回后打标记，避免两条同名身份的
        // 会话共用同一个 vault id（那会让「改了其中一条的密码」影响另一条）。
        let mut claimed: Vec<usize> = Vec::new();
        for (position, session) in sessions.iter().enumerate() {
            let mut row = Row_::of(session, position);
            // 先按名字取（最常见）；改名后名字对不上，再按**稳定身份**找回。
            // 身份取 (protocol, host, port, username)：改名只动 name，不动这些。
            let by_name = kept
                .iter()
                .position(|(name, _, _, _, _, _)| name == &session.name);
            let found = by_name.or_else(|| {
                let proto = session.protocol.label().to_string();
                kept.iter().enumerate().find_map(|(at, row)| {
                    if claimed.contains(&at) || row.5.is_none() {
                        return None;
                    }
                    (row.1 == proto
                        && row.2 == session.host
                        && row.3 == i64::from(session.port)
                        && row.4 == session.username)
                        .then_some(at)
                })
            });
            if let Some(at) = found {
                row.vault_entry_id = kept[at].5.clone();
                if !claimed.contains(&at) {
                    claimed.push(at);
                }
            }
            tx.execute(
                "INSERT INTO sessions
                   (name, group_name, protocol, host, port, username, vault_entry_id, position, config)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    row.name,
                    row.group_name,
                    row.protocol,
                    row.host,
                    row.port,
                    row.username,
                    row.vault_entry_id,
                    row.position,
                    row.config,
                ],
            )?;
        }
        let next = rev + 1;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![REVISION_KEY, next.to_string()],
        )?;
        tx.commit()?;
        Ok(next)
    }

    /// 某条会话的密码在哪（`None` = 本机没存，连接时现问）。
    pub fn vault_entry(&self, session: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT vault_entry_id FROM sessions WHERE name = ?1",
                params![session],
                |row| row.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten())
    }

    /// 记下（或清掉）某条会话的凭据引用。
    ///
    /// 会话不存在的返回 `Ok(false)` 而不是报错：调用顺序上「先保存列表、
    /// 再存密码」很常见，缺行不该让保存密码这一步失败。
    pub fn set_vault_entry(&mut self, session: &str, entry: Option<&str>) -> Result<bool, StoreError> {
        let n = self.conn.execute(
            "UPDATE sessions SET vault_entry_id = ?1 WHERE name = ?2",
            params![entry, session],
        )?;
        Ok(n > 0)
    }

    /// 库里有几条会话（诊断用；将来的 API 客户端可以报这个数）。
    pub fn len(&self) -> Result<usize, StoreError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))?;
        Ok(n as usize)
    }

    pub fn is_empty(&self) -> Result<bool, StoreError> {
        Ok(self.len()? == 0)
    }
}

/// 当前 revision。**必须在写事务里调用**：加载时在连接上读一次、写时在事务里
/// 再读一次，两次才可比。数字被手改成非数字时按损坏报 Sql，不静默回 0
/// （否则会把别人的改动当成基线过期，或直接覆盖）。
fn revision_of(conn: &Connection) -> rusqlite::Result<u64> {
    let raw: String = conn.query_row(
        "SELECT value FROM meta WHERE key = ?1",
        params![REVISION_KEY],
        |row| row.get(0),
    )?;
    raw.parse::<u64>().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(e),
        )
    })
}

/// (name, protocol, host, port, username, vault_entry_id)。
/// 前五项构成稳定身份，最后一项是要保留的引用。
fn kept_entries(
    conn: &Connection,
) -> rusqlite::Result<Vec<(String, String, String, i64, String, Option<String>)>> {
    let mut stmt = conn.prepare(
        "SELECT name, protocol, host, port, username, vault_entry_id FROM sessions ORDER BY position",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_core::session::Protocol;

    fn ssh_session(name: &str, group: &str) -> SessionConfig {
        let mut s = SessionConfig::new(Protocol::Ssh);
        s.name = name.to_string();
        s.group = group.to_string();
        s.host = "10.0.0.9".to_string();
        s.port = 2222;
        s.username = "deploy".to_string();
        s.keep_alive = 45;
        s.charset = "GBK".to_string();
        s
    }

    #[test]
    fn a_saved_list_comes_back_with_every_field() {
        let mut store = Store::open_in_memory().unwrap();
        let groups = vec!["Servers".to_string(), "Lab".to_string()];
        let sessions = vec![ssh_session("Prod", "Servers"), ssh_session("Box", "Lab")];
        store.save(&groups, &sessions).unwrap();

        let back = store.load().unwrap();
        assert_eq!(back.groups, groups);
        assert_eq!(back.sessions.len(), 2);
        assert_eq!(back.sessions[0].name, "Prod");
        // 四个「一字段一列最容易写丢」的字段。
        assert_eq!(back.sessions[0].port, 2222);
        assert_eq!(back.sessions[0].keep_alive, 45);
        assert_eq!(back.sessions[0].charset, "GBK");
        assert!(back.sessions[0].builtin_ssh);
        // X/Y/Z Modem 三页签的命令与包长是新增的序列化字段，往返不能丢。
        assert_eq!(back.sessions[0].modem_commands, ["rx", "rb", "rz"]);
        assert_eq!(back.sessions[0].modem_large_packets, [false, true, false]);
    }

    #[test]
    fn saving_twice_replaces_instead_of_appending() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .save(&["Servers".to_string()], &[ssh_session("Prod", "Servers")])
            .unwrap();
        store
            .save(&["Servers".to_string()], &[ssh_session("Prod", "Servers")])
            .unwrap();
        assert_eq!(store.len().unwrap(), 1);
    }

    #[test]
    fn a_removed_session_is_really_gone() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .save(
                &["Servers".to_string()],
                &[ssh_session("Prod", "Servers"), ssh_session("Old", "Servers")],
            )
            .unwrap();
        store
            .save(&["Servers".to_string()], &[ssh_session("Prod", "Servers")])
            .unwrap();
        let back = store.load().unwrap();
        assert_eq!(back.sessions.len(), 1);
        assert_eq!(back.sessions[0].name, "Prod");
    }

    #[test]
    fn the_credential_reference_is_not_part_of_the_session_list() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .save(&["Servers".to_string()], &[ssh_session("Prod", "Servers")])
            .unwrap();
        assert!(store.set_vault_entry("Prod", Some("vault-7")).unwrap());
        // 再存一次列表：引用必须还在（它不属于列表）。
        store
            .save(&["Servers".to_string()], &[ssh_session("Prod", "Servers")])
            .unwrap();
        assert_eq!(store.vault_entry("Prod").unwrap().as_deref(), Some("vault-7"));
        assert!(store.set_vault_entry("Prod", None).unwrap());
        assert_eq!(store.vault_entry("Prod").unwrap(), None);
    }

    /// 改名只是改了显示名，凭据引用必须跟着走。按 name 匹配的旧实现会在
    /// 保存改名后的列表时把引用抹成 NULL——用户下次连接又要输一次密码。
    #[test]
    fn renaming_a_session_keeps_its_credential_reference() {
        let mut store = Store::open_in_memory().unwrap();
        let original = ssh_session("Prod", "Servers");
        store
            .save(&["Servers".to_string()], std::slice::from_ref(&original))
            .unwrap();
        store.set_vault_entry("Prod", Some("vault-7")).unwrap();

        let mut renamed = original;
        renamed.name = "Prod (renamed)".to_string();
        store
            .save(&["Servers".to_string()], &[renamed.clone()])
            .unwrap();
        assert_eq!(
            store.vault_entry("Prod (renamed)").unwrap().as_deref(),
            Some("vault-7")
        );
        assert_eq!(store.vault_entry("Prod").unwrap(), None, "旧名字已不存在");

        // 身份不同（换了主机）的同名会话不能捡到别人的引用。
        let mut other = renamed.clone();
        other.host = "10.0.0.99".to_string();
        other.name = "Prod".to_string();
        store.save(&["Servers".to_string()], &[other]).unwrap();
        assert_eq!(store.vault_entry("Prod").unwrap(), None);
    }

    #[test]
    fn setting_a_reference_for_a_missing_session_is_not_an_error() {
        let mut store = Store::open_in_memory().unwrap();
        assert!(!store.set_vault_entry("nope", Some("x")).unwrap());
    }

    #[test]
    fn the_database_file_holds_no_password_bytes() {
        // 库只存 entry_id。会话配置里就算被人手塞了个密码字段，
        // 也走 `SessionConfig` 的序列化——不认识的键不会被写进去。
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        let mut store = Store::open(&db).unwrap();
        let mut session = serde_json::to_value(ssh_session("Prod", "Servers")).unwrap();
        session["password"] = serde_json::Value::String("hunter2".to_string());
        // 直接按 JSON 写行是绕过 `Schema::of` 的唯一办法——正是为了证明
        // 「即使有人这么干，库里也只有结构与 entry_id，没有明文密码列」。
        let back: SessionConfig = serde_json::from_value(session).unwrap();
        store
            .save(&["Servers".to_string()], &[back])
            .unwrap();
        store.set_vault_entry("Prod", Some("vault-1")).unwrap();
        for name in ["sessions.db", "sessions.db-wal"] {
            let path = dir.path().join(name);
            if let Ok(bytes) = std::fs::read(&path) {
                let text = String::from_utf8_lossy(&bytes);
                assert!(!text.contains("hunter2"), "明文密码进了 {name}");
            }
        }
    }

    // ── 跨进程 load-modify-save 的乐观锁 ──

    #[test]
    fn revision_starts_at_zero_and_advances_on_every_save() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        let mut store = Store::open(&db).unwrap();
        assert_eq!(store.revision().unwrap(), 0, "新库基线是 0");
        let groups = ["Servers".to_string()];
        let sessions = [ssh_session("Prod", "Servers")];
        assert_eq!(store.save_checked(&groups, &sessions, Some(0)).unwrap(), 1);
        assert_eq!(store.revision().unwrap(), 1);
        assert_eq!(store.save_checked(&groups, &sessions, Some(1)).unwrap(), 2);
        assert_eq!(store.revision().unwrap(), 2);
    }

    #[test]
    fn a_stale_revision_is_refused_without_touching_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        let groups = ["Servers".to_string()];
        let original = [ssh_session("Prod", "Servers")];
        let mut first = Store::open(&db).unwrap();
        let baseline = first.revision().unwrap();
        first.save_checked(&groups, &original, Some(baseline)).unwrap();

        // 另一个连接先写了一条（模拟另一个进程）。
        let mut second = Store::open(&db).unwrap();
        let mut changed = original.clone();
        changed[0].name = "Other".to_string();
        second
            .save_checked(&groups, &changed, Some(baseline + 1))
            .unwrap();

        // 拿着旧基线的那次写必须被拒，且盘上内容一字不动。
        assert_eq!(
            first.save_checked(&groups, &original, Some(baseline)),
            Err(SaveCheckedError::Conflict {
                found: baseline + 2,
                expected: baseline,
            })
        );
        let back = Store::open(&db).unwrap().load().unwrap();
        assert_eq!(back.sessions[0].name, "Other", "冲突写不许覆盖别人的改动");
    }

    #[test]
    fn a_checked_save_reads_credential_refs_inside_the_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        let groups = ["Servers".to_string()];
        let sessions = [ssh_session("Prod", "Servers")];
        let mut store = Store::open(&db).unwrap();
        let rev = store.revision().unwrap();
        store.save_checked(&groups, &sessions, Some(rev)).unwrap();
        store.set_vault_entry("Prod", Some("vault-7")).unwrap();
        // 基线随成功写推进；下一次带基线保存必须保留那条引用。
        let rev = store.revision().unwrap();
        store.save_checked(&groups, &sessions, Some(rev)).unwrap();
        assert_eq!(store.vault_entry("Prod").unwrap().as_deref(), Some("vault-7"));
    }
}
