//! 内核抽象：`supervisor` 只认识这一套接口，底下换哪个内核都不改调用方。
//!
//! # 为什么需要这层 trait
//!
//! `supervisor` 原本直接持有 `term_core::vt::Terminal`，并且**直接读写它的
//! 公共字段**（`vt.cols` / `vt.bell_seq` / `vt.clipboard_request` / `vt.autowrap`）。
//! 这在单内核时代没问题，但换内核时这些字段访问会变成几十处编译错误的源头，
//! 而且新内核对不上任何一个字段——它是个黑盒 `Term`。
//!
//! 所以先钉一套**行为接口**，再让两个实现各自去满足：
//!
//! | 实现 | 来源 | 用途 |
//! |---|---|---|
//! | [`CoreKernel`] | 自研 `term_core::vt::Terminal` | 既有路径，默认启用 |
//! | `UpstreamKernel` | `term_screen::Screen`（上游 alacritty 内核） | feature `kernel-upstream` |
//!
//! 两个实现必须**语义等价**：同一批字节喂进去，`snapshot` 出来的东西除已知
//! 分歧（见 `term-screen/tests/resize_diff.rs`）外应逐格一致。这条由
//! `term-screen` 的双内核对照测试守着。
//!
//! # 为什么方法而不是字段
//!
//! 字段强制两个实现有相同的内存布局——新内核根本做不到（数据在上游 `Term`
//! 里，且大部分是私有的）。方法则允许实现方「算出来」：例如 `bell_count`
//! 在自研内核里是一个计数器字段，在新内核里是事件代理累积的值。

use term_core::coords::ViewRange;
use term_core::grid::{GridSnapshot, ScreenImage};
use term_core::term_type::TerminalType;

/// 一个终端内核需要向宿主提供的全部能力。
///
/// 刻意保持窄：只有 `supervisor` 真正调用的方法才进来。宽接口会让两个实现
/// 都背上「为了满足 trait 而写的空方法」，久而久之就分不清哪些是真语义。
pub trait Kernel {
    /// 实现名，用于日志与排障（"core" / "upstream"）。
    fn name(&self) -> &'static str;

    /// 喂一段字节。
    fn process(&mut self, bytes: &[u8]);

    /// 给当前行打到达时间戳（宿主在 `process` 之前调用）。
    fn stamp_row(&mut self, epoch_secs: u64);

    /// 改变尺寸。
    fn resize(&mut self, cols: usize, rows: usize);

    fn cols(&self) -> usize;
    fn rows(&self) -> usize;

    /// 整屏快照。
    fn snapshot(&self, version: u64) -> GridSnapshot;

    /// 任意行窗口（负数 = 回看历史）。
    fn slice_view(&self, version: u64, view: ViewRange) -> ScreenImage;

    /// 取走内核待写回 PTY 的应答字节（DA / DECRQM / DSR / CPR 等）。
    fn take_replies(&mut self) -> Vec<u8>;

    fn clear(&mut self);
    fn clear_scrollback(&mut self);
    fn clear_screen_and_scrollback(&mut self);

    /// 应答剪贴板读请求。
    fn answer_clipboard(&mut self, text: &str);

    /// 累计响铃次数（单调，不消费）。
    fn bell_count(&self) -> u64;

    /// 取走「内核请求宿主写剪贴板」的内容。
    fn take_clipboard_request(&mut self) -> Option<String>;

    /// 取走「内核请求宿主读剪贴板」的标记。
    fn take_clipboard_query(&mut self) -> bool;

    fn set_autowrap(&mut self, on: bool);
    fn autowrap(&self) -> bool;

    /// DECSET 1：方向键发 `ESC O A` 还是 `ESC [ A`。
    fn set_application_cursor_keys(&mut self, on: bool);
    fn application_cursor_keys(&self) -> bool;

    /// DECNKM：数字小键盘走转义还是字面字符。
    fn set_application_keypad_keys(&mut self, on: bool);
    fn application_keypad_keys(&self) -> bool;

    fn set_term_type(&mut self, term: TerminalType);
    fn term_type(&self) -> TerminalType;
}

/// 自研内核的 `Kernel` 实现：纯转发，行为与接线前完全一致。
///
/// 这里是**零语义**的胶水层——每个方法只做一件事：把调用转给 `Terminal`。
/// 一旦这里出现了判断逻辑，就说明 trait 的切分位置错了。
pub struct CoreKernel {
    inner: term_core::vt::Terminal,
}

impl CoreKernel {
    pub fn new(inner: term_core::vt::Terminal) -> Self {
        Self { inner }
    }

    /// 取回内部终端（测试与需要自研内核特有能力时用）。
    pub fn inner(&self) -> &term_core::vt::Terminal {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut term_core::vt::Terminal {
        &mut self.inner
    }
}

impl Kernel for CoreKernel {
    fn name(&self) -> &'static str {
        "core"
    }

