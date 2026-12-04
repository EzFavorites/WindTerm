//! 目标内核适配器：把上游 `alacritty_terminal` 包成 WindTerm 需要的语义接口。
//!
//! 设计边界（对应 terminal-refactor-02-blueprint.md §2 的方案 B）：
//!
//! - **本 crate 允许**接触上游内核带入的 tty 相关依赖（`polling` / `rustix` /
//!   `signal-hook`），因为它是「内核隔离层」，不是纯语义层。
//! - **本 crate 不做 IO**：不读文件、不起线程、不碰 PTY。字节流由调用方喂进来，
//!   事件由事件代理转成值返回。真正的 PTY 读写属于 `term-io`。
//! - `term-core` 保持零副作用，只通过值类型与本 crate 的产物对接。
//!
//! 为什么需要这一层：上游 `Term` 是 `pub struct Term<T>`，读取屏幕必须走
//! `renderable_content().display_iter`（`GridIterator` 产出 `Indexed<&Cell>`），
//! 且模式、光标、标题分散在多个访问器上。直接让 UI 认识这些类型，会把上游的
//! 版本细节粘到渲染层；先在本层收口成 `Snapshot` 值类型，UI 只依赖快照。

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor};
use std::cell::RefCell;
use std::rc::Rc;

pub mod osc133;
pub use osc133::{MarkAt, MarkHit, Osc133, ShellMark};

/// 单次喂字节过程中收集到的事件，转成值返回给调用方。
///
/// 上游用 `EventListener::send_event(&self, Event)` 回调；`&self` 决定了内部
/// 必须是可变共享容器。用 `Rc<RefCell<…>>` 而非 `Mutex`：终端状态天然单线程
/// 驱动（PTY 读线程把字节喂进来，UI 读快照），跨线程同步应由调用方在边界处做，
/// 不该在这一层引入锁。
#[derive(Clone, Default)]
pub struct EventSink {
    inner: Rc<RefCell<Captured>>,
}

#[derive(Default)]
struct Captured {
    replies: String,
    title: Option<String>,
    bell: bool,
    clipboard_store: Option<String>,
    clipboard_query: bool,
    exited: bool,
    child_exit: Option<i32>,
    cursor_blinking_changed: bool,
}

impl EventSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// 取出并清空本次累积的应答字节（DA / DECRQM / DSR 等）。
    pub fn take_replies(&self) -> String {
        std::mem::take(&mut self.inner.borrow_mut().replies)
    }

    pub fn title(&self) -> Option<String> {
        self.inner.borrow().title.clone()
    }

    pub fn take_bell(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().bell)
    }

    pub fn take_clipboard_store(&self) -> Option<String> {
        self.inner.borrow_mut().clipboard_store.take()
    }

    pub fn take_clipboard_query(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().clipboard_query)
    }

    pub fn exited(&self) -> bool {
        self.inner.borrow().exited
    }

    pub fn child_exit(&self) -> Option<i32> {
        self.inner.borrow().child_exit
    }

    pub fn cursor_blinking_changed(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().cursor_blinking_changed)
    }
}

impl EventListener for EventSink {
    fn send_event(&self, event: Event) {
        let mut c = self.inner.borrow_mut();
        match event {
            Event::PtyWrite(text) => c.replies.push_str(&text),
            Event::Title(title) => c.title = Some(title),
            Event::ResetTitle => c.title = None,
            Event::Bell => c.bell = true,
            Event::ClipboardStore(_, text) => c.clipboard_store = Some(text),
            Event::ClipboardLoad(..) => c.clipboard_query = true,
            Event::Exit => c.exited = true,
            Event::ChildExit(status) => {
                c.child_exit = Some(status.code().unwrap_or(-1));
            },
            Event::CursorBlinkingChange => c.cursor_blinking_changed = true,
            // 其余（MouseCursorDirty / Wakeup / ColorRequest / TextAreaSizeRequest）
            // 是 UI 侧提示或需要宿主选择内容后再写回，本层不消费。
            _ => {},
        }
    }
}

/// 屏幕尺寸：实现上游 `Dimensions`。
#[derive(Clone, Copy, Debug)]
pub struct ScreenSize {
    pub cols: usize,
    pub rows: usize,
    pub history: usize,
}

