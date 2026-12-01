//! 变宽时的**重排**（reflow）：同一条逻辑行按新的列数重新切行。
//!
//! # 原版口径
//!
//! owner 在两张不同宽度的原版 WindTerm 截图上实测（同一输入、84 列 / 106 列）：
//! 一条逻辑行分别占 **6** 个与 **5** 个显示行，逐字符内容完全相同。即 resize 是
//! **重排**——同样的内容按新列数重新切行，不截断、不丢内容、不留 padding。
//!
//! 过去 `Terminal::resize` 是左上角锚定拷贝（开一张新网、逐行按 `cols.min(旧列数)`
//! 拷过去）：变窄直接丢掉可视行的右半（不进 scrollback、不重折），变宽只补空白。
//! 同一份输出在两种宽度下文本因此不一样。
//!
//! # 口径
//!
//! - **逻辑行**由自动换行的续行表界定：`Terminal::wrap_rows` 里的绝对行号。硬折行
//!   可重折；软折行是投影层（`term_app::wrap`）的事，**不写回内核**。
//! - **不丢字符**：按行把字符还原出来再装箱；宽字符（`width::is_wide`）整字推到
//!   下一行，永不从中间劈开。
//! - **行号重映射**：重排会让行数变，`cmd_marks` / `row_times` / `wrap_rows` 三张
//!   绝对行号表跟着 [`RowMap`] 走；历史容量不够时整体左移，与 `scroll_region_up`
//!   那条规则一致。
//!
//! 本模块只吃值、只返回值（`term-core` 零副作用门禁）。

use std::collections::VecDeque;

use crate::grid::{Attrs, Cell, Colour};

/// 重排后的行号重映射：旧绝对行号 → 该条**逻辑行**重排后落到的第一条显示行。
///
/// 三张绝对行号表（`cmd_marks` / `row_times` / `wrap_rows`）的行号语义是
/// 「这条逻辑行开始于哪条显示行」，所以重排后统一指向新序号的首行。
#[derive(Debug, Default)]
pub struct RowMap {
    map: Vec<Option<i64>>,
}

impl RowMap {
    fn new(map: Vec<Option<i64>>) -> Self {
        Self { map }
    }

    /// 旧绝对行号 → 新绝对行号；映射不出来返回 `None`。
    pub fn row(&self, old: i64) -> Option<i64> {
        self.map.get(old.max(0) as usize).copied().flatten()
    }

    /// 就地重映射一张 `(绝对行号, 值)` 表，丢掉映射不出的条目。
    pub fn apply<T>(&self, rows: &mut Vec<(i64, T)>) {
        let mut i = 0usize;
        while i < rows.len() {
            match self.row(rows[i].0) {
                Some(n) => {
                    rows[i].0 = n;
                    i += 1;
                }
                None => rows.swap_remove(i),
            }
        }
    }

    /// 就地重映射一张纯行号表。
    pub fn apply_rows(&self, rows: &mut Vec<i64>) {
        let mut i = 0usize;
        while i < rows.len() {
            match self.row(rows[i]) {
                Some(n) => {
                    rows[i] = n;
                    i += 1;
                }
                None => rows.swap_remove(i),
            }
        }
    }
}

/// 一条逻辑行的内容：字符（`wide` 折进 `width`）与逐字的样式。
struct LogicalLine {
    glyphs: Vec<(char, usize)>,
    styles: Vec<CellStyle>,
    /// 这条逻辑行的**首行**绝对行号（旧坐标）。
    first_abs: i64,
    /// 该逻辑行在旧坐标下占了几条物理行（含首行）。
    old_rows: usize,
}

/// 装箱时要沿用的格子样式。重排产生的新行用同一条逻辑行里**同一个字符**原来的样式，
/// 绝不重置成默认——变窄会把 `vim` 的彩色输出洗白。
#[derive(Clone, Copy, Default)]
struct CellStyle {
    fg: Colour,
    bg: Colour,
    attrs: Attrs,
}

