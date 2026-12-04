//! DECSCUSR（`CSI Ps SP q`）在内核层的**真实边界**。
//!
//! `terminal-refactor-06-open-issues.md` 曾把「DECSCUSR 7..9（hollow block）」
//! 登记为债务，措辞是「上游未实现 hollow block，发了会被忽略」。2026-12 逐层
//! 核实后**推翻了这个判断**——真实情况是三处各有一半，谁也不是「缺失」：
//!
//! 1. **规范**：xterm-ctlseqs / VT520 的 DECSCUSR 只定义 `Ps = 0..6`
//!    （0 用户默认 / 1 闪块 / 2 实块 / 3 闪下划线 / 4 实下划线 / 5 闪竖线 /
//!    6 实竖线）。`7..9` **不是标准参数**——xterm ctlseqs 原文、Microsoft
//!    控制台 VT 序列文档、ansicode 参数表三处一致。所以「7..9 应该生效」
//!    这个前提本身不成立，谈不上「上游欠我们一个形状」。
//!
//! 2. **vte 0.15 的 parser**（`vte-0.15.0/src/ansi.rs` 的 `('q', [b' '])` 分支）
//!    照规范写：`_ => { unhandled!(); return; }`。`unhandled!()` 只打一条
//!    `debug!` 日志，且此时 CSI 的参数与 final byte 已被 parser 完整消费——
//!    **不会有一个字节漏进网格**。这是「无害忽略」，不是「解析失败」。
//!
//! 3. **`HollowBlock` 并不缺**：`vte::ansi::CursorShape` 有它，本仓
//!    `term_core::grid::CursorShape` 也有它；`mapping.rs::map_cursor` 给了独立
//!    分支（不是 wildcard 兜底），`caret.rs` 有 `rect_stroke` 绘制分支。它在
//!    **配置**路径上是活的（`caretStyle = 2`，设置页叫「Rectangle」），只是
//!    DECSCUSR 这条路上到不了它。
//!
//! 因此给 vte 打补丁加一个 `7 | 8 => Some(HollowBlock)` 的唯一效果，是让
//! `Snapshot.cursor_kind` 多取到一个值——而该字段在 UI 层**按产品决策零消费**
//! （`view.rs::paint_cursor` 写得很明确：「形状只认配置，不认远端的 DECSCUSR」，
//! 理由是原版 WindTerm 把光标外观归到 `window.caretStyle` 会话属性）。
//! 收益为零，代价是把 parser 也拖进 `vendor/` 维护。**结论：不做。**
//!
//! 这个文件不是「补功能」，是把上面这些边界钉成断言：将来有人给 vte 开了
//! 7..9、或者某次 `cargo update` 让 CSI 序列漏字符进网格，这里会红。
//!
//! 附带钉住的一个事实：DECSCUSR `0` 走的是 `cursor_style = None`，而
//! `Term::cursor_style()` 会 `unwrap_or(config.default_cursor_style)` 回退。
//! 本仓从未把 UI 的 `caretStyle` 写进 `Term` 的 config，所以这个「默认」恒为
//! `CursorStyle::default()` = 实心块。即**内核默认形状与 UI 配置是两套真相**——
//! 这也正是「UI 不消费 `cursor_kind`」不会造成可见错位的原因。

use term_screen::{CursorKind, Screen};

/// DECSCUSR `0..6` 的映射必须与规范表逐项一致。
///
/// 缺 `0` 和 `4` 是历史缺口：金样本夹具 `cursor-shape-visibility` 只走过
/// 1/2/3/5/6，`0`（复位）和 `4`（实心下划线）从未被任何测试钉过。
#[test]
fn decscusr_0_to_6_matches_the_spec_table() {
    // 规范表：0 用户默认、1/2 块、3/4 下划线、5/6 竖线。
    // `0` 落在「用户默认」上，而本仓的 `config.default_cursor_style` 是
    // `CursorStyle::default()`（实心块），所以表现为 `Block`。
    let table: [(u8, CursorKind); 7] = [
        (0, CursorKind::Block),
        (1, CursorKind::Block),
        (2, CursorKind::Block),
        (3, CursorKind::Underline),
        (4, CursorKind::Underline),
        (5, CursorKind::Beam),
        (6, CursorKind::Beam),
    ];
    for (ps, want) in table {
        let mut s = Screen::new(20, 4, 100);
        s.feed(format!("\x1b[{ps} q").as_bytes());
        assert_eq!(
            s.snapshot().cursor_kind,
            want,
            "DECSCUSR {ps} 应映射到 {want:?}"
        );
    }
}

