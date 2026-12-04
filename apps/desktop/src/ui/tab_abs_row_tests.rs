//! `Tab::cursor_abs_row` 的换算基准：必须是 `scroll_base()`，不能只加 `history`。
//!
//! # 为什么值得单独一条
//!
//! 这个方法喂给四个消费者：键盘漏斗记「命令写在哪一行」（`pane.rs`）、
//! 回车的命令行锚点（`tab.rs` 两处）、以及**折叠族**（`ui/effects/fold.rs`
//! 判「光标落在哪个命令块里」）。它算错就是整列命令块的边界算错——用户能
//! 直接看见折叠头部贴到了错的命令上。
//!
//! # 为什么以前看不出错
//!
//! 未封顶时 `base` 恒为 0，`history + grid` 与 `scroll_base + grid` 数值相同。
//! 只有 scrollback 跑满 `history_size` 之后 `base` 才开始推进，两者才分叉。
//! 所以这条测试必须**手工构造封顶后的快照**（`base != 0`）才测得到东西；
//! 靠真实 PTY 喂数据要把 `history_size` 跑满，代价太高。
//!
//! 这是 U6（侧表 `base` 不推进）漏下的一处换算，与 `pane.rs` 的行号列宽、
//! `margin.rs` 的折叠头判定属于同一类错法。

use crate::ui::lifecycle_test_support::{fake_tab, with_temp_profile, CloseCount};

use super::Tab;

/// 封顶之后：`base` 推进了 9 万行，`history` 停在 1 万行的上限。
///
/// 光标在屏内第 3 行 → 绝对行号应当是 `90000 + 10000 + 3 = 100003`。
/// 旧写法 `history + grid` 只会得到 `10003`，少了一位数字。
#[test]
fn cursor_abs_row_counts_from_the_scroll_base_once_the_history_is_capped() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let pool = std::sync::Arc::new(term_session::SessionPool::new());
        let closes = CloseCount::default();
        let mut tab: Tab = fake_tab(&pool, &ctx, 0, &closes);

        // 造出「已封顶」的快照：这两格只有内核会写，测试直接给。
        tab.snapshot.base = 90_000;
        tab.snapshot.history = 10_000;
        tab.snapshot.rows = 24;
        tab.snapshot.cursor = (3, 0);

        let abs = tab
            .cursor_abs_row()
            .expect("非负绝对行号")
            .get();

        assert_eq!(
            abs, 100_003,
            "光标绝对行必须是 scroll_base(90000+10000) + grid(3)"
        );
        assert_ne!(
            abs, 10_003,
            "只加 history 会算成 10003——把滚动历史整个丢掉，正是 U6 的错法"
        );
    });
}

/// 光标行越界（resize / 恢复的中间态）时夹进本屏行数，仍然按 `scroll_base` 算。
///
/// 夹取是必需的行为：`cursor.0` 可能指到比 `rows` 更远的地方，不夹会让绝对行
/// 落到内容之外，折叠块凭空多一段。这条顺带钉住「夹取之后基准不变」。
#[test]
fn cursor_abs_row_clamps_the_grid_row_and_keeps_the_base() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let pool = std::sync::Arc::new(term_session::SessionPool::new());
        let closes = CloseCount::default();
        let mut tab: Tab = fake_tab(&pool, &ctx, 0, &closes);

        tab.snapshot.base = 5_000;
        tab.snapshot.history = 1_000;
        tab.snapshot.rows = 10;
        tab.snapshot.cursor = (99, 0); // 越界：应当夹到 rows - 1 = 9

        let abs = tab.cursor_abs_row().expect("非负绝对行号").get();
        assert_eq!(abs, 6_009, "scroll_base(6000) + 夹取后的行号(9)");
    });
}
