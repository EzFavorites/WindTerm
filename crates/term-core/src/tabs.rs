//! 制表位表（`HT` / `CSI I` / `CSI Z` / `CSI g` 的落点）。
//!
//! 为什么单开一个文件：`vt.rs` 已登记在 `scripts/verify.sh` 的 `CRATES_SZ_DEBT`
//! 里（>500 代码行），再往里塞制表位的查找逻辑只会让它更难读。这里只有四件事：
//! 记一张「哪些列是制表位」的表、按表前后走、按 `CSI g` 的语义清、以及按列数
//! 补齐 / 截断。
//!
//! 表是一张 `Vec<bool>`，长度恒等于 `cols`。默认每 8 列一个（DEC / VT 惯例，
//! 也是 `CSI ? 5 W` 的语义）。列宽变化时表要跟着变：变宽补默认周期，变窄
//! 截断——**不能**整体重建，否则用户用 `ESC H` 设的位会被静默抹掉。
//!
//! 所有查找都带边界钳制：到边界停在最后一列 / 第一列，不 panic、不回绕。
//! 一次 HT 越过整张表就停在末列，这是原版行为。

use vte::ansi::TabulationClearMode;

/// 制表位表：第 `i` 位为 `true` 表示第 `i` 列（0 起）是一个制表位。
#[derive(Clone, Debug)]
pub struct TabStops {
    stops: Vec<bool>,
}

impl TabStops {
    /// 默认每 8 列一个制表位。
    pub fn default_for(cols: usize) -> Self {
        let stops = (0..cols).map(|c| c % 8 == 0).collect();
        Self { stops }
    }

    /// `resize` 用：长度对齐新列数。
    ///
    /// 变宽只补默认周期（不猜测用户想要什么），变窄截断。旧位一律保留，
    /// 所以「先 `ESC H` 设一个非 8 的位、再拉宽窗口」不会丢那个位。
    pub fn resize(&mut self, cols: usize) {
        let old_len = self.stops.len();
        if cols < old_len {
            self.stops.truncate(cols);
        } else {
            self.stops.reserve(cols - old_len);
            for c in old_len..cols {
                self.stops.push(c % 8 == 0);
            }
        }
    }

    /// `ESC H`：把当前列设成制表位。列宽之外无操作。
    pub fn set(&mut self, col: usize) {
        if let Some(slot) = self.stops.get_mut(col) {
            *slot = true;
        }
    }

    /// `CSI ? 5 W`（`HTS`）：恢复每 `interval` 列一个制表位。
    ///
    /// `vte` 只对参数 5 派发这个回调，所以这里的 `interval` 恒为 8；保留参数
    /// 是为了回调签名一致，非 8 的间隔本版不做（`interval == 0` 也按 8 走）。
    pub fn reset_interval(&mut self, interval: u16) {
        let step = if interval == 0 { 8 } else { interval as usize };
        for (c, slot) in self.stops.iter_mut().enumerate() {
            *slot = c % step == 0;
        }
    }

    /// `CSI Ps g`：0 = 清当前列，3 = 全清。
    pub fn clear(&mut self, mode: TabulationClearMode, col: usize) {
        match mode {
            TabulationClearMode::Current => self.clear_current(col),
            TabulationClearMode::All => self.clear_all(),
        }
    }

    /// 清当前列（`CSI 0 g`）。
    pub fn clear_current(&mut self, col: usize) {
        if let Some(slot) = self.stops.get_mut(col) {
            *slot = false;
        }
    }

    /// 全清（`CSI 3 g`）。
    pub fn clear_all(&mut self) {
        for slot in &mut self.stops {
            *slot = false;
        }
    }

    /// 从 `col` 出发向右找下一个制表位，跳 `count` 个。
    ///
    /// 起点本身不算命中：光标已经停在位上时仍要走到下一个，这是 HT 的语义。
    /// 次数耗尽前没有位可跳时停在最后一列。
    pub fn next(&self, col: usize, count: u16) -> usize {
        let cols = self.stops.len();
        let col = col.min(cols.saturating_sub(1));
        let mut left = count;
        for c in (col + 1)..cols {
            if self.stops[c] {
                left = left.saturating_sub(1);
                if left == 0 {
                    return c;
                }
            }
        }
        // 走完表：停在最后一列（不许越过，也不许停在中间的空列）。
        cols.saturating_sub(1)
    }

    /// 从 `col` 出发向左找上一个制表位，跳 `count` 个。
    pub fn prev(&self, col: usize, count: u16) -> usize {
        let col = col.min(self.stops.len().saturating_sub(1));
        let mut left = count;
        for c in (0..col.max(1)).rev() {
            if self.stops[c] {
                left = left.saturating_sub(1);
                if left == 0 {
                    return c;
                }
            }
        }
        // 没有更前的位：停在第一列。
        0
    }

    /// 当前哪些列是制表位。
    #[cfg(test)]
    pub fn flags(&self) -> &[bool] {
        &self.stops
    }
}

#[cfg(test)]
#[path = "tabs_tests.rs"]
mod tabs_tests;