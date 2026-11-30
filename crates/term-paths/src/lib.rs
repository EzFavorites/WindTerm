//! 「我们的文件放在哪」——全仓库唯一知道这件事的地方。
//!
//! # 为什么值得单独一个 crate（它只有十几行）
//!
//! 2026-11-12 的底层收敛：`term-runtime` 原来是一个 7579 行的杂货箱，
//! 里面 `persist`（会话库）、`log`（会话日志）、`prefs`（界面偏好）、
//! `layout_state`（窗口结构）各自都在算「profile 目录在哪」。
//!
//! 拆成两个 crate 时出现了唯一一条跨团依赖：`log`（会话线程侧）需要
//! `profile_dir`，而它属于持久化侧。如果让它依赖持久化层，就会出现
//! 「**为了知道日志写哪儿，会话线程要拖进 SQLite**」——依赖方向反了。
//!
//! 所以把这条规则提到两者**之下**：`term-paths` 只依赖 `dirs`，
//! `term-profile` 与 `term-io` 都依赖它，彼此不依赖。
//!
//! # 为什么一个函数就够
//!
//! 其余路径都是「profile 目录 + 一个文件名」，由各自的 crate 拼
//! （`term_profile::persist::sessions_path` 等）。这里只回答目录，
//! 不回答「目录里有什么」——后者每加一个文件就要改这个 crate，
//! 而文件名是各模块自己的知识。
//!
//! # 没有历史包袱
//!
//! v0.0.1 尚未发布，没有需要保留的旧版配置：这里不做任何旧数据搬迁，
//! `startup_tidy` 只清理当前 profile 目录自己原子写留下的临时文件。

use std::io::Write;
use std::path::{Path, PathBuf};

/// 应用在平台配置目录下的子目录名。
///
/// 收进子目录，避免 macOS 上 `sessions.db` / `prefs.json` / `layout.json`
/// 和别的应用一起**平铺**在 `~/Library/Application Support/` 根下。
/// v0.0.1 尚未发布，旧位置的数据不需要搬迁——那份平铺配置直接丢弃。
const APP_DIR: &str = "WindTerm";

/// 首次启动「Choose Profiles Directory」写下的选择：一行绝对路径。
///
/// 它必须放在**选择之前就确定的位置**（平台配置目录/WindTerm），不能放进
/// 用户选中的 profile 目录里——否则下次启动还没读到它就算不出 profile 目录。
const CHOICE_FILE: &str = "profile-dir.txt";

/// profile 目录：会话库、保险库、偏好、布局、日志都在它下面。
///
/// 与 `sessions.db` / `vault.ztv` 同一个地方的原因很实际：用户要备份或整体搬走
/// 配置时，只有一个目录要处理。`WINDTERM_PROFILE_DIR` 因此也能把它们全部
/// 重定向到临时目录（测试用，也是「带一份便携配置」用的——macOS 上
/// `dirs::config_dir()` 忽略 `XDG_CONFIG_HOME`，所以覆盖必须显式）。
pub fn profile_dir() -> Option<PathBuf> {
    if let Ok(override_dir) = std::env::var("WINDTERM_PROFILE_DIR") {
        return Some(PathBuf::from(override_dir));
    }
    if let Some(chosen) = read_profile_dir_choice() {
        return Some(chosen);
    }
    default_profile_dir(platform_dir())
}

/// 平台配置目录 → 默认 profile 目录（只做「进一层子目录」这一件事）。
///
/// 单独成函数是为了让「默认路径必须收进子目录」这条策略可被**不读用户配置**
/// 地单测：真实 `profile_dir()` 会先读 `profile-dir.txt`，用户那份选择文件
/// 不该被测试碰，也不该让测试失败。
fn default_profile_dir(platform: Option<PathBuf>) -> Option<PathBuf> {
    Some(platform?.join(APP_DIR))
}

