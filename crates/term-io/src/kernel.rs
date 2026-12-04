//! 内核外壳：把上游 `term_screen::Screen` 的 API 收成 supervisor 认识的那一副名字。
//!
//! # 为什么还留着一层外壳
//!
//! 阶段 5 删掉自研内核之后，这里**只剩一个实现**——但这一层不是过渡残骸，它做的是
//! **名字归一**，而且每一处差异都有具体理由：
//!
//! | 外壳 | `Screen` | 为什么要改名 |
//! |---|---|---|
//! | [`process`](UpstreamKernel::process) | `feed` | 「喂字节」在 supervisor 里与 `stamp_row` 配对出现，一对动词比 `feed`/`set_pending_time` 更好读 |
//! | [`snapshot`](UpstreamKernel::snapshot) | `to_grid_snapshot` | supervisor 拿的是「第几版快照」，`to_*` 那半截是实现细节 |
//! | [`take_replies`](UpstreamKernel::take_replies) | `take_replies` | 返回类型从 `String` 收成 `Vec<u8>`：应答要原样写回 PTY，中间不该多一次编码 |
//! | [`stamp_row`](UpstreamKernel::stamp_row) | `set_pending_time` | 上游没有「行记号」，时刻挂在待用槽上，由下一次 `feed` 消费 |
//!
//! 把这几处摊在 supervisor 里也能编过，但那会让「内核是谁」重新渗进监管线程——
//! 那正是重构开始时想消灭的东西。外壳薄到只有转发，一个判断都不许有；一旦这里
//! 出现 `if`，说明归一的位置选错了。
//!
//! # 为什么不是 trait
//!
//! 多实现时代它是 `trait Kernel`（自研 / 上游双实现）。自研内核删除后只剩一个
//! 实现，trait 就退化成「为了抽象而抽象」——保留它只会让下一个人以为还能再插一个
//! 内核进来，而实际上 `supervisor` 已经按上游的形状写死了（`RowMeta` 侧表直接建在
//! `Grid` 的行坐标上）。因此收成普通结构体。

use term_core::coords::ViewRange;
use term_core::grid::{GridSnapshot, ScreenImage};
use term_core::pixel::CellPixels;
use term_core::term_type::TerminalType;
use term_screen::Screen;

/// 唯一的内核实现：上游 `alacritty_terminal`，经 `term_screen` 收口。
pub struct UpstreamKernel {
    inner: Screen,
}

impl UpstreamKernel {
    pub fn new(inner: Screen) -> Self {
        Self { inner }
    }

    /// 按网格尺寸直造。省掉调用方「先造 `Screen` 再包一层」那一步——
    /// 而 `Screen` 是 `term-screen` 的类型，宿主不该为了开一个内核认识它。
    pub fn with_size(cols: usize, rows: usize, scrollback: usize) -> Self {
        Self::new(Screen::new(cols, rows, scrollback))
    }

    // 2026-11-30 审查：删掉 `name()` / `inner()` / `inner_mut()` 三个方法。
    // 前者的唯一读者是本文件的一个 assert（单内核时代「用的是哪个内核」已经
    // 不用问了）；后两者零调用方，而且把 `Screen` 从外壳漏出去——正好违反
    // 上面 `with_size` 那条「宿主不该为了用一个内核去认识 `Screen`」。

    /// 喂一段字节。
    pub fn process(&mut self, bytes: &[u8]) {
        // 时间戳由 `stamp_row` 单独传进来，这里不重复取钟。
        self.inner.feed(bytes);
    }

    /// 给当前行打到达时间戳（宿主在 `process` 之前调用）。
    pub fn stamp_row(&mut self, epoch_secs: u64) {
        // 上游没有「记号」概念，时间戳打点放在 `process` 之后的同步里。
        // 这里把时刻存进待用槽，`process` 会为新增行盖上它。
        self.inner.set_pending_time(epoch_secs);
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.inner.resize(cols, rows);
    }

    /// 单 cell 的物理像素（供 `CSI 14t` 文本区像素应答使用）。
    pub fn set_cell_pixels(&mut self, cell: CellPixels) {
        self.inner.set_cell_pixels(cell);
    }

    /// 应答颜色查询（`OSC 4 / 10 / 11`）用的调色板（宿主当前主题）。
    pub fn set_palette(&mut self, palette: term_core::theme::Palette) {
        self.inner.set_palette(palette);
    }

    pub fn cols(&self) -> usize {
        self.inner.cols()
    }

    pub fn rows(&self) -> usize {
        self.inner.rows()
    }

    /// 整屏快照。
    pub fn snapshot(&self, version: u64) -> GridSnapshot {
        self.inner.to_grid_snapshot(version)
    }

    /// 任意行窗口（负数 = 回看历史）。
    pub fn slice_view(&self, version: u64, view: ViewRange) -> ScreenImage {
        self.inner.slice_view(version, view)
    }

