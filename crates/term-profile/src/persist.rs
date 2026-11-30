//! 会话持久化：SQLite 会话库（产品里只有这一条路）。
//!
//! 之前这里是「一个 `user.sessions` 明文 JSON 文件」。那个形状的三个问题
//! 在 `term-store` 的文档里写着（不可查、整写整读、没地方放凭据引用）；这一层
//! 现在只是把 `Store` 接到「profile 目录在哪」这件事上。
//!
//! **没有迁移代码**：项目还没有外部用户，旧 JSON 不再读（用户拍板「不留历史包袱」）。
//! 于是好处很直接：只有一种格式，读失败就是读失败，不存在「半迁移」状态。
//!
//! 两件事仍然归这一层：会话库文件的定位（`sessions_path`），以及保险库文件的
//! 读写（`vault.ztv`）——密码的**加解密**在 `term-vault`，**引用**在
//! `term-store`，只有「文件在哪」在这里。
//!
//! 2026-11-12 底层收敛：**profile 目录本身的解析不在这一层了**，搬到了
//! `term-paths`。原因是会话日志（`term-io::log`）也要那个目录，而它不该为了
//! 一个路径反过来依赖带 SQLite 的持久化层。`profile_dir` 在这里保留再导出，
//! 既有调用路径不变。
//!
//! # 原子写的临时文件名必须唯一
//!
//! 原子写是「同目录写临时文件再 `rename`」。此前五个写点都用固定的
//! `xxx.tmp` 名，单进程串行没问题；但 `Application.NewWindow` 之后会有**两个
//! 进程共享同一份 profile 目录**（`WINDTERM_PROFILE_DIR` 按产品口径保留继承），
//! 交错写盘时 A 的 `rename` 可能改名掉 B 刚写的临时文件，造成内容错乱或写丢失。
//! 现在统一走 [`unique_tmp`] / [`write_atomic`]：pid + 纳秒 + 进程内序号，
//! 照 `term-ssh/src/known_hosts_admin.rs::write_atomic` 的范式，零新依赖。
//! rename 失败会 `remove_file` 清掉临时文件，目录里不许留半截账本。
//!
//! # 跨进程 load-modify-save 的 best-effort 冲突提示
//!
//! 唯一临时名只保证「两次原子写不互相踩临时文件」，挡不住更常见的那次事故：
//! 两个进程都 load 了旧 `prefs.json`，各自改一个键再 save，后写的那份把先写
//! 的键整份盖回去（静默回退）。[`write_atomic_if_unchanged`] 在 rename 前再读
//! 一次文件指纹，与调用方 load 时记下的基线比对；不一致就返回
//! [`AtomicWriteError::Conflict`]，由 `prefs::save` 翻译成明确错误让 UI 提示用户
//! 重做，绝不静默覆盖。
//!
//! 这是 best-effort 的提示，**不是 CAS、也不是事务**：读指纹与 rename 之间
//! 仍留有一个极短的窗口，恰好挤进来的写仍可能被盖掉。它挡的是「别人已经
//! 改过盘、而我手里是陈旧快照」这类日常事故，不承诺串行化整段事务。
//!
//! # 落盘权限：凭据文件不能按 umask 创建
//!
//! `vault.ztv` 装着加密后的全部凭据，同目录的 `prefs.json` / `command_history.json`
//! / `layout.json` 也带用户数据。此前临时文件走 `std::fs::write`，权限是
//! `0666 & ~umask`（常见 `0644`），同机其它用户可读；`create_dir_all` 建的 profile
//! 目录同理（`0755`，别人能列目录）。现在 [`write_atomic`] 在 Unix 上用
//! `OpenOptionsExt::mode(0o600)` 建临时文件并显式 `set_permissions(0o600)`，
//! `rename` 把这个权限带到目标文件；[`save_vault_to`] 把 profile 目录收紧到 `0700`。
//! 显式 `set_permissions` 不是多余的：`mode` 只在**新建**时生效，umask 只能减权限，
//! 预置的同名临时文件也可能带着宽松权限。
//!
//! Windows 没有 Unix mode：profile 目录在当前用户目录（`%APPDATA%`）下，隔离由
//! 系统目录 ACL 承担，标准库也没有可移植的 ACL API，故此处不另做 ACL 操作。
//!
//! # 落盘必须 fsync 两处
//!
//! 只把字节写进临时文件再 rename，断电仍可能丢掉最后这次改动：文件内容还在页
//! 缓存里没刷盘，或者目录项（rename 本身）没刷盘——后者表现为文件变成空文件或
//! 干脆不存在。所以 [`write_tmp_private`] 在 close 前 `sync_all`，[`write_atomic`]
//! 在 rename 后再对**父目录** `sync_all`。会话库那一路用 `PRAGMA synchronous=FULL`
//! 达到同样的效果（见 `term-store`）。
//!
//! # 坏文件：区分「不存在」与「存在但读不出」
//!
//! `load()` 的 `None` 过去把「第一次运行」「文件损坏」「被别的进程占用」混成一件
//! 事，随后一次保存就把坏文件（用户唯一那份内容）盖掉。现在读盘失败会先把原
//! 文件按字节另存为 `<名字>.bad-<秒>`（内容相同则复用已有备份），再通过
//! [`take_diagnostics`] 上屏 + stderr 留痕；保全失败时**拒绝写**。读本身仍然不
//! 拦启动——用户看到的是一条明确报错，不是一个「什么都没发生过」的空窗口。
//!
//! # 会话库全量重写：带基线，冲突显式报
//!
//! 两个进程都 `load()` 了同一份会话列表再各自保存，后写者会静默覆盖先写者。
//! `load_from` 记下 `meta.revision` 作为基线（与路径绑在一起），`save_to_checked`
//! 把它交给 `term_store::Store::save_checked`：版本不符就返回
//! [`SessionSaveError::Conflict`]，一个字节都不写。

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use term_core::session::SessionConfig;