/// 首次启动的目录选择是否已经做过。
///
/// 环境变量覆盖也算「做过」：测试与便携模式用它重定向 profile 目录，不该再弹
/// 一次首次启动对话框。
pub fn has_profile_dir_choice() -> bool {
    std::env::var_os("WINDTERM_PROFILE_DIR").is_some()
        || choice_file()
            .is_some_and(|p| std::fs::read_to_string(p).is_ok_and(|s| !s.trim().is_empty()))
}

/// 读出用户选中的 profile 目录（不含首尾空白的空行视为没选）。
pub fn read_profile_dir_choice() -> Option<PathBuf> {
    read_choice_from(&choice_file()?)
}

/// 路径无关形态：单测直接拿自己的标记文件读，不必改全局配置目录。
///
/// `lines()` 同时接受 `\n` 与 `\r\n`；`PathBuf::from(&str)` 在 Windows 上把
/// `C:\...` 的反斜杠原样还原，不会把盘符或目录分隔符吃掉。
fn read_choice_from(file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| PathBuf::from(line))
}

/// 落下用户选中的 profile 目录。先写临时名再改名，中途失败不留下半截选择。
pub fn write_profile_dir_choice(dir: &Path) -> bool {
    let Some(file) = choice_file() else {
        return false;
    };
    write_choice_to(&file, dir)
}

fn choice_file() -> Option<PathBuf> {
    Some(platform_dir()?.join(APP_DIR).join(CHOICE_FILE))
}

fn write_choice_to(file: &Path, dir: &Path) -> bool {
    let Some(parent) = file.parent() else {
        return false;
    };
    // 标记里必须是绝对路径：相对路径会在「换了工作目录再启动」时指向另一处，
    // 用户以为选好了，下次却落到别人的目录里（Windows 上 `HOME` 常常没设，
    // 早先「用户目录」档退化成 "."，正是这种事故）。
    if !dir.is_absolute() {
        return false;
    }
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let tmp = file.with_extension("tmp");
    let line = format!("{}\n", dir.to_string_lossy());
    // 只 rename 不 fsync 时，断电可能把这份选择还原成上一版（或空文件）——
    // 而它决定整个 profile 目录在哪，丢了会把用户带到错误的配置目录。
    //
    // 刷盘必须用**可写句柄**：Windows 的 FlushFileBuffers 要求 GENERIC_WRITE，
    // `File::open`（只读）句柄上的 sync_all 会返回 AccessDenied。早先这里
    // `std::fs::write` 之后重新只读打开刷盘，Windows 上必失败 → UI 报
    // 「Failed to save the profile directory choice」，选择永远存不下来。
    if write_and_sync(&tmp, line.as_bytes()).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    if replace_file(&tmp, file).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    sync_parent_dir(file)
}

