//! RowMeta 语义层：把上游内核的「相对行号」翻译成「会话绝对行号」。
//!
//! # 为什么必须有这一层
//!
//! 上游 `alacritty_terminal` 的行坐标是**相对当前视口**的：`Grid::topmost_line()`
//! 恒为 `Line(-(history_size as i32))`（`grid/mod.rs:504`），可见区是 `0..rows`。
//! 也就是说历史行号每天都在变——每裁剪掉一行历史，所有既有内容的 `Line.0`
//! 就整体 +1。
//!
//! 而装订线的三列（行号 / 时间戳 / 折叠头）必须挂在**不随裁剪漂移**的号上，
//! 否则长跑会话里三列会整列错位，而号码本身看起来仍然合法——这是最难发现的
//! 一类 bug。上游也没有「绝对行号」概念，`WRAPLINE` 之外不提供任何行身份。
//!
//! 因此本模块维护一张与 Grid 行一一对应的侧表，锚定公式：
//!
//! ```text
//! abs_row(line0) = base + line0 + history
//! ```
//!
//! - `line0` 取上游 `Line.0`（`-history..rows`）
//! - `history` 取 `grid.history_size()`（随时间变化）
//! - `base` 是本层自己维护的补偿量：历史被裁剪 k 行就 `base += k`
//!
//! 三者配合下，同一条内容在任何时刻算出的 `abs_row` 都相同，裁剪与上溢都不影响。
//!
//! # 三种行数变化必须分开处理
//!
//! 只看 `history` 的增减是不够的，因为 `history` 变大有两种完全不同的成因：
//!
//! | 现象 | 成因 | 处理 |
//! |---|---|---|
//! | `history` 减少 k | 历史裁剪（超出 `scrollbackLimit`） | 头部删 k 条，`base += k` |
//! | `history` 增加 k | reflow 缩窄使旧行**上溢**进历史 | 头部插 k 条（内容未变，只被拆开） |
//! | 总行数增加 | 真正的新输出 | 尾部追加，打本次批次时间戳 |
//!
//! 把上溢当成「新输出」会在缩放时凭空多出一批行并各自盖上不同时间戳——
//! 正是评审指出的「reflow 下比对行数得到垃圾值」。

use crate::osc133::{MarkAt, ShellMark};
use std::collections::VecDeque;
use term_core::osc133::CommandBlock;

/// 单行的语义元数据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowEntry {
    /// 会话绝对行号（从会话第一行起算，永不回退）。
    pub abs_row: i64,
    /// 该行首次到达的 epoch 秒。`None` = 尚未打点（例如上溢出来的拆分行）。
    pub time: Option<u64>,
    /// OSC 133 命令块标记落点（提示符 / 命令开始 / 命令结束）。
    pub mark: Option<ShellMark>,
    /// 该行是否是上一条逻辑行的**软折续行**（上游 `WRAPLINE`）。
    pub wrap: bool,
}

/// 一行在 UI 上的语义标签，供装订线选择画什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowRole {
    /// 普通输出行。
    Plain,
    /// 软折续行（符号列画 `-`，行号列不重复编号）。
    Continuation,
    /// 命令块起始（提示符行，符号列画 `›`，折叠列可折叠）。
    Prompt,
}

/// 绝对行号侧表。
#[derive(Debug, Default, Clone)]
pub struct RowMeta {
    /// 最老一条对应的绝对行号；`entries` 为空时无意义。
    base: i64,
    /// 从老到新，与 Grid 的 `[topmost, bottommost]` 一一对应。
    entries: VecDeque<RowEntry>,
    /// 上次同步时的 `history_size`，用于区分「裁剪」与「reflow 上溢」。
    history: usize,
    /// 上次同步时的可见行数，用于尾部校准。
    rows: usize,
    /// 已识别的全部标记（绝对行号）。与 `entries` 分开存：`entries` 会随裁剪
    /// 变短，而标记表只需要丢掉「已经滚出历史的那部分」。
    marks: Vec<(i64, ShellMark)>,
}

impl RowMeta {
    pub fn new() -> Self {
        Self::default()
    }

    /// 侧表已覆盖的行数（含历史）。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 最老一条的绝对行号。空表返回 0。
    pub fn base(&self) -> i64 {
        self.base
    }

    /// 最新一条的绝对行号。空表返回 -1。
    pub fn newest(&self) -> i64 {
        self.base + self.entries.len() as i64 - 1
    }