/// profile 目录 —— 规则本体在 [`term_paths::profile_dir`]，这里只再导出。
pub use term_paths::profile_dir;

/// 会话库文件名（在 profile 目录下）。
pub const SESSIONS_FILE: &str = "sessions.db";

/// 保险库文件名（在 profile 目录下）。扩展名是自造的，用来和「普通数据文件」区分开。
pub const VAULT_FILE: &str = "vault.ztv";

/// 会话库的完整路径。
pub fn sessions_path() -> Option<PathBuf> {
    Some(profile_dir()?.join(SESSIONS_FILE))
}

/// 保险库的完整路径。
pub fn vault_path() -> Option<PathBuf> {
    Some(profile_dir()?.join(VAULT_FILE))
}

// --- 原子写：五个写点共用，别再各写一份 SystemTime ---

/// 进程内序号。纳秒在 macOS 上不是真纳秒分辨率，同一进程两个线程可能取到
/// 同一个值；加上序号才能保证「并发写同一路径」时临时名两两不同。
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 与 `path` **同目录**的唯一临时名：`.<文件名>.tmp-<pid>-<纳秒>-<序号>`。
///
/// 同目录是硬要求：跨文件系统的 `rename` 不是原子操作，会退化成「复制 + 删除」，
/// 断电就留半截文件。pid 区分两个进程，序号区分同一进程里的两个线程；单独靠
/// pid 或单独靠纳秒都不够（见模块头与 `TMP_SEQ` 的注释）。
pub(crate) fn unique_tmp(path: &Path) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let base = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    path.with_file_name(format!(
        ".{base}.tmp-{}-{nanos}-{seq}",
        std::process::id()
    ))
}

