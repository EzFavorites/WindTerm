//! `known_hosts` 的管理面：列举 / 遗忘 / 换钥。
//!
//! 与 [`crate::known_hosts`] 分工：那边是**判定**（连上去的时候这把钥匙能不能信），
//! 这边是**维护账本**（人想知道自己信过谁、想忘掉谁、想在有把握时换一把）。
//!
//! 三条原则：
//!
//! 1. **不认识的行走原样保留**。注释、空行、`@cert-authority` / `@revoked`
//!    这类带 `@` 的 directive、带 `!` 的反向匹配、哈希过的 `|1|…` —— 一律不
//!    改写、不删除，连它原本的行终止符（CRLF / 末尾无换行）都照抄。带 marker
//!    的行尤其不能碰：删掉一条 `@revoked` 等于悄悄撤销用户的吊销决定。
//!    这个文件是用户和 OpenSSH 共用的，我们只是偶尔动一两行。
//! 2. **只认精确匹配**。`forget("example.com", 22)` 只删 `example.com` 这一条，
//!    不删 `*.example.com`、不删 `[example.com]:2222`。通配符展开是 OpenSSH
//!    的匹配语义，在这里替用户猜等于删错行。
//! 3. **只改被命中的行**。没命中就**一个字节都不写**——连 mtime 都不动；
//!    命中时也只重写那一行，其余各行连同原始行终止符原样写回，绝不把整份
//!    LF/CRLF 混用的账本悄悄规范化成 LF。
//!
//! 写文件是「同目录临时文件 + rename」：中途崩掉时旧文件还在，不会留下半截账本。
//!
//! # 谁在用
//!
//! 1. **SSH 连接对话框的「主机密钥变了」**（`apps/desktop/src/ui/dialogs/ssh_connect.rs`
//!    + `ssh.rs`）：连接被拒之后给一个独立窗口，用户确认过指纹才调
//!    [`trust_openssh`] 换掉旧记录，然后重连。刻意**没有**「要不要继续」这种一键
//!    确认——那会把中间人攻击变成默认按钮（见 `next()` 上的注释）。
//! 2. 会话库里的「忘掉这台机器」右键项：还没做，做的时候直接 [`forget`]。
//!
//! 本模块仍然**只有 API、没有独立 CLI**：`desk known-hosts` 那类子命令是给将来
//! 补第 3 个入口，不是给现在补第 1 个调用方。

use std::path::{Path, PathBuf};

use russh::keys::PublicKey;

use crate::error::SshError;
use crate::known_hosts::fingerprint;
use crate::options::DEFAULT_PORT;

/// `known_hosts` 里的一条记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRecord {
    /// 行号（1 起，与编辑器里看到的一致）。
    pub line: usize,
    /// 这一行覆盖的主机名（`[host]:port` 形式保留方括号）。
    ///
    /// 哈希过的行（`|1|…`）**为空**：那种形式故意让人读不出主机名，
    /// 我们也不假装能读——`hashed` 会告诉你为什么。
    pub hosts: Vec<String>,
    /// 这一行的主机名是哈希形式。
    pub hashed: bool,
    /// 保留字段：带 `@` 标记的 directive 行现在一律视为「不认识」，既不
    /// 列举也不改写，所以这里恒为 `None`。留着字段是为了不破坏已有的调用方。
    pub marker: Option<String>,
    /// 钥匙类型（`ssh-ed25519` …）。
    pub key_type: String,
    /// 钥匙指纹（`SHA256:…`）；base64 段解不开时为 `None`。
    pub fingerprint: Option<String>,
}

/// `trust` 的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustOutcome {
    /// 被替换掉的行数（0 表示这台主机之前没记录）。
    pub removed: usize,
    /// 新记下的那把钥匙的指纹。
    pub fingerprint: String,
}