    /// 把上游相对行号换算成会话绝对行号。
    ///
    /// `line0` 是 `Line.0`，`history` 是同一时刻的 `grid.history_size()`。
    /// 调用方必须传**同一时刻**的两个值，否则会算到相邻行上。
    pub fn abs_of(&self, line0: i32, history: usize) -> i64 {
        self.base + i64::from(line0) + history as i64
    }

    /// 绝对行号 → 上游相对行号（逆运算，供滚动与选区换算）。
    pub fn line0_of(&self, abs_row: i64, history: usize) -> i32 {
        (abs_row - self.base - history as i64) as i32
    }

    /// 同步「一次输出推进」后的侧表。
    ///
    /// 只用于 `feed` 之后：新输出把旧行**下沉**进历史、并在底部产生新行。
    /// 这里绝不做「头部插入」——`history` 变大在新输出路径上意味着内容整体
    /// 上滚了一截，而不是被拆开；当成上溢会让整列行号漂成负数。
    ///
    /// `now` 是本次批次的时间戳，只施加在真正新增的尾部行上。
    ///
    /// `scrolled_delta` 是上游**本批**把几行推出了顶部的增量（累计计数器的差值）。
    ///
    /// **注意它包含正常的行进历史**：还没封顶时，被推出去的行仍然留在 Grid 的
    /// 历史里、`history_size()` 会跟着增长，侧表的正确反应是**变长**而不是丢头。
    /// 所以要扣掉 `history` 的生长量，剩下的才是真被裁掉的那部分。
    pub fn sync(&mut self, history: usize, rows: usize, now: Option<u64>, scrolled_delta: u64) {
        let grew = if history >= self.history { (history - self.history) as u64 } else { 0 };
        let dropped = scrolled_delta.saturating_sub(grew);
        if self.entries.is_empty() {
            // 冷启动：直接铺满，行号从 0 起。
            self.base = 0;
            self.history = history;
            self.rows = rows;
            for i in 0..(history + rows) {
                self.entries.push_back(RowEntry {
                    abs_row: i as i64,
                    time: now,
                    mark: None,
                    wrap: false,
                });
            }
            return;
        }

        // 两条丢弃路径合起来才是「本批头部少了几条」：
        // - `trim_history`：用户把 scrollback 上限调小了，`history` 本身变小；
        // - `drop_front(dropped)`：已达上限，行被挤出顶部而 `history` 不变。
        self.trim_history(history);
        self.drop_front(dropped as usize);
        self.history = history;
        self.rows = rows;
        self.fit_tail(history, rows, now);
    }

    /// 同步「一次 reflow」后的侧表（`resize` 后调用）。
    ///
    /// 与 `sync` 的唯一区别：`history` 变大被解释为**旧行上溢**（缩窄时一条长行
    /// 拆成多条，多出来的部分被推到历史上）。这些行不是新输出，因此：
    ///
    /// 1. 头部插入 `k` 条，绝对行号向前延伸，`base` 相应回退；
    /// 2. 时间戳**继承**原头部那一刻，绝不盖上本次批次时刻——否则一次缩放
    ///    就会凭空多出一批「刚刚到达」的行，装订线时间列全是同一个新时刻。
    pub fn sync_reflow(&mut self, history: usize, rows: usize) {
        if self.entries.is_empty() {
            self.sync(history, rows, None, 0);
            return;
        }

        self.trim_history(history);

        if history > self.history {
            let k = history - self.history;
            let inherit = self.entries.front().and_then(|e| e.time);
            // 从**最靠近 base 的那一行**开始往前插：`push_front` 每插一条就
            // 成为新的头部，因此逆序推进才能让最终顺序仍是升序（base-k .. base-1）。
            for i in 0..k {
                let abs_row = self.base - 1 - i as i64;
                self.entries.push_front(RowEntry {
                    abs_row,
                    time: inherit,
                    mark: None,
                    wrap: false,
                });
            }
            self.base -= k as i64;
        }

        self.history = history;
        self.rows = rows;
        // reflow 不产生新内容，尾部只做长度对齐，不打时间戳。
        self.fit_tail(history, rows, None);
        // 头部扩展会让 `base` 变负。绝对行号一旦为负，「第几行」就没法当
        // 界面编号用了；这里整体平移回非负区，相对顺序（含时间戳、标记）
        // 一条不差，只是编号重新对齐到 0。
        self.normalize();
    }

