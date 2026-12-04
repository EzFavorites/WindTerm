//! 夹具自身的护栏：环境变量还原、临时目录唯一、串行写盘稳定。
//!
//! 从 `lifecycle_test_support.rs` 外挂出来，是**门禁逼的**：那个文件已经贴着
//! 4j 的 500 代码行上限（2026-12-05 实测 564），测试留在里面会让它超限。本仓
//! 处理这类「夹具文件长胖」的标准做法就是 `#[path]` 外挂，`tab_drop_tests.rs`
//! 与 `*_tests.rs` 那十几份都是同一个理由。
//!
//! 这里测的全是**夹具自己的**行为，不是产品行为——所以断言里不出现任何业务
//! 字段，只看环境变量与目录。

use super::*;

/// 夹具内必须指向一次性目录，出场后不能仍指向它。
///
/// **不要拿「调用前的值」当基线**：环境变量是全进程共享的，调用前那一刻的值
/// 可能属于另一条正在跑（甚至已经跑完）的用例——那个值是在锁外读的，读到的
/// 只是别人的中间态。夹具真正的语义是「恢复成**拿锁时**的值」，那个值只有
/// 持锁者自己知道，外部断言不该猜它。能断言的是：进场指向一个目录、出场不再
/// 指向那个目录。
#[test]
fn the_profile_env_points_into_the_sandbox_only_while_inside() {
    let inside = with_temp_profile(|| std::env::var("WINDTERM_PROFILE_DIR").ok());
    let inside = inside.expect("夹具内必须能读到变量");
    let after = std::env::var("WINDTERM_PROFILE_DIR").ok();
    assert_ne!(
        Some(inside),
        after,
        "出场之后不能仍指向夹具目录——否则就是没还原（目录已被删除）"
    );
}

/// panic 之后同样要还原。
///
/// 这条测的是**夹具自己的**缺陷：2026-12-05 之前还原动作写在 `check()` 之后，
/// `check()` 一 panic 就整段跳过，进程级变量永久指向那条用例的残留目录。
/// 用一个真的 panic 去验，比读代码「看起来修了」可靠。
#[test]
fn the_profile_env_is_restored_after_the_case_panics() {
    let inside = std::cell::RefCell::new(None::<String>);

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_temp_profile(|| {
            *inside.borrow_mut() = std::env::var("WINDTERM_PROFILE_DIR").ok();
            panic!("用例内部炸了");
        });
    }));

    assert!(outcome.is_err(), "前提：闭包确实 panic 了");
    let seen = inside.borrow().clone().expect("panic 之前已经读到夹具目录");
    assert_ne!(
        Some(seen),
        std::env::var("WINDTERM_PROFILE_DIR").ok(),
        "panic 之后不能仍指向夹具目录"
    );
}

/// 不同的闭包返回类型**必须**拿到不同的目录名。
///
/// `with_temp_profile` 是泛型函数，序号是函数体内的 `static`。曾经怀疑
/// 「函数内 static 会按 monomorphization 各生成一份，于是 `T = ()` 与
/// `T = String` 各自从 0 编号、撞进同一个临时目录」。实测**不成立**：
/// 不依赖类型参数的函数内 `static` 是共享一份的。这条断言把「目录名唯一」
/// 钉成可执行判据，同时也把那次排查的结论留在代码里，省得下一个人再猜。
#[test]
fn each_instantiation_gets_a_distinct_directory() {
    let slot = std::cell::RefCell::new(String::new());
    // 实例 1：闭包返回 `()`。
    with_temp_profile(|| {
        *slot.borrow_mut() = std::env::var("WINDTERM_PROFILE_DIR").unwrap_or_default();
    });
    // 实例 2：闭包返回 `String`。
    let second = with_temp_profile(|| std::env::var("WINDTERM_PROFILE_DIR").unwrap_or_default());

    assert!(
        !slot.borrow().is_empty() && !second.is_empty(),
        "两边都必须设了变量"
    );
    assert_ne!(
        *slot.borrow(),
        second,
        "两个 monomorphization 拿到了同一个临时目录：序号 static 应在模块级，不在函数体内"
    );
}

/// 串行压力：同一条「进夹具 → 写 prefs」重复 60 轮，必须一轮都不失败。
///
/// 用来区分「并发干扰」与「这条路径本身就不稳」：夹具持着全局锁、目录唯一、
/// 临时文件名唯一，串行下若仍会偶发失败，问题就在文件系统或写盘原语，
/// 而不在任何并行用例身上。60 轮约 0.4 秒，不至于拖慢全仓。
#[test]
fn repeated_sandboxed_writes_never_fail_in_sequence() {
    for round in 0..60 {
        with_temp_profile(|| {
            let mut prefs = term_profile::prefs::Prefs::default();
            prefs.language = format!("r{round}");
            assert!(
                term_profile::prefs::save(&prefs),
                "第 {round} 轮写盘失败：{:?}",
                term_profile::prefs::last_save_error()
            );
        });
    }
}