/// 用可写句柄写临时文件并刷盘（Windows 上只读句柄刷盘必失败，见上文）。
fn write_and_sync(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// 把临时文件替换到 `target`，**目标已存在也必须成功**。
///
/// 先试普通 rename：同目录 rename 是原子替换，Windows 上标准库走
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`，普通文件同样能覆盖。兜底分支只在
/// Windows 上编译，处理「替换被 ACL / 占用拒绝」的情形：先把旧目标**复制**到
/// 同目录唯一备份名（原件不动），删掉旧目标再 rename；任一步失败都把原件恢复，
/// 恢复不了就把备份留在原地并报错——绝不假装成功，也不留下半截选择。
pub fn replace_file(tmp: &Path, target: &Path) -> std::io::Result<()> {
    match std::fs::rename(tmp, target) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(first) if target.is_file() => {
            let backup = unique_backup_path(target);
            // 复制失败时返回第一次 rename 的错误，临时文件仍由调用方清理。
            std::fs::copy(target, &backup).map_err(|_| first)?;
            match std::fs::remove_file(target).and_then(|()| std::fs::rename(tmp, target)) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&backup);
                    Ok(())
                }
                Err(retry) => {
                    if std::fs::rename(&backup, target).is_err() {
                        eprintln!(
                            "· 无法恢复 {}，原文件完整副本在 {}",
                            target.display(),
                            backup.display()
                        );
                    }
                    Err(retry)
                }
            }
        }
        Err(err) => Err(err),
    }
}

/// Windows 兜底用的同目录备份名：同目录 rename 才是原子的，名字带 pid +
/// 纳秒 + 序号，避免两个进程 / 两次重试互相踩。
#[cfg(windows)]
fn unique_backup_path(target: &Path) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    target.with_file_name(format!(
        ".{name}.bak-{}-{nanos}-{seq}",
        std::process::id()
    ))
}

/// rename 改的是目录项，也要刷盘才耐断电。Windows 没有可移植的目录 fsync
/// （选择文件在平台用户目录下，靠系统自身元数据语义），按成功处理。
#[cfg(unix)]
fn sync_parent_dir(file: &Path) -> bool {
    file.parent()
        .and_then(|parent| std::fs::File::open(parent).ok())
        .and_then(|dir| dir.sync_all().ok())
        .is_some()
}

#[cfg(not(unix))]
fn sync_parent_dir(_file: &Path) -> bool {
    true
}

/// 平台配置目录（`profile_dir` 的**上一级**）：选择文件固定写在这里，
/// 因为选中 profile 目录之前还不知道它会在哪。
fn platform_dir() -> Option<PathBuf> {
    dirs::config_dir().or_else(|| home_dir().map(|h| h.join(".config")))
}

/// 家目录的跨平台入口（Windows 没有 `HOME`，只有 `USERPROFILE` / Known Folder）。
///
/// 首次启动「用户目录」档与系统文件对话框的起点都靠它；早先直接读 `HOME`
/// 的实现在 Windows 上会退化成相对路径 "."，于是选出来的 profile 目录也是
/// 相对的，标记文件按 CWD 解析——用户换了工作目录启动就找不到自己的配置。
/// 这里只做转发，让「家目录怎么算」只有一个真相源（`dirs`）。
pub fn home_dir() -> Option<PathBuf> {
    dirs::home_dir()
}

/// 一次启动期整理的结果：清掉几个原子写残留的临时文件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tidy {
    pub cleaned: usize,
}

/// 启动期一次性整理：只清当前 profile 目录里原子写残留的临时文件。
///
/// 清理只认 `.xxx.tmp-…` 这个我们自己的前缀，且只删**一小时前**的——
/// 正在写的另一个实例还在用它的临时文件。旧版平铺配置不做任何搬迁：
/// v0.0.1 尚未发布，那些文件不是需要保留的用户数据。
///
/// `WINDTERM_PROFILE_DIR` 在场时整体跳过：测试、截图与便携模式都用它指向
/// 一次性目录，那些场合不该往真实目录里写。
pub fn startup_tidy() -> Tidy {
    if std::env::var_os("WINDTERM_PROFILE_DIR").is_some() {
        return Tidy::default();
    }
    let Some(target) = profile_dir() else {
        return Tidy::default();
    };
    let cleaned = clean_between(&target, std::time::Duration::from_secs(3600));
    Tidy { cleaned }
}

/// 原子写残留的**完整前缀**白名单：`.<文件名>.tmp-`。
///
/// 只认这四个，不按「所有 `.xxx.tmp-`」批量删——宽口径会误删同目录里
/// 别的应用或别的文件正在写的中间产物。
const TMP_PREFIXES: &[&str] = &[
    ".layout.json.tmp-",
    ".prefs.json.tmp-",
    ".sessions.db.tmp-",
    ".vault.ztv.tmp-",
];

/// 这个文件名是不是我们自己原子写留下的中间产物。
fn is_own_temp(name: &str) -> bool {
    TMP_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// 删掉 `dir` 里超过 `min_age` 的自有残留（见 [`is_own_temp`]）。
///
/// 判据只看文件名与年龄，不看内容——它们是原子写的中间产物，不是用户数据。
/// 年龄下限是为了不误删另一个实例正在写的那一份。
fn clean_between(dir: &std::path::Path, min_age: std::time::Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_own_temp(&name) {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= min_age);
        if old_enough && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 脚本库目录：`profile_dir()/scripts`。
///
/// 新建脚本默认落这里，而不是工作目录——否则从任何 CWD 启动，「新建脚本」都会
/// 写进一个随启动目录漂移的地方，用户第二次就找不到自己的脚本了。目录本身按需
/// 创建（`script_run::save_source` 写之前 `create_dir_all`），这里只回答路径。
pub fn scripts_dir() -> Option<PathBuf> {
    Some(profile_dir()?.join("scripts"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 环境变量是全进程共享的，所以所有读写 `WINDTERM_PROFILE_DIR` 的用例都要
    /// 串起来跑——用一把**模块级**锁把「设 → 读 → 还原」包住，否则并发的两条
    /// 用例会互相看见对方的目录（早先每个用例各持一把锁，等于没锁）。
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_profile_dir<F: FnOnce()>(dir: &str, check: F) {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var("WINDTERM_PROFILE_DIR").ok();
        std::env::set_var("WINDTERM_PROFILE_DIR", dir);
        check();
        match previous {
            Some(v) => std::env::set_var("WINDTERM_PROFILE_DIR", v),
            None => std::env::remove_var("WINDTERM_PROFILE_DIR"),
        }
    }

    #[test]
    fn the_override_wins_over_the_platform_config_dir() {
        with_profile_dir("/tmp/term-paths-probe", || {
            let got = profile_dir();
            assert_eq!(got.as_deref(), Some(std::path::Path::new("/tmp/term-paths-probe")));
        });
    }

    #[test]
    fn a_written_profile_dir_choice_round_trips() {
        let root = std::env::temp_dir().join(format!(
            "term-paths-choice-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let file = root.join(APP_DIR).join(CHOICE_FILE);
        // 用 temp_dir() 拼路径：Windows 上自然带盘符与反斜杠，Unix 上仍是合法
        // 绝对路径，一条用例同时覆盖两种分隔符的往返。
        let chosen = std::env::temp_dir().join("my-wind-profile").join(".wind");
        assert!(write_choice_to(&file, &chosen));
        assert_eq!(read_choice_from(&file), Some(chosen.clone()), "写进去要能读回同一条路径");
        let read = std::fs::read_to_string(&file).unwrap();
        assert_eq!(read, format!("{}\n", chosen.to_string_lossy()));
        #[cfg(windows)]
        {
            assert!(chosen.is_absolute(), "Windows 路径必须带盘符");
            assert!(read.contains('\\'), "反斜杠不能被转义或丢掉：{read}");
        }

        // 二次选择（标记文件已存在）必须覆盖成新值，且不留下临时文件。
        let again = std::env::temp_dir().join("my-other-wind-profile").join(".wind");
        assert!(write_choice_to(&file, &again), "目标已存在时也要写得进去");
        assert_eq!(read_choice_from(&file), Some(again));
        assert!(!file.with_extension("tmp").exists(), "原子写不许留下半截选择");

        // 相对路径不许落盘：换了 CWD 启动会指向别处。
        assert!(!write_choice_to(&file, Path::new(".wind")));
        assert_eq!(read_choice_from(&file).unwrap().file_name().and_then(|n| n.to_str()), Some(".wind"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn scripts_dir_sits_under_the_profile_dir() {
        with_profile_dir("/tmp/term-paths-scripts-probe", || {
            let got = scripts_dir();
            assert_eq!(
                got.as_deref(),
                Some(std::path::Path::new("/tmp/term-paths-scripts-probe/scripts"))
            );
        });
    }

    /// 没覆盖时，默认目录必须是平台配置目录**下的子目录**。
    ///
    /// 这条钉的是 2026-11-18 的收口：此前 `profile_dir()` 直接返回
    /// `dirs::config_dir()`，`sessions.db` 等被平铺进
    /// `~/Library/Application Support/` 根（和别的应用抢目录）。
    #[test]
    fn the_default_profile_dir_sits_under_the_app_subfolder() {
        // 注入一个假的平台配置根，不读 `WINDTERM_PROFILE_DIR`、不读用户的
        // `profile-dir.txt`：这条用例钉的是「默认路径进一层子目录」这条策略，
        // 而不是用户此刻选了哪条 profile。于是无环境覆盖的 `cargo test` 也稳定。
        let platform = PathBuf::from("/tmp/term-paths-default-root");
        let dir = default_profile_dir(Some(platform.clone())).expect("假根目录可解析");
        assert_eq!(dir, platform.join(APP_DIR));
        assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some(APP_DIR));
        assert_eq!(dir.parent(), Some(platform.as_path()));
        assert_eq!(default_profile_dir(None), None);
        // Windows 上没有 HOME：家目录必须来自 dirs（USERPROFILE），绝不能
        // 因为读不到 HOME 就退回相对路径，把首次目录选择带偏。
        #[cfg(windows)]
        {
            let home = home_dir().expect("Windows 必须能拿到家目录");
            assert!(home.is_absolute() && home.is_dir(), "家目录 {home:?} 不可用");
        }
    }

    /// 每个用例一个独立临时目录。
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "term-paths-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("时钟")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    /// 清理只认我们自己写的临时名，且只删够老的。
    #[test]
    fn cleanup_removes_only_our_tmp_leftovers() {
        let dir = scratch("clean");
        std::fs::write(dir.join(".layout.json.tmp-1-2-3"), b"x").expect("写残留");
        std::fs::write(dir.join("sessions.db"), b"db").expect("写库");
        std::fs::write(dir.join(".DS_Store"), b"x").expect("写杂物");
        // 不在白名单里的 `.xxx.tmp-` 与已废弃的 `.xxx.migrating` 都不许动。
        std::fs::write(dir.join(".foreign-config.tmp-1-2-3"), b"x").expect("写别人的临时文件");
        std::fs::write(dir.join(".sessions.db-shm.migrating"), b"x").expect("写旧搬迁残留");

        // 年龄下限给 0：等价于「全都算老」。
        assert_eq!(clean_between(&dir, std::time::Duration::ZERO), 1);
        assert!(!dir.join(".layout.json.tmp-1-2-3").exists(), "残留该被删掉");
        assert!(dir.join("sessions.db").is_file(), "用户数据不许动");
        assert!(dir.join(".DS_Store").is_file(), "不是我们的临时名，不许动");
        assert!(
            dir.join(".foreign-config.tmp-1-2-3").is_file(),
            "别的应用的临时文件不许动"
        );
        assert!(
            dir.join(".sessions.db-shm.migrating").is_file(),
            "搬迁已删除，.migrating 不再是我们的残留"
        );

        // 替换原语本身：目标已存在也要落盘，且临时文件被消费掉。
        let tmp_new = dir.join("replace.tmp");
        let target = dir.join("replace.txt");
        std::fs::write(&tmp_new, b"fresh").expect("写临时文件");
        std::fs::write(&target, b"old").expect("写旧目标");
        replace_file(&tmp_new, &target).expect("覆盖已存在的目标");
        assert_eq!(std::fs::read(&target).unwrap(), b"fresh");
        assert!(!tmp_new.exists(), "rename 后临时文件不该还在");
    }

    /// 一小时内写过的不删——可能是另一个实例正在写的文件。
    #[test]
    fn cleanup_keeps_fresh_temp_files() {
        let dir = scratch("clean-fresh");
        std::fs::write(dir.join(".prefs.json.tmp-9-9-9"), b"x").expect("写残留");

        let removed = clean_between(&dir, std::time::Duration::from_secs(3600));

        assert_eq!(removed, 0);
        assert!(dir.join(".prefs.json.tmp-9-9-9").is_file());
    }
}