/// 把 `bytes` 原子地写进 `path`：先写唯一临时文件（含 fsync），再 `rename`，
/// 最后对父目录 fsync。
///
/// 两条失败路径都 `remove_file` 清理：`write` 失败可能已经留下半截文件，
/// `rename` 失败（例如 Windows 上目标已存在）更不能把临时文件丢在目录里。
/// 目录 fsync 失败时 rename 已经发生、新内容其实在盘上，但「这次写有没有
/// 真正落盘」无法保证，所以照样返回 `false`（失败不崩，但也不谎报成功）。
/// 返回 `bool` 与这一层既有的「尽力而为、失败不崩」口径一致。
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> bool {
    let tmp = unique_tmp(path);
    if !write_tmp_private(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    // 走共用的替换原语：Windows 上目标已存在 / 被 ACL 拒绝时也有兜底，
    // 且兜底失败会把旧文件逐字放回去（见 term_paths::replace_file）。
    if term_paths::replace_file(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    if !sync_parent_dir(path) {
        return false;
    }
    true
}

/// 已写好的文件刷到稳定存储。只 `write_all` 不 `sync_all` 时，断电会丢掉最后
/// 一次改动；原子写少了这一步，rename 的只是一份还在页缓存里的字节。
fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    file.sync_all()
}

/// `rename` 只在目录里改了一个目录项；不把目录本身刷盘，断电后可能留下空文件
/// 或旧文件。Unix 的目录可以只读打开并 `sync_all`；Windows 没有可移植的目录
/// fsync（profile 在 `%APPDATA%`，靠系统自身的元数据语义），故按成功处理。
#[cfg(unix)]
fn sync_parent_dir(path: &Path) -> bool {
    path.parent()
        .and_then(|parent| std::fs::File::open(parent).ok())
        .and_then(|dir| sync_file(&dir).ok())
        .is_some()
}

#[cfg(not(unix))]
fn sync_parent_dir(_path: &Path) -> bool {
    true
}

/// 写临时文件，并在 Unix 上把权限收紧到 `0600`，最后 fsync。
///
/// `rename` 继承临时文件的权限，所以收紧临时文件即收紧最终文件。两条失败路径
/// 仍由 [`write_atomic`] 统一清理临时文件。
fn write_tmp_private(tmp: &Path, bytes: &[u8]) -> bool {
    #[cfg(unix)]
    {
        use std::io::Write;
        let written = (|| -> std::io::Result<()> {
            // 临时名含 pid + 纳秒 + 序号，但仍是「可预测」而不是密码学随机；
            // 拒绝符号链接，免得攻击者预置一个链接把内容写到别处。
            if let Ok(meta) = std::fs::symlink_metadata(tmp) {
                if meta.file_type().is_symlink() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "refusing to write through a symlink",
                    ));
                }
            }
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(tmp)?;
            file.write_all(bytes)?;
            // mode 只管新建；已存在的同名文件或更严的 umask 都要靠这一步兜底。
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            sync_file(&file)
        })();
        written.is_ok()
    }
    #[cfg(not(unix))]
    {
        use std::io::Write;
        // Windows 无 Unix mode，隔离靠 profile 目录的用户 ACL（见模块头）。
        // 刷盘必须在**写句柄**上做：FlushFileBuffers 要求 GENERIC_WRITE，
        // `File::open`（只读）上的 sync_all 返回 AccessDenied，于是原先这条
        // 分支让 Windows 上所有原子写（prefs / layout / clean-exit 标记 /
        // 保险库 / 命令历史）一律失败——用户看到的就是「无法写入标记」。
        let written = (|| -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(tmp)?;
            file.write_all(bytes)?;
            sync_file(&file)
        })();
        written.is_ok()
    }
}

/// 创建 `path` 的父目录并在 Unix 上收紧到 `0700`。
///
/// `create_dir_all` 给的是 `0777 & ~umask`（常见 `0755`）；已经存在的目录也收紧，
/// 这是安全加固，不是「尊重用户原有权限」。Windows 靠 `%APPDATA%` 的用户 ACL。
fn ensure_private_parent(path: &Path) {
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
}

/// 文件当前**字节内容**的指纹；文件不存在 / 读不出来都是 `None`。
///
/// 用固定种子的 `DefaultHasher`（不是 `RandomState`）：同一进程里两次读同一份
/// 字节必须得到同一个值，否则乐观锁永远判冲突。指纹只在本进程内比较，不落盘、
/// 不跨进程交换，因此哈希算法的跨版本稳定性不是契约。
pub(crate) fn file_fingerprint(path: &Path) -> Option<u64> {
    std::fs::read(path).ok().as_deref().map(fingerprint_bytes)
}