/// 把一行 `Cell` 还原成「字符 + 宽度 + 样式」。宽字符的延续格被跳过（它没有字形）。
fn take_row(row: &[Cell]) -> (Vec<(char, usize)>, Vec<CellStyle>) {
    let mut g = Vec::with_capacity(row.len());
    let mut s = Vec::with_capacity(row.len());
    let mut col = 0usize;
    while col < row.len() {
        if col > 0 && row[col - 1].wide {
            col += 1;
            continue;
        }
        let width = if row[col].wide { 2 } else { 1 };
        g.push((row[col].ch, width));
        s.push(CellStyle {
            fg: row[col].fg,
            bg: row[col].bg,
            attrs: row[col].attrs,
        });
        col += 1;
    }
    (g, s)
}

/// 一条逻辑行的字符按 `cols` 装箱。返回显示行 + 这些显示行里**哪些是续行**
/// （`Vec<usize>` 为行内下标，`0` 是逻辑行首，所以续行下标恒 ≥ 1）。
///
/// 宽字符塞不进本行时整字推到下一行，本行末位留空格——每段最多浪费 1 列，
/// 绝不劈开一个字。空行（`glyphs` 为空）产出恰好一段 `(0, 0)`：空行也占一行屏幕。
fn pack(gl: &[(char, usize)], cols: usize) -> (Vec<Vec<(char, usize)>>, Vec<usize>) {
    let cols = cols.max(1);
    let mut out: Vec<Vec<(char, usize)>> = Vec::new();
    let mut cur: Vec<(char, usize)> = Vec::with_capacity(cols);
    let mut x = 0usize;
    let mut cont: Vec<usize> = Vec::new();
    for &(ch, w) in gl {
        if x + w > cols && x > 0 {
            out.push(std::mem::take(&mut cur));
            cur.clear();
            x = 0;
            cont.push(out.len() - 1);
        }
        if x + w > cols {
            // 单个字符就比整行宽（`cols` 极小）：单独成行，宁可溢出也不能不前进。
            out.push(vec![(ch, w)]);
            cont.push(out.len() - 1);
            continue;
        }
        cur.push((ch, w));
        x += w;
    }
    out.push(cur);
    (out, cont)
}

/// 装出来的字符行 → 真实 `Cell` 行（补空白格、写宽字符的延续格、沿用样式）。
fn to_cells(seg: &[(char, usize)], styles: &[CellStyle], cols: usize) -> Vec<Cell> {
    let cols = cols.max(1);
    let mut row = vec![Cell::default(); cols];
    let mut x = 0usize;
    let mut si = 0usize;
    for &(ch, w) in seg {
        if x >= cols {
            break;
        }
        let st = *styles.get(si).unwrap_or(&CellStyle::default());
        row[x] = Cell {
            ch,
            fg: st.fg,
            bg: st.bg,
            attrs: st.attrs,
            wide: w == 2,
        };
        if w == 2 && x + 1 < cols {
            row[x + 1] = Cell {
                ch: ' ',
                fg: st.fg,
                bg: st.bg,
                attrs: st.attrs,
                wide: false,
            };
        }
        x += w;
        si += 1;
    }
    row
}

/// 重排结果。
pub struct Reflowed {
    /// 新的 scrollback（oldest-first），已按容量裁过。
    pub scrollback: VecDeque<Vec<Cell>>,
    /// 新的屏上网格，恰好 `rows` 行。
    pub screen: Vec<Vec<Cell>>,
    /// 新的续行表（升序绝对行号）。
    pub wraps: Vec<i64>,
    /// 旧绝对行号 → 新绝对行号。
    pub map: RowMap,
}

