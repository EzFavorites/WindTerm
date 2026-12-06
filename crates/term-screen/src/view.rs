//! 读取：任意行窗口、整屏文本、宽字符完整性诊断。
//!
//! 这一组方法都是**只读**的：既有给 UI 的正式接口（`slice_view`），也有给
//! 迁移期断言用的诊断（`total_chars` / `split_wide_char` / `copy_all_visible`）。
//! 它们共享同一个「按 cell 取文本」口径——口径分叉的典型症状是「屏幕上对、
//! 复制出来多一个空格」，极难反查，所以集中在一处。

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use term_core::coords::ViewRange;
use term_core::grid::ScreenImage;

use crate::mapping::{map_attrs, map_colour, to_core_colour, to_core_attrs};
use crate::Screen;

impl Screen {
    /// 切出任意行窗口（范围语义与自研内核一致：负数 = 回看历史）。
    ///
    /// 上游 `Grid` 的 `Line` 坐标系恰好就是这个语义（`-history..rows`），
    /// 所以不需要换算——但**必须钳制**：`Index<Point> for Grid` 直接下标访问，
    /// 越界会 panic。范围里的越界行按空白补齐，保证 `lines.len() == range.len()`，
    /// 投影层不需要知道历史上限。
    pub fn slice_view(&self, version: u64, view: ViewRange) -> ScreenImage {
        self.slice_range(version, view.to_i64())
    }

    /// 同上，裸区间版本。
    pub fn slice_range(&self, version: u64, range: std::ops::Range<i64>) -> ScreenImage {
        let grid = self.term.grid();
        let cols = self.term.columns();
        let rows = self.term.screen_lines() as i64;
        let top = i64::from(grid.topmost_line().0);
        let bottom = i64::from(grid.bottommost_line().0);

        let mut lines = Vec::with_capacity(range.clone().count());
        for row in range.clone() {
            let inside = row >= top && row <= bottom;
            let mut cells = Vec::with_capacity(cols);
            if inside {
                let line = Line(row as i32);
                for c in 0..cols {
                    let cell = &grid[Point::new(line, Column(c))];
                    cells.push(term_core::grid::Cell {
                        ch: if cell.c == '\t' { ' ' } else { cell.c },
                        fg: to_core_colour(map_colour(cell.fg, true)),
                        bg: to_core_colour(map_colour(cell.bg, false)),
                        attrs: to_core_attrs(map_attrs(cell.flags)),
                        wide: cell.flags.contains(Flags::WIDE_CHAR),
                    });
                }
            } else {
                cells.resize(cols, term_core::grid::Cell::default());
            }
            lines.push(term_core::grid::LineSlice { row, cells });
        }

        // 光标行号按同一坐标系给出：只有落在请求区间内才算「可见」。
        let cursor_line = i64::from(grid.cursor.point.line.0);
        let cursor = if cursor_line >= 0 && cursor_line < rows {
            let in_range = range.contains(&cursor_line);
            in_range.then_some((cursor_line, grid.cursor.point.column.0))
        } else {
            None
        };

        ScreenImage {
            cols,
            version,
            range,
            lines,
            cursor,
            history: grid.history_size(),
            base: self.meta().base(),
        }
    }

}