/// 同一份字节的指纹。调用方已经读过一轮字节时用它，不必再读第二次文件
/// （两次读之间的窗口正是乐观锁要防的东西）。
pub(crate) fn fingerprint_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// 只在 `path` 的当前内容等于 `expected` 时才原子写（best-effort）。
///
/// `expected = None` 表示调用方没有基线（例如第一次写、或手改文件读不出来），
/// 此时退化为普通原子写。返回写完后新内容的指纹，调用方把它记成下一次的
/// 基线；冲突与 IO 失败分开报，让 UI 能说出「有人改过，请重做」而不是
/// 笼统的「保存失败」。
///
/// 注意这是**尽力而为的检测**，不是 CAS / 事务：读指纹与 rename 之间仍有
/// 一个极短的窗口。对 `prefs.json` 这种「用户点一下才写一次」的文件足够；
/// 真要串行化整段 load-modify-save，得让调用方持有锁跨过 load 与 save，
/// 那是另一刀。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AtomicWriteError {
    /// 基线已过期：盘上内容在 load 之后被别的进程（或用户手改）动过。
    Conflict,
    /// 临时文件写失败或 rename 失败。
    Io,
}

pub(crate) fn write_atomic_if_unchanged(
    path: &Path,
    expected: Option<u64>,
    bytes: &[u8],
) -> Result<u64, AtomicWriteError> {
    if let Some(want) = expected {
        if file_fingerprint(path) != Some(want) {
            return Err(AtomicWriteError::Conflict);
        }
    }
    if !write_atomic(path, bytes) {
        return Err(AtomicWriteError::Io);
    }
    Ok(fingerprint_bytes(bytes))
}

/// 测试用：列出目录里所有临时文件残留。只在 `cfg(test)` 下编译。
///
/// 匹配 `.tmp` 而不只是 `.tmp-`：既要抓新方案 `*.tmp-<pid>-…` 的残留，也要抓
/// 退回旧固定名 `*.tmp` 的残留——否则「换回固定名」时这条断言反而看不见它。
#[cfg(test)]
pub(crate) fn tmp_leftovers(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().contains(".tmp") {
            out.push(entry.path());
        }
    }
    out
}

// --- 坏文件：按字节保全 + 诊断上屏 ---
//
// 与 `prefs` 同一套口径：读不出来不等于可以覆盖。原文件是用户唯一那份内容，
// 先原样另存再谈重写；保全失败就拒写。这一层不认识 egui，只留一条进程级记录，
// 由 `main.rs` 每帧取走抬到前景错误条（同时 stderr 留痕，便于事后排查）。

static DIAGNOSTICS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 记一条诊断：同一句话不重复入槽（每帧取一次，不能让同一条坏文件反复弹）。
fn record_diagnostic(message: String) {
    eprintln!("{message}");
    if let Ok(mut notes) = DIAGNOSTICS.lock() {
        if !notes.contains(&message) {
            notes.push(message);
        }
    }
}

/// 取走所有尚未上屏的持久化诊断（取走即清空）。`main.rs` 每帧首调用一次。
pub fn take_diagnostics() -> Vec<String> {
    DIAGNOSTICS
        .lock()
        .map(|mut notes| std::mem::take(&mut *notes))
        .unwrap_or_default()
}

/// 把读不出来的用户文件按字节另存为 `<名字>.bad-<Unix 秒>`。
///
// 三条实现要点与 `prefs::preserve_broken` 一致：按字节 `copy`（坏文件可能连
// UTF-8 都不是）；**不 rename**（原文件留在原地，后续原子写失败就退化成
// 「什么都没发生」）；同一份内容只留一份（按内容比对已有备份，避免设置页每
// 点一下就多一份）。
fn preserve_broken_at(path: &Path) -> Option<PathBuf> {
    const ATTEMPTS: u32 = 8;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let parent = path.parent()?;
    let prefix = format!("{name}.bad-");
    if let Ok(entries) = std::fs::read_dir(parent) {
        let mut existing: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
            })
            .collect();
        existing.sort();
        if let Some(found) = existing.into_iter().find(|backup| same_bytes(path, backup)) {
            return Some(found);
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for attempt in 0..ATTEMPTS {
        let candidate = parent.join(if attempt == 0 {
            format!("{prefix}{stamp}")
        } else {
            format!("{prefix}{stamp}-{attempt}")
        });
        if !candidate.exists() && std::fs::copy(path, &candidate).is_ok() {
            return Some(candidate);
        }
    }
    None
}

fn same_bytes(a: &Path, b: &Path) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

/// 一次会话库保存失败的原因。`bool` 只够说「没写成」，UI 要按原因给不同提示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionSaveError {
    /// 拿不到 profile 目录。
    NoProfileDir,
    /// 旧库读不出来又备份不下：按规矩拒写，不覆盖用户那份内容。
    PreserveFailed,
    /// load 之后盘上的库被别的进程改过，这次改动需要重做。
    Conflict { found: u64, expected: u64 },
    /// 库被另一个进程占用，本次没写。
    Busy,
    /// 打开 / 写入失败。
    Io,
}