/// 一条已知主机在文件里的键：默认端口写主机名，其余写 `[host]:port`。
///
/// 与 OpenSSH、与 [`crate::known_hosts::verify`] 走的是同一条规则——三处不一致
/// 的表现是「记下来了却校验不过」，那种 bug 极难查。
pub fn host_token(host: &str, port: u16) -> String {
    if port == DEFAULT_PORT {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// 读出一份账本。文件不存在 = 还没有账本，返回空表（不是错误）。
pub fn list(path: &Path) -> Result<Vec<HostRecord>, SshError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(SshError::HostKey(crate::error::HostKeyProblem::Unreadable(
            format!("读不了 {}：{err}", path.display()),
        ))),
    };
    Ok(text
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let parsed = parse_line(line)?;
            Some(HostRecord {
                line: index + 1,
                hosts: parsed.hosts,
                hashed: parsed.hashed,
                marker: None,
                key_type: parsed.key_type,
                fingerprint: parsed.fingerprint,
            })
        })
        .collect())
}

/// 忘掉一台主机：删掉匹配 `host_token(host, port)` 的行。
///
/// 返回删掉的行数。没命中时不写文件（连 mtime 都不动）。
pub fn forget(path: &Path, host: &str, port: u16) -> Result<usize, SshError> {
    let token = host_token(host, port);
    let Some(text) = read_optional(path)? else {
        return Ok(0);
    };
    let (kept, removed) = filter_out(&text, &token);
    if removed > 0 {
        write_atomic(path, &kept)?;
    }
    Ok(removed)
}

/// 明确地换一把钥匙：删掉这台主机的旧记录，再写上新的。
///
/// 这是**人做决定**的路径（「我知道这台机器重装了，指纹是它给我的这个」），
/// 所以不检查新旧钥匙是否一致，也不打印警告——判定的那条路
/// （[`crate::known_hosts::verify`]）不会自己走到这里来。
pub fn trust(
    path: &Path,
    host: &str,
    port: u16,
    key: &PublicKey,
) -> Result<TrustOutcome, SshError> {
    let token = host_token(host, port);
    let text = read_optional(path)?.unwrap_or_default();
    let eol = ledger_eol(&text);
    let (mut kept, removed) = filter_out(&text, &token);

    let bare = PublicKey::new(key.key_data().clone(), String::new());
    let line = bare.to_openssh().map_err(|e| {
        SshError::HostKey(crate::error::HostKeyProblem::Unreadable(format!(
            "拼不出要写入的钥匙行：{e}"
        )))
    })?;
    // 只在「上一行没有终止符」时补一个：已有行的 CRLF/LF 一个都不改。
    if !kept.is_empty() && !kept.ends_with('\n') {
        kept.push_str(eol);
    }
    kept.push_str(&format!("{token} {line}{eol}"));
    write_atomic(path, &kept)?;

    Ok(TrustOutcome {
        removed,
        fingerprint: fingerprint(key),
    })
}

/// 同 [`trust`]，但钥匙以 openssh 单行文本给出。
///
/// 存在的理由：界面拿到新钥匙的来源是**错误值**（`HostKeyProblem::Changed` 里
/// 带着服务器这次给的公钥），那里已经是一个字符串；为了让界面能调 `trust` 就得
/// 让 `PublicKey` 穿过 UI，等于把 russh 的类型漏进投影层。改成文本进、文本出，
/// UI 只搬字符串。
///
/// 先解析再写：**解析失败时一个字节都不落盘**（不是先清后写）。
pub fn trust_openssh(
    path: &Path,
    host: &str,
    port: u16,
    key_line: &str,
) -> Result<TrustOutcome, SshError> {
    let key = PublicKey::from_openssh(key_line.trim()).map_err(|e| {
        SshError::HostKey(crate::error::HostKeyProblem::Unreadable(format!(
            "这不是一把能解析的公钥：{e}"
        )))
    })?;
    trust(path, host, port, &key)
}

/// 解析一行；注释、空行、看不懂的行都返回 `None`（调用方原样保留）。
struct Parsed {
    hosts: Vec<String>,
    hashed: bool,
    key_type: String,
    fingerprint: Option<String>,
}