    /// 把整表平移到「最老一条 = 0」。仅在 `base` 为负时生效。
    ///
    /// 平移是**全表一致**的：`entries` 与 `marks` 同步加同一个偏移量，
    /// 所以「哪条时间戳属于哪一行」不会错位——错的只会是绝对编号本身，
    /// 而编号本来就在 reflow 后被重排，UI 也在同帧整屏重绘。
    fn normalize(&mut self) {
        if self.base >= 0 {
            return;
        }
        let shift = -self.base;
        for e in self.entries.iter_mut() {
            e.abs_row += shift;
        }
        for (row, _) in self.marks.iter_mut() {
            *row += shift;
        }
        self.base = 0;
    }

    /// 历史裁剪：`history` 变小 k 行，头部整段丢弃、绝对行号随之推进。
    ///
    /// 这是唯一允许改动 `base` 的路径（除 reflow 头部扩展外）。裁剪后
    /// **保留下来的行其 `abs_row` 不变**——它们本来就是绝对号，只是更老了。
    fn trim_history(&mut self, history: usize) {
        if history >= self.history {
            return;
        }
        self.drop_front(self.history - history);
    }

    /// 丢掉头部 `k` 条，绝对行号整体前移。
    ///
    /// 这是**唯一**允许改动 `base` 的路径（除 reflow 头部扩展外）。裁剪后
    /// 保留下来的行其 `abs_row` 不变——它们本来就是绝对号，只是更老了。
    ///
    /// 两个调用方各管一类丢弃：`trim_history` 处理「上限被调小」，`sync` 的
    /// `dropped` 参数处理「已达上限、行被挤出」。后者在 2026-12 之前是**不存在**
    /// 的：上游 `history_size()` 到顶后恒定，代码只好让 `base` 永远停在原处，
    /// 于是时间戳 / 命令块 / 软折在长会话里整体错位，错位量随会话时长增长。
    fn drop_front(&mut self, k: usize) {
        let k = k.min(self.entries.len());
        if k == 0 {
            return;
        }
        for _ in 0..k {
            self.entries.pop_front();
        }
        self.base += k as i64;

        // 已被裁掉的历史标记一并清掉，避免无限增长。
        let base = self.base;
        if self.marks.first().is_some_and(|(r, _)| *r < base) {
            self.marks.retain(|(r, _)| *r >= base);
        }
    }

    /// 尾部对齐：不足则追加（时间戳留给调用方按「是否有内容」补），超出则截断。
    ///
    /// 这里**故意不按 `now` 打点**：`rows` 里绝大多数是还没被写过的空行，
    /// 若一律盖上时刻，`row_times` 会变成「整屏都有时间」，而界面要的是
    /// 「每个有内容的行各自的时间」。判定内容属于网格语义，由调用方补。
    fn fit_tail(&mut self, history: usize, rows: usize, now: Option<u64>) {
        let total = history + rows;
        while self.entries.len() < total {
            let abs_row = self.base + self.entries.len() as i64;
            self.entries.push_back(RowEntry { abs_row, time: now, mark: None, wrap: false });
        }
        while self.entries.len() > total {
            self.entries.pop_back();
        }
    }

    /// 记录一条 OSC 133 标记。
    ///
    /// `line0` 是标记出现那一刻的光标行（上游 `Line.0`）。必须在**该标记之前的
    /// 字节已推进、之后的字节尚未推进**时调用，否则锚点会落到别的行。
    pub fn note_mark(&mut self, mark: ShellMark, line0: i32) {
        let abs_row = self.abs_of(line0, self.history);
        // 同一行同一类标记只留第一条：shell 重复发 A 不应叠出两个块头。
        if self.marks.iter().rev().take(8).any(|(r, m)| *r == abs_row && *m == mark) {
            return;
        }
        self.marks.push((abs_row, mark));
        // 同时写到行上：装订线的符号列 / 折叠头读的是「这一行是什么角色」，
        // 若只存标记表，每帧都要对整表做一次线性查找才能知道某行画什么。
        // 语义取**该行第一个标记**——同一行里 A→B→C 连着来时，这行是提示符行。
        if let Some(idx) = usize::try_from(abs_row - self.base).ok() {
            if let Some(e) = self.entries.get_mut(idx) {
                if e.mark.is_none() {
                    e.mark = Some(mark);
                }
            }
        }
        const MAX_MARKS: usize = 16_384;
        if self.marks.len() > MAX_MARKS {
            let drop = self.marks.len() - MAX_MARKS;
            self.marks.drain(..drop);
        }
    }