impl SessionSaveError {
    /// 给用户看的一句话。不猜对方改了哪一条——我们只知道版本号变了。
    pub fn message(self) -> &'static str {
        match self {
            Self::NoProfileDir => "拿不到配置目录，会话没有保存",
            Self::PreserveFailed => "旧会话库读不出来且备份失败，为避免丢数据本次没有写入",
            Self::Conflict { .. } => "会话库已被其它进程改过，请重做这次会话修改",
            Self::Busy => "会话库正被另一个进程使用，本次没有保存",
            Self::Io => "会话库写盘失败，会话没有保存",
        }
    }
}

/// 读会话列表与分组。
///
/// `None` = 还没有库（第一次运行）或库读不出来。后者会在读盘时另存坏文件、
/// 记一条诊断（见 [`take_diagnostics`]），但**不拦启动**：窗口用出厂默认会话
/// 开起来，用户看得见报错，也找得到那份被保全的原文件。
pub fn load() -> Option<(Vec<String>, Vec<SessionConfig>)> {
    load_from(&sessions_path()?)
}

/// 保存会话列表与分组。
///
/// 失败**不**让窗口崩：会话列表是可用性资产，不是数据资产（真丢了重新加两条）。
/// 但也不装作成功——错误进 [`take_diagnostics`]（上屏）并打到 stderr。
pub fn save(groups: &[String], sessions: &[SessionConfig]) {
    let Some(path) = sessions_path() else { return };
    save_to(&path, groups, sessions);
}

/// 与会话库路径绑在一起的 load 基线：按路径存，不能只留一个槽——别的路径
/// （单测里的临时库、将来可能的第二 profile）一次 load 就把前一份基线挤掉的话，
/// 那次本该报的冲突会被当成「没有基线」放过去。
///
/// `save` 没有别的入口可传参（侧栏 / 脚本宿主 / 覆盖层都是 `save(&groups, …)`），
/// 所以基线跟着路径走；真正的比对由 `term_store::Store::save_checked` 在事务里做。
static LOADED_REVISIONS: LazyLock<Mutex<HashMap<PathBuf, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn loaded_revision(path: &Path) -> Option<u64> {
    LOADED_REVISIONS
        .lock()
        .ok()
        .and_then(|map| map.get(path).copied())
}

fn record_revision(path: &Path, rev: u64) {
    if let Ok(mut map) = LOADED_REVISIONS.lock() {
        map.insert(path.to_path_buf(), rev);
    }
}

/// 这条会话的密码存在保险库的哪一条里（`None` = 没存，连接时现问）。
pub fn vault_entry(session: &str) -> Option<String> {
    let path = sessions_path()?;
    if !path.is_file() {
        return None;
    }
    term_store::Store::open(&path)
        .ok()?
        .vault_entry(session)
        .ok()?
}

/// 记下（或清掉）一条会话的凭据引用。
///
/// 顺序上必须**先** `save()` 再调这个：`set_vault_entry` 是一次 `UPDATE`，
/// 行不存在就什么也不会发生（`Store` 的约定：缺行不算错）。
pub fn set_vault_entry(session: &str, entry: Option<&str>) -> bool {
    let Some(path) = sessions_path() else {
        return false;
    };
    term_store::Store::open(&path)
        .ok()
        .and_then(|mut store| store.set_vault_entry(session, entry).ok())
        .unwrap_or(false)
}

/// 保险库文件存在吗（决定解锁对话框是「创建」还是「解锁」）。
pub fn has_vault() -> bool {
    vault_path().map(|p| p.is_file()).unwrap_or(false)
}

/// 读保险库的全部字节（加密后的，不认识里面的内容）。
pub fn load_vault() -> Option<Vec<u8>> {
    std::fs::read(vault_path()?).ok()
}

/// 写回保险库（`Vault::seal()` 的输出）。
pub fn save_vault(bytes: &[u8]) -> bool {
    let Some(path) = vault_path() else {
        return false;
    };
    save_vault_to(&path, bytes)
}