    fn process(&mut self, bytes: &[u8]) {
        self.inner.process(bytes);
    }

    fn stamp_row(&mut self, epoch_secs: u64) {
        self.inner.stamp_row(epoch_secs);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.inner.resize(cols, rows);
    }

    fn cols(&self) -> usize {
        self.inner.cols
    }

    fn rows(&self) -> usize {
        self.inner.rows
    }

    fn snapshot(&self, version: u64) -> GridSnapshot {
        self.inner.snapshot(version)
    }

    fn slice_view(&self, version: u64, view: ViewRange) -> ScreenImage {
        self.inner.slice_view(version, view)
    }

    fn take_replies(&mut self) -> Vec<u8> {
        self.inner.take_replies()
    }

    fn clear(&mut self) {
        self.inner.clear();
    }

    fn clear_scrollback(&mut self) {
        self.inner.clear_scrollback();
    }

    fn clear_screen_and_scrollback(&mut self) {
        self.inner.clear_screen_and_scrollback();
    }

    fn answer_clipboard(&mut self, text: &str) {
        self.inner.answer_clipboard(text);
    }

    fn bell_count(&self) -> u64 {
        self.inner.bell_seq
    }

    fn take_clipboard_request(&mut self) -> Option<String> {
        self.inner.clipboard_request.take()
    }

    fn take_clipboard_query(&mut self) -> bool {
        self.inner.clipboard_query.take().is_some()
    }

    fn set_autowrap(&mut self, on: bool) {
        self.inner.autowrap = on;
    }

    fn autowrap(&self) -> bool {
        self.inner.autowrap
    }

    fn set_application_cursor_keys(&mut self, on: bool) {
        self.inner.application_cursor_keys = on;
    }

    fn application_cursor_keys(&self) -> bool {
        self.inner.application_cursor_keys
    }

    fn set_application_keypad_keys(&mut self, on: bool) {
        self.inner.application_keypad_keys = on;
    }

    fn application_keypad_keys(&self) -> bool {
        self.inner.application_keypad_keys
    }

    fn set_term_type(&mut self, term: TerminalType) {
        self.inner.set_term_type(term);
    }

    fn term_type(&self) -> TerminalType {
        self.inner.term_type()
    }
}

/// 上游内核（`alacritty_terminal`）的 `Kernel` 实现。
///
/// 只在 `kernel-upstream` feature 打开时编译。与 `CoreKernel` 的区别全部集中
/// 在 `term_screen::Screen` 里（它把上游 API 收口成同样的形状），本结构仍然
/// 只是转发。
#[cfg(feature = "kernel-upstream")]
pub struct UpstreamKernel {
    inner: term_screen::Screen,
}

#[cfg(feature = "kernel-upstream")]
impl UpstreamKernel {
    pub fn new(inner: term_screen::Screen) -> Self {
        Self { inner }
    }

    pub fn inner(&self) -> &term_screen::Screen {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut term_screen::Screen {
        &mut self.inner
    }
}

#[cfg(feature = "kernel-upstream")]
impl Kernel for UpstreamKernel {
    fn name(&self) -> &'static str {
        "upstream"
    }

    fn process(&mut self, bytes: &[u8]) {
        // 时间戳由 `stamp_row` 单独传进来，这里不重复取钟。
        self.inner.feed(bytes);
    }

    fn stamp_row(&mut self, epoch_secs: u64) {
        // 上游没有「记号」概念，时间戳打点放在 `process` 之后的同步里。
        // 这里把时刻存进待用槽，`process` 会为新增行盖上它。
        self.inner.set_pending_time(epoch_secs);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.inner.resize(cols, rows);
    }

    fn cols(&self) -> usize {
        self.inner.cols()
    }

    fn rows(&self) -> usize {
        self.inner.rows()
    }

    fn snapshot(&self, version: u64) -> GridSnapshot {
        self.inner.to_grid_snapshot(version)
    }

    fn slice_view(&self, version: u64, view: ViewRange) -> ScreenImage {
        self.inner.slice_view(version, view)
    }

    fn take_replies(&mut self) -> Vec<u8> {
        self.inner.take_replies().into_bytes()
    }

    fn clear(&mut self) {
        self.inner.clear();
    }

    fn clear_scrollback(&mut self) {
        self.inner.clear_scrollback();
    }

    fn clear_screen_and_scrollback(&mut self) {
        self.inner.clear_screen_and_scrollback();
    }

    fn answer_clipboard(&mut self, text: &str) {
        self.inner.answer_clipboard(text);
    }

    fn bell_count(&self) -> u64 {
        self.inner.sink().bell_count()
    }