/// 不带参数的 `CSI SP q` 等价于 `Ps = 0`，即复位到默认形状。
///
/// vte 的 `next_param_or(0)` 对空参数返回 0（`Some(&[param, ..]) if param != 0`
/// 这一守卫把空参数当成 0），随后 `0 => None` → 上游回退到 config 默认。
#[test]
fn decscusr_without_a_parameter_resets_to_the_default() {
    let mut s = Screen::new(20, 4, 100);
    s.feed(b"\x1b[6 q"); // 先离开默认值，否则「复位」看不出来
    assert_eq!(s.snapshot().cursor_kind, CursorKind::Beam);

    s.feed(b"\x1b[ q"); // 无参数
    assert_eq!(
        s.snapshot().cursor_kind,
        CursorKind::Block,
        "无参数 = Ps 0 = 复位到默认（本仓 config 默认是实心块）"
    );

    s.feed(b"\x1b[6 q");
    s.feed(b"\x1b[0 q"); // 显式 0，与无参数同义
    assert_eq!(s.snapshot().cursor_kind, CursorKind::Block);
}

/// `7..9` 被丢弃，且**不改变已有形状**——沿用上一次收到的值。
///
/// 这三档不是 xterm 规范参数（见文件头），vte 走 `_ => { unhandled!(); return; }`。
/// 关键断言是第三个：`HollowBlock` 在这条路上**不可达**。
#[test]
fn decscusr_7_to_9_is_ignored_and_never_reaches_hollow_block() {
    let mut s = Screen::new(20, 4, 100);
    s.feed(b"\x1b[6 q");
    let before = s.snapshot().cursor_kind;
    assert_eq!(before, CursorKind::Beam, "前提：先把形状设成非默认值");

    for ps in [7u8, 8, 9] {
        s.feed(format!("\x1b[{ps} q").as_bytes());
        let now = s.snapshot().cursor_kind;
        assert_eq!(
            now, before,
            "DECSCUSR {ps} 不被规范定义，应当被忽略并沿用上一次的形状"
        );
        assert_ne!(
            now,
            CursorKind::HollowBlock,
            "DECSCUSR 到不了 hollow block——它只有配置路径（caretStyle = 2）能到"
        );
    }
}

/// CSI 序列被 parser 完整消费：一个可打印字节都不能落进网格。
///
/// 这是「无害忽略」的判据。若哪天 vte 把中间字节当普通字符吐出来（或我们的
/// `feed` 在分片处切断序列），网格里会出现 `q`、`9`、`[` 之类的残字。
#[test]
fn cursor_sequences_leak_no_printable_bytes_into_the_grid() {
    let mut s = Screen::new(20, 4, 100);
    for ps in 0u8..=9 {
        s.feed(format!("\x1b[{ps} q").as_bytes());
    }
    // 再叠一条不带参数的、以及 DECTCEM 的显隐——测试里最容易漏掉「同一条
    // CSI 的另一种拼法」。
    s.feed(b"\x1b[ q\x1b[?25l\x1b[?25h");

    assert_eq!(
        s.total_chars(),
        0,
        "CSI 序列不能产生可打印字符；非零说明有字节漏进网格：{:?}",
        s.copy_all_visible()
    );
    assert!(
        s.copy_all_visible().trim().is_empty(),
        "可见区应当仍是空白，实际：{:?}",
        s.copy_all_visible()
    );
}