impl ScreenSize {
    pub fn new(cols: usize, rows: usize, history: usize) -> Self {
        Self { cols, rows, history }
    }
}

impl Dimensions for ScreenSize {
    fn total_lines(&self) -> usize {
        self.rows + self.history
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// 光标形状（与 `term-core::grid::CursorShape` 对齐的值类型）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Block,
    Underline,
    Beam,
    HollowBlock,
    Hidden,
}

/// 颜色（与 `term-core::grid::Colour` 对齐的值类型）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellColour {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// 单元格属性位，**位序与 `term-core::grid::Attrs` 严格一致**。
///
/// 这不是审美选择：双内核对照测试要逐位比较两边的 `attrs`，位序一旦不同，
/// 同一组 SGR 会在两边算出不同整数，测试就变成在报「位序不一致」而不是
/// 「语义不一致」——那是最难排查的一类假失败。
pub const ATTR_BOLD: u16 = 1 << 0;
pub const ATTR_DIM: u16 = 1 << 1;
pub const ATTR_ITALIC: u16 = 1 << 2;
pub const ATTR_UNDERLINE: u16 = 1 << 3;
/// `Attrs::BLINK` 在 term-core 里占位；上游 `Flags` 无对应位（不支持闪烁），
/// 因此本适配器永不置位——保留常量只为让位序对齐一目了然。
pub const ATTR_BLINK: u16 = 1 << 4;
pub const ATTR_INVERSE: u16 = 1 << 5;
pub const ATTR_HIDDEN: u16 = 1 << 6;
pub const ATTR_STRIKE: u16 = 1 << 7;

/// 单格快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSnap {
    pub ch: char,
    pub fg: CellColour,
    pub bg: CellColour,
    pub attrs: u16,
    pub wide: bool,
    /// 该格右侧软折（本行末 cell 的下一个字符在同一逻辑行内）。
    pub wrapline: bool,
}

/// 行快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSnap {
    pub cells: Vec<CellSnap>,
}

/// 整屏快照（可见区 + 光标 + 模式）。
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub cols: usize,
    pub rows: usize,
    pub history: usize,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub cursor_kind: CursorKind,
    pub cursor_visible: bool,
    pub alt_screen: bool,
    pub title: Option<String>,
    /// 从可见区顶部起的行；`Vec` 长度 == rows。
    pub lines: Vec<RowSnap>,
    /// 可见区左侧对应的绝对行号（`display_offset` 为 0 时为 0）。
    pub display_offset: usize,
}

/// 屏幕适配器：持有上游 `Term` 与解析器。
pub struct Screen {
    term: Term<EventSink>,
    parser: Processor,
    sink: EventSink,
    size: ScreenSize,
    /// OSC 133 前置解析器：旁路观察，不改字节流。
    osc133: Osc133,
    /// 已识别的命令块标记（按识别顺序）。UI 的折叠头 / 提示符符号列读它。
    marks: Vec<MarkAt>,
}

impl Screen {
    pub fn new(cols: usize, rows: usize, history: usize) -> Self {
        let sink = EventSink::new();
        let size = ScreenSize::new(cols, rows, history);
        let config = Config { scrolling_history: history, ..Config::default() };
        let term = Term::new(config, &size, sink.clone());
        Self {
            term,
            parser: Processor::new(),
            sink,
            size,
            osc133: Osc133::new(),
            marks: Vec::new(),
        }
    }

    /// 喂字节。
    ///
    /// 先让 OSC 133 前置解析器旁听（**不改字节流**），再按标记偏移把同一段输入
    /// 分段推进给上游。分段而不是整段推进，是为了让每条标记的锚点取到
    /// 「它出现那一刻」的光标行——整段推进后光标可能已被若干 `\r\n` 推走。
    /// 字节顺序与原始输入完全一致，因此显示结果不受影响。
    pub fn feed(&mut self, bytes: &[u8]) {
        let hits = self.osc133.scan(bytes);
        if hits.is_empty() {
            self.parser.advance(&mut self.term, bytes);
            return;
        }

        let mut prev = 0usize;
        for hit in hits {
            let off = hit.offset.min(bytes.len()).max(prev);
            if off > prev {
                self.parser.advance(&mut self.term, &bytes[prev..off]);
                prev = off;
            }
            let line = self.term.grid().cursor.point.line.0;
            self.marks.push(MarkAt { mark: hit.mark, grid_line: line });
        }
        if prev < bytes.len() {
            self.parser.advance(&mut self.term, &bytes[prev..]);
        }
    }