    fn take_clipboard_request(&mut self) -> Option<String> {
        self.inner.sink().take_clipboard_store()
    }

    fn take_clipboard_query(&mut self) -> bool {
        self.inner.sink().take_clipboard_query()
    }

    fn set_autowrap(&mut self, on: bool) {
        self.inner.set_autowrap(on);
    }

    fn autowrap(&self) -> bool {
        self.inner.autowrap()
    }

    fn set_application_cursor_keys(&mut self, on: bool) {
        self.inner.set_application_cursor_keys(on);
    }

    fn application_cursor_keys(&self) -> bool {
        self.inner.application_cursor_keys()
    }

    fn set_application_keypad_keys(&mut self, on: bool) {
        self.inner.set_application_keypad_keys(on);
    }

    fn application_keypad_keys(&self) -> bool {
        self.inner.application_keypad_keys()
    }

    fn set_term_type(&mut self, term: TerminalType) {
        self.inner.set_term_type(term);
    }

    fn term_type(&self) -> TerminalType {
        self.inner.term_type()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 转发层不得改变语义：同一批字节，经 `CoreKernel` 与直接调用结果一致。
    #[test]
    fn core_kernel_is_transparent() {
        let mut direct = term_core::vt::Terminal::new(20, 4, 10);
        direct.process(b"hello\r\nworld");

        let mut wrapped = CoreKernel::new(term_core::vt::Terminal::new(20, 4, 10));
        wrapped.process(b"hello\r\nworld");

        let a = direct.snapshot(7);
        let b = wrapped.snapshot(7);
        assert_eq!(a.cells, b.cells);
        assert_eq!(a.cursor, b.cursor);
        assert_eq!(a.version, b.version);
        assert_eq!(wrapped.name(), "core");
        assert_eq!(wrapped.cols(), 20);
        assert_eq!(wrapped.rows(), 4);
    }

    /// 字段访问已全部转成方法，且语义不变。
    #[test]
    fn core_kernel_exposes_field_semantics_as_methods() {
        let mut k = CoreKernel::new(term_core::vt::Terminal::new(20, 4, 10));
        assert!(k.autowrap());
        k.set_autowrap(false);
        assert!(!k.autowrap());

        let before = k.bell_count();
        k.process(b"\x07");
        assert_eq!(k.bell_count(), before + 1, "响铃计数应单调递增");
    }

    /// 两个内核在**语义字段**上必须给出一致结果。
    ///
    /// 这是接线的正确性判据：换内核不能只做到「字符画对了」，装订线依赖的
    /// 三张表（命令块 / 行时间戳 / 软折续行）也必须逐条对齐。它们各自由完全
    /// 不同的实现产生——自研内核在 `vt.rs` 里直接记账，上游则要经过 OSC 133
    /// 前置解析器 + `RowMeta` 侧表换算——所以这条断言真的在比对两条独立路径。
    #[cfg(feature = "kernel-upstream")]
    #[test]
    fn both_kernels_agree_on_semantic_tables() {
        // 一段带 shell 集成的真实形态：提示符 → 命令 → 输出。
        let bytes = b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\ntotal 0\r\n\x1b]133;C\x07";

        let mut core = CoreKernel::new(term_core::vt::Terminal::new(40, 6, 100));
        core.stamp_row(1000);
        core.process(bytes);
        let a = core.snapshot(1);

        let mut up =
            UpstreamKernel::new(term_screen::Screen::new(40, 6, 100));
        up.stamp_row(1000);
        up.process(bytes);
        let b = up.snapshot(1);

        assert_eq!(a.blocks, b.blocks, "命令块必须一致（含行号与退出码）");
        assert_eq!(a.row_times, b.row_times, "行时间戳必须一致（含绝对行号）");
        assert_eq!(a.wraps, b.wraps, "软折续行表必须一致");
        assert_eq!(a.history, b.history, "历史行数必须一致");
    }

    /// 软折续行也要跨内核一致：一条长行在两边都必须标出同一个续行号。
    #[cfg(feature = "kernel-upstream")]
    #[test]
    fn both_kernels_agree_on_wrap_table() {
        let mut long = b"echo ".to_vec();
        long.extend(std::iter::repeat(b'a').take(200));

        let mut core = CoreKernel::new(term_core::vt::Terminal::new(20, 8, 100));
        core.process(&long);
        let a = core.snapshot(1);

        let mut up = UpstreamKernel::new(term_screen::Screen::new(20, 8, 100));
        up.process(&long);
        let b = up.snapshot(1);

        assert!(!a.wraps.is_empty(), "前提：确实产生了软折行");
        assert_eq!(a.wraps, b.wraps, "续行集合必须一致：{:?} vs {:?}", a.wraps, b.wraps);
    }
}