    /// 取走内核待写回 PTY 的应答字节（DA / DECRQM / DSR / CPR 等）。
    pub fn take_replies(&mut self) -> Vec<u8> {
        self.inner.take_replies().into_bytes()
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn clear_scrollback(&mut self) {
        self.inner.clear_scrollback();
    }

    pub fn clear_screen_and_scrollback(&mut self) {
        self.inner.clear_screen_and_scrollback();
    }

    /// 应答剪贴板读请求。
    pub fn answer_clipboard(&mut self, text: &str) {
        self.inner.answer_clipboard(text);
    }

    /// 累计响铃次数（单调，不消费）。
    pub fn bell_count(&self) -> u64 {
        self.inner.sink().bell_count()
    }

    /// 取走「内核请求宿主写剪贴板」的内容。
    pub fn take_clipboard_request(&mut self) -> Option<String> {
        self.inner.sink().take_clipboard_store()
    }

    /// 取走「内核请求宿主读剪贴板」的标记。
    pub fn take_clipboard_query(&mut self) -> bool {
        self.inner.sink().take_clipboard_query()
    }

    pub fn set_autowrap(&mut self, on: bool) {
        self.inner.set_autowrap(on);
    }

    pub fn autowrap(&self) -> bool {
        self.inner.autowrap()
    }

    /// DECSET 1：方向键发 `ESC O A` 还是 `ESC [ A`。
    pub fn set_application_cursor_keys(&mut self, on: bool) {
        self.inner.set_application_cursor_keys(on);
    }

    pub fn application_cursor_keys(&self) -> bool {
        self.inner.application_cursor_keys()
    }

    /// DECNKM：数字小键盘走转义还是字面字符。
    pub fn set_application_keypad_keys(&mut self, on: bool) {
        self.inner.set_application_keypad_keys(on);
    }

    pub fn application_keypad_keys(&self) -> bool {
        self.inner.application_keypad_keys()
    }

    pub fn set_term_type(&mut self, term: TerminalType) {
        self.inner.set_term_type(term);
    }

    pub fn term_type(&self) -> TerminalType {
        self.inner.term_type()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 外壳必须是**透明**的：同一批字节，经外壳与直接调 `Screen` 结果逐格一致。
    ///
    /// 这条守着「外壳里不许长出判断」——一旦有人在这里做归一以外的处理
    /// （裁剪、改写、补时间戳），两边的 `cells` 就会分叉。
    #[test]
    fn the_shell_is_transparent_for_the_grid() {
        let mut direct = Screen::new(20, 4, 10);
        direct.feed(b"hello\r\nworld");

        let mut wrapped = UpstreamKernel::new(Screen::new(20, 4, 10));
        wrapped.process(b"hello\r\nworld");

        let a = direct.to_grid_snapshot(7);
        let b = wrapped.snapshot(7);
        assert_eq!(a.cells, b.cells);
        assert_eq!(a.cursor, b.cursor);
        assert_eq!(a.version, b.version);
        assert_eq!(wrapped.cols(), 20);
        assert_eq!(wrapped.rows(), 4);
    }

    /// 原先靠字段读的几项，现在都是方法，且语义不变。
    #[test]
    fn mode_and_bell_are_reachable_as_methods() {
        let mut k = UpstreamKernel::new(Screen::new(20, 4, 10));
        assert!(k.autowrap());
        k.set_autowrap(false);
        assert!(!k.autowrap());

        let before = k.bell_count();
        k.process(b"\x07");
        assert_eq!(k.bell_count(), before + 1, "响铃计数应单调递增");
    }

    /// 装订线依赖的三张表必须能从外壳一路带到快照里。
    ///
    /// 它们由完全独立的两条路径产生（`OSC 133` 前置解析器 → 标记锚点，
    /// `RowMeta` 侧表 → 时间戳与续行），所以这条断言真的在比对两条路径的
    /// 交接点，而不是重复实现里的一个加法。
    #[test]
    fn semantic_tables_reach_the_snapshot() {
        // 一段带 shell 集成的真实形态：提示符 → 命令 → 输出。
        let bytes = b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\ntotal 0\r\n\x1b]133;C\x07";
        let mut k = UpstreamKernel::new(Screen::new(40, 6, 100));
        k.stamp_row(1000);
        k.process(bytes);
        let s = k.snapshot(1);

        assert_eq!(s.blocks.len(), 1, "一个未终止的命令块");
        assert_eq!(s.blocks[0].prompt_start, 0, "提示符在第 0 行");
        assert_eq!(s.row_times, vec![(0, 1000), (1, 1000)], "两行都该带上同一个到达时刻");
        assert!(s.wraps.is_empty(), "没有折行，续行表必须为空");
        assert_eq!(s.history, 0, "6 行装得下，还没进历史");
    }

    /// 软折续行表要跨行如实反映 `WRAPLINE`。
    #[test]
    fn wrap_table_marks_continuation_rows() {
        let mut long = b"echo ".to_vec();
        long.extend(std::iter::repeat(b'a').take(200));

        let mut k = UpstreamKernel::new(Screen::new(20, 8, 100));
        k.process(&long);
        let s = k.snapshot(1);
        assert!(!s.wraps.is_empty(), "前提：确实产生了软折行");
        // 20 列 × 205 字符 → 11 行（10 行满 + 1 行 5 字符），续行是第 1..10 行；
        // 第 0 行是首段，不是续行。
        assert_eq!(s.wraps, (1..11).collect::<Vec<i64>>(), "续行必须逐行标出");
    }
}