    /// 给指定绝对行的条目打上折行标记。行不在表内则忽略。
    pub fn set_wrap(&mut self, abs_row: i64) {
        if let Some(idx) = usize::try_from(abs_row - self.base).ok() {
            if let Some(e) = self.entries.get_mut(idx) {
                e.wrap = true;
            }
        }
    }

    /// 给指定绝对行打时间戳（同一行只认第一次）。
    ///
    /// 「只认第一次」很关键：一行是被逐字符写出来的，每次都覆盖会把
    /// 「行首时间」变成「行尾时间」，装订线就会显示成「这一行写了多久」。
    pub fn stamp(&mut self, abs_row: i64, epoch_secs: u64) {
        if let Some(idx) = usize::try_from(abs_row - self.base).ok() {
            if let Some(e) = self.entries.get_mut(idx) {
                if e.time.is_none() {
                    e.time = Some(epoch_secs);
                }
            }
        }
    }

    /// 取一行的语义角色。
    pub fn role(&self, abs_row: i64) -> RowRole {
        let Some(idx) = usize::try_from(abs_row - self.base).ok() else {
            return RowRole::Plain;
        };
        let Some(e) = self.entries.get(idx) else {
            return RowRole::Plain;
        };
        if e.mark.is_some() {
            RowRole::Prompt
        } else if e.wrap {
            RowRole::Continuation
        } else {
            RowRole::Plain
        }
    }

    /// 行的显示号：软折续行返回 `None`（装订线画 `-`），其余返回绝对行号。
    pub fn display_no(&self, abs_row: i64) -> Option<i64> {
        match self.role(abs_row) {
            RowRole::Continuation => None,
            _ => Some(abs_row),
        }
    }

    /// 时间戳表（绝对行号 → epoch 秒），按行号升序。
    ///
    /// 与 `term-core` 的 `GridSnapshot::row_times` 同口径：升序是消费方
    /// 二分查找的前提，裁剪后仍需保持。
    pub fn row_times(&self) -> Vec<(i64, u64)> {
        self.entries
            .iter()
            .filter_map(|e| e.time.map(|t| (e.abs_row, t)))
            .collect()
    }

    /// 软折续行表（绝对行号），按升序。
    pub fn wraps(&self) -> Vec<i64> {
        self.entries.iter().filter(|e| e.wrap).map(|e| e.abs_row).collect()
    }

    /// 命令块聚合。口径与 `term-core::osc133::blocks_at` 完全一致——
    /// 直接复用同一个函数，避免两套状态机在边界情形上分叉。
    pub fn blocks(&self) -> Vec<CommandBlock<i64>> {
        term_core::osc133::blocks_at(
            self.marks.iter().map(|(row, mark)| (*row, to_core_mark(*mark))),
        )
    }

    /// 标记表（绝对行号），供折叠列直接用。
    pub fn marks(&self) -> &[(i64, ShellMark)] {
        &self.marks
    }

    /// 把一批标记换算成绝对行号并落表。
    ///
    /// `history` 必须是**这批字节推进之后**的值：`MarkAt::grid_line` 是相对
    /// 行号，与当时的 `history` 配对才能还原绝对位置。
    pub fn ingest_marks(&mut self, hits: &[MarkAt], history: usize) {
        for hit in hits {
            let abs_row = self.base + i64::from(hit.grid_line) + history as i64;
            self.marks.push((abs_row, hit.mark));
        }
        const MAX_MARKS: usize = 16_384;
        if self.marks.len() > MAX_MARKS {
            let drop = self.marks.len() - MAX_MARKS;
            self.marks.drain(..drop);
        }
    }

    /// 清空全部语义状态（清屏 / 清历史 / 换 shell 时调用）。
    pub fn reset(&mut self) {
        self.base = 0;
        self.entries.clear();
        self.history = 0;
        self.rows = 0;
        self.marks.clear();
    }

    /// 取「有内容的行」用：某绝对行是否已打时间戳。
    pub fn time_of(&self, abs_row: i64) -> Option<u64> {
        self.get(abs_row).and_then(|e| e.time)
    }