/// `save_vault` 的路径无关形态：留出来是为了让原子写这一段真的能被单测打到，
/// 而不是在测试里手工模拟一遍 `write` + `rename`（那测的是测试自己）。
fn save_vault_to(path: &Path, bytes: &[u8]) -> bool {
    // 保险库所在目录只许属主进入；目录里所有文件也经由 write_atomic 建成 0600。
    ensure_private_parent(path);
    // 先写临时文件再改名：写到一半断电，用户丢的是「这次改动」，
    // 不是「整个保险库」——所有条目都在同一个文件里，这一点很重要。
    write_atomic(path, bytes)
}

// --- 路径无关的实现（测试直接调这几个，不用改全局环境变量）---

fn load_from(path: &Path) -> Option<(Vec<String>, Vec<SessionConfig>)> {
    // 先看文件在不在：`Store::open` 会顺手建库，那会让「第一次运行」
    // 和「读失败」变成同一件事（都会返回一个空列表）。
    if !path.is_file() {
        return None;
    }
    match term_store::Store::open(path) {
        Ok(store) => match store.load() {
            Ok(snapshot) => {
                // 基线只记版本号，不记内容摘要：SQLite 的 WAL 让主库字节指纹
                // 不能可靠反映「有没有新提交」，meta.revision 才是权威。
                if let Ok(rev) = store.revision() {
                    record_revision(path, rev);
                }
                Some(normalize(snapshot.groups, snapshot.sessions))
            }
            Err(e) => {
                report_store_failure(path, &e, "会话库读不出来");
                None
            }
        },
        Err(e) => {
            report_store_failure(path, &e, "会话库打不开");
            None
        }
    }
}

/// 库读不出来时的处置：被占用只报占用（那份字节没坏，别急着另存再覆盖）；
/// 其余按损坏处理——先另存一份原文件，再上屏告诉用户备份在哪。
fn report_store_failure(path: &Path, err: &term_store::StoreError, what: &str) {
    if term_store::is_busy(err) {
        record_diagnostic(format!("{what}（正被另一个进程占用）：{err}"));
        return;
    }
    match preserve_broken_at(path) {
        Some(backup) => record_diagnostic(format!(
            "{what}，原文件已另存为 {}（本次会话未写入）",
            backup.display()
        )),
        None => record_diagnostic(format!("{what}，且备份失败：{err}")),
    }
}

fn save_to(path: &Path, groups: &[String], sessions: &[SessionConfig]) {
    if let Err(e) = save_to_checked(path, groups, sessions, loaded_revision(path)) {
        record_diagnostic(format!("保存会话库失败：{}", e.message()));
    }
}

/// `save_to` 的显式错误版：给单测钉住「冲突时一个字节都不写」。
fn save_to_checked(
    path: &Path,
    groups: &[String],
    sessions: &[SessionConfig],
    expected: Option<u64>,
) -> Result<u64, SessionSaveError> {
    // 覆盖之前先看旧库读不读得出来：读不出来又备份不下就拒写（与 prefs 同规矩）。
    // 这一步只读，不建库——文件不存在时 `Store::open` 会建库，那要放到真正写的时候。
    if path.is_file() {
        let unreadable = match term_store::Store::open(path) {
            Err(e) => {
                if term_store::is_busy(&e) {
                    return Err(SessionSaveError::Busy);
                }
                true
            }
            Ok(store) => match store.load() {
                Ok(_) => false,
                Err(e) if term_store::is_busy(&e) => return Err(SessionSaveError::Busy),
                Err(_) => true,
            },
        };
        if unreadable && preserve_broken_at(path).is_none() {
            return Err(SessionSaveError::PreserveFailed);
        }
    }
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return Err(SessionSaveError::Io);
        }
    }
    let mut store = term_store::Store::open(path).map_err(|_| SessionSaveError::Io)?;
    match store.save_checked(groups, sessions, expected) {
        Ok(rev) => {
            record_revision(path, rev);
            Ok(rev)
        }
        Err(term_store::SaveCheckedError::Conflict { found, expected }) => {
            Err(SessionSaveError::Conflict { found, expected })
        }
        Err(term_store::SaveCheckedError::Store(e)) if term_store::is_busy(&e) => {
            Err(SessionSaveError::Busy)
        }
        Err(term_store::SaveCheckedError::Store(e)) => {
            eprintln!("会话库写盘失败：{e}");
            Err(SessionSaveError::Io)
        }
    }
}