fn parse_line(line: &str) -> Option<Parsed> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let mut fields = trimmed.split_whitespace();
    let first = fields.next()?;
    // `@cert-authority` / `@revoked` 是 OpenSSH 的 directive，不是一条
    // 「这台主机的这把钥匙」记录。过去这里会把它们当普通主机解析，于是
    // `forget("example.com")` 连带删掉 `@revoked example.com …`——悄悄撤销
    // 吊销决定是事故。现在整行当不认识：list 不列、filter_out 不删、原样保留。
    if first.starts_with('@') {
        return None;
    }
    let key_type = fields.next()?.to_string();
    let blob = fields.next()?.to_string();
    // 注释（第 4 段起）忽略：它只是自由文本，指纹不含它。
    let hashed = first.starts_with('|');
    let hosts: Vec<String> = if hashed {
        Vec::new()
    } else {
        first.split(',').map(str::to_string).collect()
    };
    let fingerprint = PublicKey::from_openssh(&format!("{key_type} {blob}"))
        .ok()
        .map(|key| fingerprint(&key));
    Some(Parsed {
        hosts,
        hashed,
        key_type,
        fingerprint,
    })
}

/// 把命中 `token` 的行丢掉，其余（含注释与空行）**连同原始行终止符**原样保留。
///
/// `str::lines()` 会把 CRLF 剥掉，再统一补 LF——那等于把整份账本重写一遍，
/// 没命中的行也全变了字节。这里按 `split_inclusive('\n')` 逐块处理，每个块
/// 自带它原来的 `\r\n` / `\n` / 无换行；判定只拿去 `parse_line` 看一眼，
/// 写回时把整块照抄。
fn filter_out(text: &str, token: &str) -> (String, usize) {
    let mut kept = String::with_capacity(text.len());
    let mut removed = 0;
    for chunk in text.split_inclusive('\n') {
        let hit = parse_line(chunk).is_some_and(|parsed| parsed.hosts.iter().any(|h| h == token));
        if hit {
            removed += 1;
        } else {
            kept.push_str(chunk);
        }
    }
    (kept, removed)
}

/// 文件里出现过 CRLF 就继续用 CRLF 追加新行：不要把一份 CRLF 账本改成
/// 混用终止符的「半 LF」文件。
fn ledger_eol(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn read_optional(path: &Path) -> Result<Option<String>, SshError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(SshError::HostKey(crate::error::HostKeyProblem::Unreadable(
            format!("读不了 {}：{err}", path.display()),
        ))),
    }
}

/// 同目录写临时文件、fsync、再 `rename`、最后 fsync 目录：崩溃时旧文件完好，
/// 不会留下半截账本，也不会因为目录项没落盘而在断电后变回空文件。
fn write_atomic(path: &Path, text: &str) -> Result<(), SshError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| {
        SshError::HostKey(crate::error::HostKeyProblem::Unreadable(format!(
            "建不了目录 {}：{e}",
            dir.display()
        )))
    })?;
    let temp: PathBuf = dir.join(format!(
        ".known_hosts.tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    // 刷盘必须在写句柄上做：Windows 的 FlushFileBuffers 要求 GENERIC_WRITE，
    // `File::open`（只读）句柄上的 sync_all 会返回 AccessDenied。
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(SshError::HostKey(crate::error::HostKeyProblem::Unreadable(format!(
            "临时文件刷盘失败 {}：{e}",
            temp.display()
        ))));
    }
    if let Err(e) = replace_file(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(SshError::HostKey(crate::error::HostKeyProblem::Unreadable(
            format!("替换 {} 失败：{e}", path.display()),
        )));
    }
    if !sync_parent_dir(path) {
        return Err(SshError::HostKey(crate::error::HostKeyProblem::Unreadable(
            format!("{} 的目录刷盘失败，本次换钥可能未落盘", path.display()),
        )));
    }
    Ok(())
}

