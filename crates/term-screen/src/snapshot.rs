//! 快照值类型：UI 只依赖这些结构，不认识上游内核的任何类型。
//!
//! 拆出来是为了守住「渲染层不认识 alacritty」这条边界——`Snapshot` 里的
//! 每个字段都是本 crate 自己的值类型，换内核时 UI 一行不用改。

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::CursorShape;
use term_core::grid::GridSnapshot;

use crate::mapping::{
    map_attrs, map_colour, map_cursor, map_mouse_encoding, map_mouse_mode, to_core_attrs,
    to_core_colour,
};
use crate::Screen;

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

impl Screen {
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
            // 用**实际**历史行数，不是配置上限：alt 屏（vim / less）的
            // `history_size` 是 0，读配置值会让 UI 以为还能往回滚 100 行。
            history: grid.history_size(),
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

    /// 产出与自研内核**同类型**的 `GridSnapshot`，供 supervisor 直接下发。
    ///
    /// 这是接线的关键交接面：`GridSnapshot` 已是宿主与 UI 之间的既有契约
    /// （`supervisor` 在发它、投影在读它、金样本在比对它）。让新内核产出同一份
    /// 类型，接线时只需换持有类型，下游一行不用改——也就没有「两个内核各有一套
    /// 快照格式、UI 要分支」这种最容易长出 bug 的局面。
    ///
    /// 三个语义字段（`blocks` / `row_times` / `wraps`）全部来自 `meta`，而不是
    /// 分别从 Grid 现算：它们必须挂在同一个绝对行号上，分开算就会出现
    /// 「行号对、时间贴错行」。
    pub fn to_grid_snapshot(&self, version: u64) -> GridSnapshot {
        let grid = self.term.grid();
        let cols = self.term.columns();
        let rows = self.term.screen_lines();
        let offset = grid.display_offset() as i32;
        let mode = *self.term.mode();

        let mut cells = Vec::with_capacity(cols * rows);
        for r in 0..rows as i32 {
            let line = Line(r - offset);
            for c in 0..cols {
                let cell = &grid[Point::new(line, Column(c))];
                cells.push(term_core::grid::Cell {
                    // Tab 归一为空格，理由见 `snapshot()` 内注释。
                    ch: if cell.c == '\t' { ' ' } else { cell.c },
                    fg: to_core_colour(map_colour(cell.fg, true)),
                    bg: to_core_colour(map_colour(cell.bg, false)),
                    attrs: to_core_attrs(map_attrs(cell.flags)),
                    wide: cell.flags.contains(Flags::WIDE_CHAR),
                });
            }
        }

        GridSnapshot {
            cols,
            rows,
            cells,
            cursor: (self.cursor_visible_row(), self.cursor_col()),
            cursor_visible: mode.contains(TermMode::SHOW_CURSOR)
                && self.term.cursor_style().shape != CursorShape::Hidden,
            title: self.sink.title().unwrap_or_default(),
            version,
            bytes_received: self.received,
            application_cursor_keys: mode.contains(TermMode::APP_CURSOR),
            application_keypad_keys: mode.contains(TermMode::APP_KEYPAD),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse_reporting: mode.intersects(TermMode::MOUSE_MODE),
            mouse_mode: map_mouse_mode(mode),
            mouse_encoding: map_mouse_encoding(mode),
            alt: mode.contains(TermMode::ALT_SCREEN),
            history: grid.history_size(),
            base: self.meta().base(),
            blocks: self.meta().blocks(),
            row_times: self.meta().row_times(),
            wraps: self.meta().wraps(),
        }
    }

}