/// 主入口：把 `rows_all`（历史 + 当前屏，按绝对行号升序、行号从 0 起）按
/// `cols` × `rows` 重排。
///
/// `old_abs[i]` 是第 `i` 条物理行的**旧绝对行号**（重排前的坐标系）。
/// `continued` 为真表示第 `i` 条是上一条逻辑行的续行。
/// `max_scrollback` 是历史容量；装不下时丢最旧的行并整体左移行号。
pub fn reflow(
    rows_all: &[Vec<Cell>],
    old_abs: &[i64],
    continued: &[bool],
    cols: usize,
    rows: usize,
    max_scrollback: usize,
) -> Reflowed {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let n = rows_all.len();

    // ① 按续行表把物理行拼回逻辑行。
    let mut logical: Vec<LogicalLine> = Vec::new();
    for i in 0..n {
        if i > 0 && continued.get(i).copied().unwrap_or(false) {
            let lg = logical.last_mut().expect("续行之前必有逻辑行首");
            let (g, s) = take_row(&rows_all[i]);
            lg.glyphs.extend(g);
            lg.styles.extend(s);
            lg.old_rows += 1;
            continue;
        }
        let (g, s) = take_row(&rows_all[i]);
        logical.push(LogicalLine {
            glyphs: g,
            styles: s,
            first_abs: old_abs.get(i).copied().unwrap_or(i as i64),
            old_rows: 1,
        });
    }

    // ② 逐逻辑行装箱，拼成新序列（最旧 → 最新）。
    //    `new_seq` 里每条显示行记下它属于哪条逻辑行的第几段。
    let mut seq: Vec<Vec<Cell>> = Vec::new();
    let mut wraps: Vec<i64> = Vec::new();
    let mut first_new: Vec<i64> = Vec::with_capacity(logical.len());
    for lg in &logical {
        let (segs, cont) = pack(&lg.glyphs, cols);
        first_new.push(seq.len() as i64);
        for (k, seg) in segs.iter().enumerate() {
            seq.push(to_cells(seg, &lg.styles, cols));
            if k > 0 || cont.contains(&k) {
                wraps.push(seq.len() as i64 - 1);
            }
        }
    }
    // 续行表只保留 `k > 0` 的真实续行：`cont` 已经把它们都计进 `k > 0`，
    // 上一条里的 `|| cont.contains(&k)` 是冗余保护（空装箱不产生续行）。
    // 去重并按升序排：三张表的二分查找依赖这个不变式。
    wraps.sort_unstable();
    wraps.dedup();

    // ③ 历史容量：丢最旧的行，行号整体左移。
    let total = seq.len();
    let history = total.saturating_sub(rows);
    let mut drop = 0usize;
    if history > max_scrollback {
        drop = history - max_scrollback;
        if drop >= total {
            // 极端：全被历史挤掉。留一屏空白，别把网格清空成 0 行。
            let _ = seq.drain(..total);
            seq.resize(rows, vec![Cell::default(); cols]);
            return Reflowed {
                scrollback: VecDeque::new(),
                screen: seq,
                wraps: Vec::new(),
                map: RowMap::new(vec![Some(0); n.max(1)]),
            };
        }
        seq.drain(..drop);
        let d = drop as i64;
        wraps.retain(|w| *w >= d);
        for w in wraps.iter_mut() {
            *w -= d;
        }
        for f in first_new.iter_mut() {
            *f -= d;
        }
    }

    // ④ 历史 / 屏 切分。
    let split = seq.len().saturating_sub(rows);
    let scrollback: VecDeque<Vec<Cell>> = seq.drain(..split).collect();
    let screen = seq.drain(..).collect();

    // ⑤ 行号重映射：旧坐标下「第 i 条物理行」属于哪条逻辑行，指向它的 `first_new`。
    //    `first_new` 已是新坐标（含 drop 平移），可直接用。
    let mut map: Vec<Option<i64>> = vec![None; n.max(1)];
    let mut li = 0usize;
    for i in 0..n {
        if i > 0 && continued.get(i).copied().unwrap_or(false) {
            map[i] = first_new.get(li).copied();
        } else {
            map[i] = first_new.get(li).copied();
            li += 1;
        }
    }

    Reflowed {
        scrollback,
        screen,
        wraps,
        map: RowMap::new(map),
    }
}

/// 不重排的尺寸变化：行数变了、列宽没变时用（备用屏、以及纯变高）。
/// 左上锚定、多余行截掉、行数不够补空白行——即旧 `resize` 的本体。
pub fn fit(rows_all: &[Vec<Cell>], cols: usize, rows: usize) -> (Vec<Vec<Cell>>, VecDeque<Vec<Cell>>) {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let total = rows_all.len();
    let keep = total.min(rows);
    let hist_start = total.saturating_sub(keep);
    let mut screen = Vec::with_capacity(rows);
    for r in rows_all.iter().skip(hist_start).take(rows) {
        let mut row = r.clone();
        row.resize(cols, Cell::default());
        screen.push(row);
    }
    while screen.len() < rows {
        screen.push(vec![Cell::default(); cols]);
    }
    let scrollback: VecDeque<Vec<Cell>> = rows_all[..hist_start].iter().map(|r| {
        let mut row = r.clone();
        row.resize(cols, Cell::default());
        row
    }).collect();
    (screen, scrollback)
}