/// 同目录替换：普通 rename 就是原子的（Windows 标准库走 MoveFileExW +
/// MOVEFILE_REPLACE_EXISTING，普通文件同样能覆盖）。Windows 额外兜底「替换
/// 被 ACL / 占用拒绝」：先复制旧账本到同目录（备份名从唯一的临时名派生），
/// 删旧目标后再 rename；失败则恢复原件，恢复不了就留下完整副本并报错。
fn replace_file(tmp: &Path, target: &Path) -> std::io::Result<()> {
    match std::fs::rename(tmp, target) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(first) if target.is_file() => {
            let backup = tmp.with_extension("bak");
            std::fs::copy(target, &backup).map_err(|_| first)?;
            let retried = std::fs::remove_file(target)
                .and_then(|()| std::fs::rename(tmp, target));
            if retried.is_ok() {
                let _ = std::fs::remove_file(&backup);
            } else if std::fs::rename(&backup, target).is_err() {
                eprintln!("· 无法恢复 {}，副本在 {}", target.display(), backup.display());
            }
            retried
        }
        Err(err) => Err(err),
    }
}

/// Unix 上目录也能只读打开并 `sync_all`；Windows 靠 `%USERPROFILE%/.ssh` 的
/// 用户 ACL 与系统元数据语义，没有可移植的目录 fsync。
#[cfg(unix)]
fn sync_parent_dir(path: &Path) -> bool {
    path.parent()
        .and_then(|parent| std::fs::File::open(parent).ok())
        .and_then(|dir| dir.sync_all().ok())
        .is_some()
}