    /// 只清历史，保留可见区：把可见区整体搬到绝对行 0。
    pub fn drop_history(&mut self, rows: usize) {
        let keep = rows.min(self.entries.len());
        let start = self.entries.len() - keep;
        self.entries.drain(..start);
        self.base = 0;
        for (i, e) in self.entries.iter_mut().enumerate() {
            e.abs_row = i as i64;
        }
        self.history = 0;
        self.rows = rows;
        self.marks.clear();
    }

    /// 清除全部折行标记。reflow 后旧集合整体失效，由调用方重扫重建。
    ///
    /// 必须与 `set_wrap` 配套存在：只置位不清除的话，一次缩窄→拉宽的往返里
    /// 被拼回上一行的续行会永远留着标记，装订线在早已不是续行的地方画 `-`。
    pub fn clear_wraps(&mut self) {
        for e in self.entries.iter_mut() {
            e.wrap = false;
        }
    }

    /// 取绝对行区间对应的条目（越界返回 `None`）。
    pub fn get(&self, abs_row: i64) -> Option<&RowEntry> {
        usize::try_from(abs_row - self.base)
            .ok()
            .and_then(|i| self.entries.get(i))
    }
}

/// 本层的标记类型 → `term-core` 的标记类型。
///
/// 两边的 `CommandEnd` 载荷不同：本层用 `i32`（缺省即 0，shell 的 `D` 不带参数
/// 表示成功），term-core 用 `Option<i32>`（区分「没带参数」与「明确是 0」）。
/// 这里包成 `Some`——聚合器只关心退出码有没有值，而 OSC 133 语义里
/// `D` 无参数等价于退出码 0，不是「未知」。
fn to_core_mark(mark: ShellMark) -> term_core::osc133::Mark {
    use term_core::osc133::Mark;
    match mark {
        ShellMark::PromptStart => Mark::PromptStart,
        ShellMark::PromptEnd => Mark::PromptEnd,
        ShellMark::CommandStart => Mark::CommandStart,
        ShellMark::CommandEnd(code) => Mark::CommandEnd(Some(code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 冷启动：history=0、rows=3 → 铺出 0,1,2 三行。
    #[test]
    fn cold_start_fills_visible_rows() {
        let mut m = RowMeta::new();
        m.sync(0, 3, Some(100), 0);
        assert_eq!(m.len(), 3);
        assert_eq!(m.base(), 0);
        assert_eq!(m.newest(), 2);
        assert_eq!(m.row_times(), vec![(0, 100), (1, 100), (2, 100)]);
    }

    /// 新输出向下滚动：history 增加 1，绝对行号必须连续、不重叠。
    #[test]
    fn scroll_appends_contiguous_abs_rows() {
        let mut m = RowMeta::new();
        m.sync(0, 3, Some(100), 0);
        // 滚出 2 行历史：history=2, rows=3 → 共 5 行，绝对号 0..4
        m.sync(2, 3, Some(200), 0);
        assert_eq!(m.len(), 5);
        assert_eq!(m.newest(), 4);
        // 老行保留原时刻，新行拿新时刻
        assert_eq!(m.row_times(), vec![(0, 100), (1, 100), (2, 100), (3, 200), (4, 200)]);
    }

    /// 历史裁剪：history 变小 k 行，绝对行号**不得回退**，头部被丢。
    #[test]
    fn trim_keeps_abs_rows_monotonic() {
        let mut m = RowMeta::new();
        m.sync(0, 2, Some(10), 0); // 0,1
        m.sync(4, 2, Some(20), 0); // 共 6 行：0..5
        assert_eq!(m.newest(), 5);
        // 裁掉 3 行历史 → history 4→1
        m.sync(1, 2, None, 0);
        assert_eq!(m.len(), 3);
        // 保留下来的必然是最新那 3 行：绝对号 3,4,5
        assert_eq!(m.base(), 3);
        assert_eq!(m.newest(), 5);
        assert_eq!(m.row_times(), vec![(3, 20), (4, 20), (5, 20)]);
    }

    /// reflow 上溢：history 变大但**不是新输出**，不能盖本批时间戳。
    ///
    /// 这条同时锁住了「正常滚动 vs reflow 上溢」的区分：两者都让 `history`
    /// 变大，若用同一个入口处理，正常滚动会被误判成上溢、绝对行号漂成负数。
    #[test]
    fn reflow_overflow_inherits_time_not_batch_time() {
        let mut m = RowMeta::new();
        m.sync(0, 2, Some(10), 0); // 0,1 时刻 10
        // 缩窄导致 2 行上溢进历史：history 0→2，rows 仍 2 → 共 4 行
        m.sync_reflow(2, 2);
        assert_eq!(m.len(), 4);
        // 上溢出来的头部行继承 10，绝不能变成别的时刻
        assert_eq!(m.row_times(), vec![(0, 10), (1, 10), (2, 10), (3, 10)]);
        assert_eq!(m.base(), 0, "上溢后最老行的绝对号仍是 0");
    }

    /// 行号与上游相对行号互为逆运算。
    #[test]
    fn abs_and_line0_are_inverse() {
        let mut m = RowMeta::new();
        m.sync(3, 2, Some(1), 0); // 共 5 行，base=0
        for line0 in -3i32..2 {
            let abs = m.abs_of(line0, 3);
            assert_eq!(m.line0_of(abs, 3), line0, "line0={line0} abs={abs}");
        }
    }

    /// 软折续行不重复编号，角色为 Continuation。
    #[test]
    fn continuation_row_hides_its_number() {
        let mut m = RowMeta::new();
        m.sync(0, 3, Some(1), 0);
        m.set_wrap(1);
        assert_eq!(m.display_no(0), Some(0));
        assert_eq!(m.display_no(1), None, "续行不重复编号");
        assert_eq!(m.role(1), RowRole::Continuation);
        assert_eq!(m.wraps(), vec![1]);
    }

    /// 标记落表后聚合出命令块，且与内核同口径。
    #[test]
    fn marks_aggregate_into_command_blocks() {
        let mut m = RowMeta::new();
        m.sync(0, 4, Some(1), 0);
        m.note_mark(ShellMark::PromptStart, 0);
        m.note_mark(ShellMark::PromptEnd, 0);
        m.note_mark(ShellMark::CommandStart, 0);
        m.note_mark(ShellMark::CommandEnd(0), 2);
        let b = m.blocks();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].prompt_start, 0);
        assert_eq!(b[0].end, Some(2));
        assert_eq!(b[0].exit, Some(0));
        assert_eq!(m.role(0), RowRole::Prompt);
    }

    /// 裁剪后，落在被裁区域内的标记一并清除。
    #[test]
    fn trim_drops_marks_of_evicted_rows() {
        let mut m = RowMeta::new();
        m.sync(0, 2, Some(1), 0);
        m.sync(4, 2, Some(2), 0); // 0..5
        m.note_mark(ShellMark::PromptStart, -4); // abs 0
        m.note_mark(ShellMark::CommandStart, 0); // abs 4
        assert_eq!(m.marks().len(), 2);
        m.sync(1, 2, None, 0); // 裁掉 3 行 → base=3
        let kept: Vec<i64> = m.marks().iter().map(|(r, _)| *r).collect();
        assert_eq!(kept, vec![4], "只应留下仍在历史里的那条");
    }

    /// 上游的「推出顶部」计数包含**正常的行进历史**，侧表要扣掉它。
    ///
    /// 这条守的是「重复计数」那一侧的错误：未封顶时若把计数直接当裁剪量，
    /// 侧表就会一边因 `history` 增长而变长、一边丢头，行号凭空翻倍。
    #[test]
    fn sync_subtracts_history_growth_from_the_scroll_count() {
        let mut m = RowMeta::new();
        m.sync(0, 3, Some(1), 0);
        assert_eq!(m.len(), 3);

        // 3 行 → 5 行：history 涨 2，本批同时推出 2 行。两者是同一件事，
        // 净裁剪必须是 0——一条都不许丢。
        m.sync(2, 3, Some(2), 2);
        assert_eq!(m.base(), 0, "未封顶时的滚动不算裁剪");
        assert_eq!(m.len(), 5, "侧表要跟着 history 变长");

        // 封顶：history 不动，本批又推出 3 行 → 这 3 行是净裁剪。
        m.sync(2, 3, Some(3), 3);
        assert_eq!(m.base(), 3);
        assert_eq!(m.len(), 5, "长度不变：丢 3 条、补 3 条");
        assert_eq!(m.newest(), 7);
    }
}
