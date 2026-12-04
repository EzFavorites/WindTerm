//! `with_temp_profile` 的还原动作：兜住 panic，也兜住「忘了还原」。
//!
//! 从 `lifecycle_test_support.rs` 外挂出来是**门禁逼的**：那个文件贴着 4j 的
//! 500 代码行上限，加进这个 guard 就顶到 500 整，余量为零。本仓处理「夹具文件
//! 长胖」的标准做法是 `#[path]` 外挂（`*_tests.rs` 那十几份都是同一理由）。
//!
//! # 为什么还原必须在 `Drop` 里
//!
//! 2026-12-05 之前写的是「`check()` 之后顺序执行还原」。那样 `check()` 一旦
//! panic（断言失败、`unwrap` 落空——测试里最常见的事），还原与删目录两行都被
//! 跳过，而 `MutexGuard` 却随 unwinding 正常释放：`WINDTERM_PROFILE_DIR` 从此
//! **永久指向那条用例的残留目录**，后续不带夹具、直接读环境的用例读到的是
//! 别人的脏目录。这是能从代码直接读出来的缺陷，不需要复现就能判定。
//!
//! # 字段顺序不是随意排的
//!
//! `_lock` 是结构体字段，字段 drop 发生在本结构体 `Drop::drop` **之后**。
//! 所以「恢复变量 + 删目录」仍在锁内完成，不会出现「刚恢复一半就被另一个线程
//! 抢到锁」的窗口。把 `_lock` 换成函数里的局部 `_guard` 就会丢掉这个保证。

use std::path::PathBuf;
use std::sync::MutexGuard;

/// `with_temp_profile` 的还原守卫。
pub(in crate::ui) struct ProfileEnvGuard {
    dir: PathBuf,
    previous: Option<String>,
    /// 只为了拖到本结构体之后才释放（见文件头的字段顺序说明）。
    _lock: MutexGuard<'static, ()>,
}

impl ProfileEnvGuard {
    /// `lock` 必须是**已经持有**的 `PROFILE_ENV_LOCK`——本类型不负责加锁，
    /// 只负责「在锁内把环境恢复回去」。构造函数收 `MutexGuard` 而不是在 `Drop`
    /// 里再锁一次：`Mutex` 不可重入，那样会自锁。
    pub(in crate::ui) fn new(
        dir: PathBuf,
        previous: Option<String>,
        lock: MutexGuard<'static, ()>,
    ) -> Self {
        Self {
            dir,
            previous,
            _lock: lock,
        }
    }
}

impl Drop for ProfileEnvGuard {
    fn drop(&mut self) {
        match self.previous.as_deref() {
            Some(value) => std::env::set_var("WINDTERM_PROFILE_DIR", value),
            None => std::env::remove_var("WINDTERM_PROFILE_DIR"),
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