#[cfg(not(unix))]
fn sync_parent_dir(_path: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    const HOST_PUB: &str = include_str!("../testdata/host_ed25519.pub");
    const CLIENT_PUB: &str = include_str!("../testdata/id_ed25519.pub");

    fn key(pub_openssh: &str) -> PublicKey {
        PublicKey::from_openssh(pub_openssh.trim()).expect("测试公钥")
    }

    /// 每个用例一个独立目录。
    ///
    /// 名字里**必须带纳秒**，不能只靠 `pid + 计数器`：这里好几个用例的前提是
    /// 「文件还不存在」（例如 `trusting_on_a_missing_file_creates_the_ledger`
    /// 断言 `removed == 0`），而 `temp_dir()` 是跨进程共用的、谁也不清理。
    /// 进程号会被系统回收复用，计数器又只在本进程内递增，两者一撞上，用例就会
    /// 读到上一轮留下的账本，"缺文件"变成了"有文件"，于是报 `removed: 1`。
    /// 这不是 flaky 可以被重跑掩盖的那种——它报的是**别的进程写下的**状态。
    /// 同文件的 [`write_atomic`] 与 `known_hosts::tests::scratch` 都带了纳秒，
    /// 这里当初漏了。
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "term-ssh-khadmin-{}-{}-{tag}-{n}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("建临时目录");
        dir.join("known_hosts")
    }

    #[test]
    fn the_host_key_uses_brackets_only_for_non_default_ports() {
        assert_eq!(host_token("example.com", 22), "example.com");
        assert_eq!(host_token("example.com", 2222), "[example.com]:2222");
    }

    #[test]
    fn a_missing_file_is_an_empty_ledger_not_an_error() {
        let path = scratch("missing");
        assert!(list(&path).expect("不存在不是错误").is_empty());
        assert_eq!(forget(&path, "example.com", 22).expect("忘掉不存在的"), 0);
        assert!(!path.exists(), "没命中就不该建文件");
    }

    #[test]
    fn listing_skips_comments_and_marker_directives() {
        let path = scratch("list");
        let host_line = key(HOST_PUB).to_openssh().expect("拼一行");
        fs::write(
            &path,
            format!(
                "# 这是我自己的账本\n\n\
                 example.com,www.example.com {host_line}\n\
                 @revoked old.example.com {host_line}\n\
                 @cert-authority old.example.com {host_line}\n\
                 |1|abc=|def= {host_line}\n"
            ),
        )
        .expect("写账本");

        let records = list(&path).expect("列账本");
        // 注释、空行、@directive 都不算记录；行号仍按编辑器里的物理行算。
        assert_eq!(records.len(), 2, "带 marker 的 directive 不该冒充记录：{records:#?}");
        assert_eq!(records[0].line, 3, "行号要能对上编辑器");
        assert_eq!(records[0].hosts, ["example.com", "www.example.com"]);
        assert!(!records[0].hashed);
        assert_eq!(records[0].marker, None);
        assert!(records[0].fingerprint.as_deref().is_some_and(|f| f.starts_with("SHA256:")));

        assert!(records[1].hashed, "|1|… 是哈希行");
        assert_eq!(records[1].line, 6, "被跳过的 directive 仍占物理行号");
        assert!(records[1].hosts.is_empty(), "哈希行读不出主机名，不假装能读");
        assert!(records[1].fingerprint.is_some(), "指纹只跟钥匙有关，仍可算");
    }

    #[test]
    fn forgetting_removes_only_the_exact_host_and_keeps_everything_else() {
        let path = scratch("forget");
        let host_line = key(HOST_PUB).to_openssh().expect("拼一行");
        let original = format!(
            "# 保留这行注释\n\
             example.com {host_line}\n\
             [example.com]:2222 {host_line}\n\
             *.example.com {host_line}\n\
             other.example.com {host_line}\n"
        );
        fs::write(&path, &original).expect("写账本");

        assert_eq!(forget(&path, "example.com", 22).expect("忘掉"), 1);
        let after = fs::read_to_string(&path).expect("读回");
        // 逐行比对，**不能**用 `after.contains("example.com <key>")`：
        // `other.example.com <key>` 是它的超串，断言会永远为真。
        let target = format!("example.com {host_line}");
        assert!(
            !after.lines().any(|line| line.trim() == target),
            "目标行该没了：{after}"
        );
        assert!(after.contains("# 保留这行注释"), "注释不该被动");
        assert!(after.contains("[example.com]:2222"), "另一个端口是另一条记录");
        assert!(after.contains("*.example.com"), "通配行不是同一台主机");
        assert!(after.contains("other.example.com"));
    }

    #[test]
    fn a_non_default_port_only_forgets_that_port() {
        let path = scratch("port");
        let host_line = key(HOST_PUB).to_openssh().expect("拼一行");
        fs::write(
            &path,
            format!("example.com {host_line}\n[example.com]:2222 {host_line}\n"),
        )
        .expect("写账本");

        assert_eq!(forget(&path, "example.com", 2222).expect("忘掉 2222"), 1);
        let after = fs::read_to_string(&path).expect("读回");
        assert!(after.contains(&format!("example.com {host_line}")));
        assert!(!after.contains(":2222"));
    }

    #[test]
    fn forgetting_a_host_that_is_not_there_does_not_touch_the_file() {
        let path = scratch("noop");
        let host_line = key(HOST_PUB).to_openssh().expect("拼一行");
        let original = format!("other.example.com {host_line}\n");
        fs::write(&path, &original).expect("写账本");
        let before = fs::metadata(&path).expect("stat").modified().expect("mtime");

        assert_eq!(forget(&path, "example.com", 22).expect("没命中"), 0);
        assert_eq!(fs::read_to_string(&path).expect("读回"), original);
        let after = fs::metadata(&path).expect("stat").modified().expect("mtime");
        assert_eq!(before, after, "没命中就不该重写文件");
    }

    #[test]
    fn trusting_a_new_key_replaces_the_old_line_and_reports_the_fingerprint() {
        let path = scratch("trust");
        let old_line = key(CLIENT_PUB).to_openssh().expect("拼一行");
        fs::write(
            &path,
            format!(
                "# 别人的记录\nother.example.com {}\nexample.com {old_line}\n",
                key(HOST_PUB).to_openssh().unwrap()
            ),
        )
        .expect("写账本");

        let outcome = trust(&path, "example.com", 22, &key(HOST_PUB)).expect("换钥");
        assert_eq!(outcome.removed, 1, "旧记录该被替换掉");
        assert_eq!(outcome.fingerprint, fingerprint(&key(HOST_PUB)));

        let after = fs::read_to_string(&path).expect("读回");
        assert!(after.contains("# 别人的记录"), "别的行不该被动");
        assert!(after.contains("other.example.com"));
        assert_eq!(
            after.matches("example.com ").count(),
            2,
            "other.example.com 与新的 example.com 各一次：{after}"
        );

        // 换完之后校验应当认这把新钥匙。
        let decision = crate::known_hosts::verify(
            crate::options::HostKeyPolicy::Strict,
            "example.com",
            22,
            Some(&path),
            &key(HOST_PUB),
        )
        .expect("换钥后应当被信任");
        assert_eq!(decision, crate::known_hosts::Decision::Trusted);
    }

    #[test]
    fn trusting_on_a_missing_file_creates_the_ledger() {
        let path = scratch("trust-new");
        // 前提写成断言：本模块只有这一个用例依赖「账本还不存在」（其余都自己
        // 先 `fs::write` 铺好内容），所以路径一旦被复用，只有它会炸，而且炸出来
        // 的是 `removed: 1` 这种看不出原因的读数。这里直接点出真正的问题。
        assert!(
            !path.exists(),
            "前提不成立：账本已经存在，说明 scratch 交出了别人用过的路径 {}",
            path.display()
        );
        let outcome = trust(&path, "example.com", 2222, &key(HOST_PUB)).expect("建账本");
        assert_eq!(outcome.removed, 0);
        let text = fs::read_to_string(&path).expect("读回");
        assert!(text.starts_with("[example.com]:2222 "), "{text}");
        assert!(text.ends_with('\n'), "结尾要有换行，否则下一条记录会粘上来");

        // 再换一次钥匙：目标已存在，写句柄刷盘 + 覆盖替换都要成立，
        // 且同目录不许留下临时文件（Windows 上这两步曾是发布阻断）。
        let second = trust(&path, "example.com", 2222, &key(CLIENT_PUB)).expect("覆盖已有账本");
        assert_eq!(second.removed, 1);
        let after = fs::read_to_string(&path).expect("读回");
        assert!(after.starts_with("[example.com]:2222 "), "{after}");
        assert_ne!(after, text, "覆盖之后账本内容必须换成新钥匙");
        assert_eq!(
            crate::known_hosts::verify(
                crate::options::HostKeyPolicy::Strict,
                "example.com",
                2222,
                Some(&path),
                &key(CLIENT_PUB),
            )
            .expect("换上的钥匙应被信任"),
            crate::known_hosts::Decision::Trusted
        );
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .expect("列临时目录")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "原子写不该留下临时文件：{leftovers:?}");
    }

    #[test]
    fn replacing_by_text_lands_the_same_line_as_replacing_by_key() {
        // 界面拿到的新钥匙是**字符串**（`HostKeyProblem::Changed.presented`），
        // 所以这里验的是「文本进、账本出」这条路与 `trust` 完全等价。
        let by_text = scratch("trust-text");
        let by_key = scratch("trust-key");
        let old = key(CLIENT_PUB).to_openssh().expect("拼旧行");
        for p in [&by_text, &by_key] {
            fs::write(p, format!("example.com {old}\n")).expect("写账本");
        }

        let presented = key(HOST_PUB).to_openssh().expect("拼新行");
        let a = trust_openssh(&by_text, "example.com", 22, &presented).expect("换钥（文本）");
        let b = trust(&by_key, "example.com", 22, &key(HOST_PUB)).expect("换钥（钥匙）");
        assert_eq!(a, b);
        assert_eq!(
            fs::read_to_string(&by_text).expect("读回"),
            fs::read_to_string(&by_key).expect("读回"),
            "两条路写出来的字节必须一样，否则「界面换的」和「API 换的」会分叉"
        );

        let decision = crate::known_hosts::verify(
            crate::options::HostKeyPolicy::Strict,
            "example.com",
            22,
            Some(&by_text),
            &key(HOST_PUB),
        )
        .expect("换完应当被信任");
        assert_eq!(decision, crate::known_hosts::Decision::Trusted);
    }

    #[test]
    fn a_garbage_key_line_is_rejected_before_anything_is_written() {
        let path = scratch("trust-garbage");
        let original = format!("example.com {}\n", key(CLIENT_PUB).to_openssh().unwrap());
        fs::write(&path, &original).expect("写账本");

        let err = trust_openssh(&path, "example.com", 22, "这不是一把钥匙").expect_err("应当报错");
        assert!(err.to_string().contains("公钥"), "{err}");
        assert_eq!(
            fs::read_to_string(&path).expect("读回"),
            original,
            "解析失败时一个字节都不该落盘——先清后写会留下空账本"
        );
    }

    /// 回归：带 marker 的 directive 行绝不自动改写/删除，且整份账本的原始
    /// 行终止符（CRLF、末行无换行）必须逐字节保留。
    ///
    /// 旧实现有两个 bug 叠在一起：
    /// ① `parse_line` 把 `@revoked example.com …` 当普通主机，forget 时连
    ///    吊销决定一起删；
    /// ② `filter_out` 用 `lines()` 剥掉 CRLF 再统一补 LF，把没命中的行也重写了。
    #[test]
    fn marker_and_crlf_lines_survive_forget_byte_for_byte() {
        let path = scratch("marker-crlf");
        let host_line = key(HOST_PUB).to_openssh().expect("拼一行");
        let revoked = format!("@revoked example.com {host_line}");
        let cert = format!("@cert-authority example.com {host_line}");
        let victim = format!("example.com {host_line}");
        // 末行故意不带换行：也算「原始行终止符」的一种。
        let original = format!(
            "# 注释\r\n{revoked}\r\n{victim}\r\n{cert}\r\nlast.example.com {host_line}"
        );
        fs::write(&path, &original).expect("写账本");

        assert_eq!(forget(&path, "example.com", 22).expect("忘掉"), 1);
        let after = fs::read_to_string(&path).expect("读回");
        assert_eq!(
            after,
            format!("# 注释\r\n{revoked}\r\n{cert}\r\nlast.example.com {host_line}"),
            "只删命中那一行；其余行连同 CRLF / 无换行照抄"
        );
        assert!(after.contains(&format!("{revoked}\r\n")), "@revoked 不能被动");
        assert!(after.contains(&format!("{cert}\r\n")), "@cert-authority 不能被动");
        assert!(!after.lines().any(|line| line.trim() == victim));
    }

    /// trust 追加新行时沿用账本自己的换行风格，且既有行字节不变。
    #[test]
    fn trusting_a_crlf_ledger_keeps_every_old_line_terminator() {
        let path = scratch("trust-crlf");
        let old_line = key(CLIENT_PUB).to_openssh().expect("拼旧行");
        let marker = format!("@revoked example.com {old_line}");
        let original = format!("{marker}\r\nexample.com {old_line}\r\n");
        fs::write(&path, &original).expect("写账本");

        trust(&path, "example.com", 22, &key(HOST_PUB)).expect("换钥");
        let after = fs::read_to_string(&path).expect("读回");
        assert!(after.starts_with(&format!("{marker}\r\n")), "marker 行原样保留");
        assert!(after.contains("\r\n"), "既有 CRLF 不能被改成 LF");
        assert!(!after.contains("\n\n"), "不要留下空行或混用换行");
        for line in after.split_inclusive('\n') {
            assert!(line.ends_with("\r\n"), "每一行都还是 CRLF：{line:?}");
        }
    }
}