    /// 已识别的 OSC 133 命令块标记。
    pub fn marks(&self) -> &[MarkAt] {
        &self.marks
    }

    /// 取走已识别的标记（供语义层消费后清空，避免无限增长）。
    pub fn take_marks(&mut self) -> Vec<MarkAt> {
        std::mem::take(&mut self.marks)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.size = ScreenSize::new(cols, rows, self.size.history);
        self.term.resize(self.size);
    }

    pub fn sink(&self) -> &EventSink {
        &self.sink
    }

    pub fn take_replies(&mut self) -> String {
        self.sink.take_replies()
    }

    pub fn cols(&self) -> usize {
        self.term.columns()
    }

    pub fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    pub fn mode(&self) -> &TermMode {
        self.term.mode()
    }

    pub fn in_alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// 光标位置换算成「可见区行号」（0 = 可见区第一行）。
    pub fn cursor_visible_row(&self) -> usize {
        let offset = self.term.grid().display_offset() as i32;
        let line = self.term.grid().cursor.point.line.0 + offset;
        usize::try_from(line).unwrap_or(0)
    }

    pub fn cursor_col(&self) -> usize {
        self.term.grid().cursor.point.column.0
    }

    /// 整屏快照。`history` 只用于在快照里带上尺寸信息，不复制历史行。
    pub fn snapshot(&self) -> Snapshot {
        let grid = self.term.grid();
        let cols = self.term.columns();
        let rows = self.term.screen_lines();
        let offset = grid.display_offset() as i32;

        let mut lines = Vec::with_capacity(rows);
        for r in 0..rows {
            let line = Line(r as i32 - offset);
            let mut cells = Vec::with_capacity(cols);
            for c in 0..cols {
                let cell = &grid[Point::new(line, Column(c))];
                cells.push(CellSnap {
                    // Tab 归一：上游 `put_tab` 会把跳过的第一个 cell 存成字面 `\t`
                    // （`src/term/mod.rs:1378` `charsets[..].map('\t')`），其余位置留空格。
                    // 这是**布局标记**而非可打印字符——它自身的渲染是空白，复制时由
                    // `line_to_string` 重新展开为空格（同文件 588–602 的 `tab_mode` 分支）。
                    // 快照是给渲染层直接画 `ch` 用的，若原样透出 `\t`，UI 会把它当字形画成
                    // 一个方框。因此在此归一并空格：与自研内核的表示一致，也不影响复制。
                    ch: if cell.c == '\t' { ' ' } else { cell.c },
                    fg: map_colour(cell.fg, true),
                    bg: map_colour(cell.bg, false),
                    attrs: map_attrs(cell.flags),
                    wide: cell.flags.contains(Flags::WIDE_CHAR),
                    wrapline: cell.flags.contains(Flags::WRAPLINE),
                });
            }
            lines.push(RowSnap { cells });
        }

        let style = self.term.cursor_style();
        let visible = self.term.mode().contains(TermMode::SHOW_CURSOR)
            && style.shape != CursorShape::Hidden;

        Snapshot {
            cols,
            rows,
            history: self.size.history,
            cursor_row: self.cursor_visible_row(),
            cursor_col: self.cursor_col(),
            cursor_kind: map_cursor(style.shape),
            cursor_visible: visible,
            alt_screen: self.in_alt_screen(),
            title: self.sink.title(),
            lines,
            display_offset: grid.display_offset(),
        }
    }

    /// 可见区 + scrollback 的非空格字符总数。
    ///
    /// 用于缩放后的「内容守恒」断言：reflow 只应改变字符的**位置**，不应
    /// 增减字符。宽字符的 spacer 格是空格，天然不计入。
    pub fn total_chars(&self) -> usize {
        let grid = self.term.grid();
        let cols = self.term.columns();
        let top = grid.topmost_line().0;
        let bottom = grid.bottommost_line().0;
        let mut n = 0;
        for l in top..=bottom {
            for c in 0..cols {
                if grid[Point::new(Line(l), Column(c))].c != ' ' {
                    n += 1;
                }
            }
        }
        n
    }

