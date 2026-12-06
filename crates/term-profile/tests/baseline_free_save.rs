//! 无基线 save 的 TOCTOU 回归护栏（`prefs::save_to_checked`）。
//!
//! `save_to_checked` 的实例级冲突检查用 `Prefs::expected_fingerprint`，无基线
//! （`Prefs::default()`，从没 load 过）时按设计跳过。但原子写那一层曾拿
//! `read_disk` 刚读到的指纹当 expected，无基线时它非空，二次比对照样生效——
//! 「读盘 → 原子写」之间任何一个写者都会让无基线调用方收到虚假 `Conflict`。
//! 修复把同一份基线一路传下去，两处口径一致。
//!
//! 这条测试造一个写者线程，在**明确指定的目录**里反复改 `prefs.json`。目录
//! 用参数传进去，绝不读进程级 `WINDTERM_PROFILE_DIR`——后者在并行测试下属于
//! 别的用例，往里写等于自己制造竞态、污染别人（写这条测试时踩过一次）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// 造一个写者：只写 `dir`，不读环境变量。
fn start_writer(dir: PathBuf, stop: Arc<AtomicBool>, count: Arc<AtomicUsize>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let path = dir.join(term_profile::prefs::PREFS_FILE);
        let mut i = 0u64;
        while !stop.load(Ordering::Relaxed) {
            let body: &[u8] = if i.is_multiple_of(2) {
                br#"{"language":"en"}"#
            } else {
                br#"{"language":"zh-CN"}"#
            };
            if std::fs::write(&path, body).is_ok() {
                count.fetch_add(1, Ordering::Relaxed);
            }
            i += 1;
        }
    })
}

fn sandbox_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "windterm-prefs-baseline-test-{}-{}-{}",
        std::process::id(),
        tag,
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 无基线 save：并发写者不能把第一次 save 变成虚假 Conflict。
#[test]
fn a_baseline_free_save_survives_a_concurrent_writer() {
    let dir = sandbox_dir("free");
    // 先落一份盘上文件：无基线时 `read_disk` 拿到 Some 指纹，
    // 才会走到那个曾经错误的二次比对分支。
    let path = dir.join(term_profile::prefs::PREFS_FILE);
    std::fs::write(&path, br#"{"language":"seed"}"#).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let writes = Arc::new(AtomicUsize::new(0));
    let writer = start_writer(dir.clone(), stop.clone(), writes.clone());

    let mut failures = Vec::new();
    for round in 0..60 {
        let mut prefs = term_profile::prefs::Prefs::default();
        prefs.language = format!("r{round}");
        if !term_profile::prefs::save_to_path(&path, &prefs) {
            failures.push((round, term_profile::prefs::last_save_error()));
        }
    }

    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();

    assert!(
        writes.load(Ordering::Relaxed) > 100,
        "写者没怎么写盘（{} 次），窗口无效",
        writes.load(Ordering::Relaxed)
    );
    assert!(
        failures.is_empty(),
        "无基线 save 不该被并发写者判 Conflict：失败 {} 次，前几条 {:?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 有基线 save：外部改动必须仍然判 Conflict（防止修复过头）。
#[test]
fn a_save_with_a_baseline_still_detects_an_external_change() {
    let dir = sandbox_dir("baseline");
    let path = dir.join(term_profile::prefs::PREFS_FILE);

    let mut prefs = term_profile::prefs::Prefs::default();
    prefs.language = "en".into();
    assert!(term_profile::prefs::save_to_path(&path, &prefs));

    std::fs::write(&path, br#"{"language":"zh-CN"}"#).unwrap();

    prefs.font_size = 20.0;
    assert!(
        !term_profile::prefs::save_to_path(&path, &prefs),
        "有基线时外部改动必须判冲突"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