/// 分组列表与「会话引用了但没声明的分组」对齐，空会话列表补一条本地 shell。
///
/// 这一层是**投影前的最后一次整理**：库里存的是用户操作的结果，可能有不一致
/// （删了分组但会话还在里面）。补齐而不是报错——树里少一个文件夹比少一条会话好。
fn normalize(
    groups: Vec<String>,
    mut sessions: Vec<SessionConfig>,
) -> (Vec<String>, Vec<SessionConfig>) {
    let mut out: Vec<String> = Vec::new();
    for g in groups {
        if !g.trim().is_empty() && !out.contains(&g) {
            out.push(g);
        }
    }
    for s in &sessions {
        if !s.group.trim().is_empty() && !out.contains(&s.group) {
            out.push(s.group.clone());
        }
    }
    if sessions.is_empty() {
        sessions.push(SessionConfig::new(term_core::session::Protocol::Shell));
    }
    (out, sessions)
}

/// 命令行历史文件（在 profile 目录下），与 `prefs.json` / `sessions.db` 同目录。
pub const COMMAND_HISTORY_FILE: &str = "command_history.json";

/// 命令行历史文件的完整路径。
pub fn command_history_path() -> Option<PathBuf> {
    Some(profile_dir()?.join(COMMAND_HISTORY_FILE))
}

/// 写命令行历史（尽力而为，失败不崩；与 `prefs::save` 同一条规矩）。
/// 宿主在退出时调用；序列化在 `term-core`，文件 IO 只在这一层。
pub fn save_command_history(history: &term_core::command_history::CommandHistory) -> bool {
    match command_history_path() {
        Some(path) => save_command_history_to(&path, history),
        None => false,
    }
}

fn save_command_history_to(
    path: &Path,
    history: &term_core::command_history::CommandHistory,
) -> bool {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    // 即使这次运行没走过 load（例如只被退出路径调用），也不许把坏文件直接盖掉。
    // 正常启动时 load 已经保全过一份，这里按内容比对复用那一份。
    if path.is_file() {
        match std::fs::read(path) {
            Ok(raw) if parse_history(&raw).is_none() => {
                if preserve_broken_at(path).is_none() {
                    record_diagnostic(format!(
                        "命令行历史文件读不出来且备份失败，本次没有写入：{}",
                        path.display()
                    ));
                    return false;
                }
            }
            _ => {}
        }
    }
    write_atomic(path, history.to_json().as_bytes())
}

/// 读命令行历史。文件不存在 = 还没写过（无损）；文件在但读不出 / 解析失败 =
/// 用户那份内容还在盘上，先按字节另存、上屏报错，再返回 `None` 让启动继续。
pub fn load_command_history() -> Option<term_core::command_history::CommandHistory> {
    command_history_path().and_then(|p| load_command_history_from(&p))
}

fn parse_history(raw: &[u8]) -> Option<term_core::command_history::CommandHistory> {
    std::str::from_utf8(raw)
        .ok()
        .and_then(term_core::command_history::CommandHistory::from_json)
}

fn load_command_history_from(path: &Path) -> Option<term_core::command_history::CommandHistory> {
    if !path.is_file() {
        return None;
    }
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) => {
            record_diagnostic(format!(
                "命令行历史文件读不出来（{e}），原文件保留在 {}",
                path.display()
            ));
            return None;
        }
    };
    match parse_history(&raw) {
        Some(history) => Some(history),
        None => {
            match preserve_broken_at(path) {
                Some(backup) => record_diagnostic(format!(
                    "命令行历史文件损坏，原文件已另存为 {}",
                    backup.display()
                )),
                None => record_diagnostic(format!(
                    "命令行历史文件损坏，且备份失败：{}",
                    path.display()
                )),
            }
            None
        }
    }
}

/// 历史迁进保险库后删掉明文文件（迁移是一次性的；文件不存在也算成功）。
pub fn delete_command_history() -> bool {
    command_history_path().map(|p| delete_history_file_at(&p)).unwrap_or(false)
}

fn delete_history_file_at(path: &Path) -> bool {
    if !path.is_file() {
        return true;
    }
    std::fs::remove_file(path).is_ok()
}


#[cfg(test)]
#[path = "persist/tests.rs"]
mod tests;