    /// 检查是否存在「被拆开的宽字符」。
    ///
    /// 判据：宽字符主体格（`WIDE_CHAR`）的右邻必须是 `WIDE_CHAR_SPACER`。
    /// 若主体落在行末（无右邻）或右邻不是 spacer，屏幕上就会画出半个字——
    /// 这正是「缩放乱码」最典型的形态。
    pub fn split_wide_char(&self) -> Option<String> {
        let grid = self.term.grid();
        let cols = self.term.columns();
        let top = grid.topmost_line().0;
        let bottom = grid.bottommost_line().0;
        for l in top..=bottom {
            for c in 0..cols {
                let cell = &grid[Point::new(Line(l), Column(c))];
                if !cell.flags.contains(Flags::WIDE_CHAR) {
                    continue;
                }
                if c + 1 >= cols {
                    return Some(format!("line {} col {} 宽字符落在行末，无 spacer 位", l, c));
                }
                let next = &grid[Point::new(Line(l), Column(c + 1))];
                if !next.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    return Some(format!(
                        "line {} col {} 宽字符右邻不是 spacer（是 {:?}）",
                        l, c, next.c
                    ));
                }
            }
        }
        None
    }

    /// 复制可见区全部内容，按 `WRAPLINE` 判据决定是否插入换行。
    ///
    /// 这就是「复制无多余断点」的实现原型：软折行末 cell 带 `WRAPLINE`，
    /// 因此不插 `\n`；只有真正的硬换行才断。
    pub fn copy_all_visible(&self) -> String {
        let snap = self.snapshot();
        let mut out = String::new();
        for row in &snap.lines {
            let line: String = row.cells.iter().map(|c| c.ch).collect();
            out.push_str(line.trim_end());
            let continues = row.cells.last().map(|c| c.wrapline).unwrap_or(false);
            if !continues {
                out.push('\n');
            }
        }
        out
    }
}

fn map_cursor(shape: CursorShape) -> CursorKind {
    match shape {
        CursorShape::Block => CursorKind::Block,
        CursorShape::Underline => CursorKind::Underline,
        CursorShape::Beam => CursorKind::Beam,
        CursorShape::HollowBlock => CursorKind::HollowBlock,
        CursorShape::Hidden => CursorKind::Hidden,
    }
}

/// 颜色映射。上游用 `Named(Foreground/Background)` 表示默认色，
/// 其余 named 色按索引 0–15 折算，与 terminfo 的 16 色语义一致。
fn map_colour(color: Color, is_fg: bool) -> CellColour {
    match color {
        Color::Spec(rgb) => CellColour::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => CellColour::Indexed(i),
        Color::Named(named) => match named {
            NamedColor::Foreground | NamedColor::Background => CellColour::Default,
            NamedColor::Cursor => CellColour::Default,
            other => {
                let idx = named_index(other, is_fg);
                match idx {
                    Some(i) => CellColour::Indexed(i),
                    None => CellColour::Default,
                }
            },
        },
    }
}

/// `NamedColor` 的判别值：0–15 是标准/亮色，256+ 是语义色。
fn named_index(color: NamedColor, _is_fg: bool) -> Option<u8> {
    let raw = color as i32;
    if (0..16).contains(&raw) {
        u8::try_from(raw).ok()
    } else {
        None
    }
}

/// 属性位映射。上游 `Flags` 含组合位（BOLD_ITALIC / DIM_BOLD），逐位判定。
fn map_attrs(flags: Flags) -> u16 {
    let mut bits = 0u16;
    if flags.contains(Flags::INVERSE) {
        bits |= ATTR_INVERSE;
    }
    if flags.contains(Flags::BOLD) {
        bits |= ATTR_BOLD;
    }
    if flags.contains(Flags::ITALIC) {
        bits |= ATTR_ITALIC;
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        bits |= ATTR_UNDERLINE;
    }
    if flags.contains(Flags::DIM) {
        bits |= ATTR_DIM;
    }
    if flags.contains(Flags::HIDDEN) {
        bits |= ATTR_HIDDEN;
    }
    if flags.contains(Flags::STRIKEOUT) {
        bits |= ATTR_STRIKE;
    }
    bits
}
