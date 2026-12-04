//! 单 cell 的物理像素尺寸：从 UI 度量一路透传到内核与 PTY。
//!
//! # 为什么需要它
//!
//! 终端协议里有两个地方**只认像素**、不认行列：
//!
//! 1. `CSI 14 t`（文本区像素尺寸查询）——上游内核用
//!    `num_cols * cell_width × num_lines * cell_height` 生成应答。若 cell 像素
//!    传 0，应答就是 `\x1b[4;0;0t`，调用方（图像协议、`vim` 的像素级布局、
//!    `chafa` / `sixel` 预览）据此算出 0×0 的画布，行为直接错。
//! 2. `TIOCSWINSZ` 的 `ws_xpixel` / `ws_ypixel`——多数系统忽略，但 X11 转发
//!    与少数 TUI 会读。
//!
//! 行列数与像素数是**两套独立事实**：行列由字体度量除出来，像素是度量本身。
//! 所以不能从行列反推像素（DPI 一换就错），必须由 UI 在 resize 时一并给出。
//!
//! # 为什么值类型放在 `term-core`
//!
//! `TermChannel`（本 crate）与 `Session`（本 crate）的签名都要带上它。放到
//! `term-io` 会让 `term-core` 反向依赖传输层，破坏 ADR-0014 的编译单元切分。
//!
//! # 0 的语义
//!
//! `0` 不是「一个 0 像素的格子」，而是**「这个来源不知道像素」**——首帧字体
//! 还没量到、串口通道没有窗口、测试替身没有渲染。消费方必须据此退化为
//! 「不填像素」，绝不能把 0 当成真实值去算应答。

/// 单 cell 的物理像素尺寸（**物理像素**，不是逻辑点）。
///
/// UI 侧的 `cell_w` / `cell_h` 是**逻辑点**（窗口坐标系）；跨过 DPI 边界时要乘
/// `pixels_per_point` 再填进来。之所以在这一层就做换算，是因为下游（PTY 的
/// `TIOCSWINSZ`、内核的 `CSI 14t` 应答）都只认物理像素，而逻辑点的换算
/// 依赖窗口的缩放因子——那是 UI 才知道的事，传过来时就已经算好。
///
/// 注意：这里刻意不写 UI 框架的名字。门禁 4 对 `term-core/src` 是无差别
/// 文本扫描（含注释），注释里点名 UI 栈也算命中——「不依赖 UI」的注释却写
/// 着 UI 框架名，正是那层检查要挡的暧昧。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellPixels {
    /// 单 cell 宽（物理像素）。`0` = 未知。
    pub width: u16,
    /// 单 cell 高（物理像素）。`0` = 未知。
    pub height: u16,
}

impl CellPixels {
    /// 不知道像素（首帧 / 串口 / 测试替身）。
    pub const UNKNOWN: Self = Self { width: 0, height: 0 };

    /// 构造；任一分量为 0 都视为「不知道」——半知的尺寸比不知道更危险，
    /// 它会算出一个方向正确、另一个方向为 0 的应答，调用方更难察觉。
    pub const fn new(width: u16, height: u16) -> Self {
        if width == 0 || height == 0 {
            return Self::UNKNOWN;
        }
        Self { width, height }
    }

    /// 是否真的知道像素。
    pub const fn is_known(self) -> bool {
        self.width != 0 && self.height != 0
    }

    /// 从逻辑点换算成物理像素。取整用 `round` 而不是截断：字体度量本来就
    /// 是浮点，截断会让每格少半个像素，乘上 200 列就是 100 像素的偏差。
    pub fn from_points(width: f32, height: f32, pixels_per_point: f32) -> Self {
        if !width.is_finite() || !height.is_finite() || pixels_per_point <= 0.0 {
            return Self::UNKNOWN;
        }
        let w = (width * pixels_per_point).round();
        let h = (height * pixels_per_point).round();
        if w < 1.0 || h < 1.0 {
            return Self::UNKNOWN;
        }
        Self::new(w.min(u16::MAX as f32) as u16, h.min(u16::MAX as f32) as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_rejects_half_known_sizes() {
        assert_eq!(CellPixels::new(0, 16), CellPixels::UNKNOWN);
        assert_eq!(CellPixels::new(8, 0), CellPixels::UNKNOWN);
        assert_eq!(CellPixels::new(8, 16), CellPixels { width: 8, height: 16 });
    }

    #[test]
    fn from_points_rounds_and_scales() {
        // 逻辑点 7.8×16，@2x → 15.6→16、32
        assert_eq!(
            CellPixels::from_points(7.8, 16.0, 2.0),
            CellPixels { width: 16, height: 32 }
        );
        // 非 2 倍：1.25 倍下 8.0×16.0 → 10、20
        assert_eq!(
            CellPixels::from_points(8.0, 16.0, 1.25),
            CellPixels { width: 10, height: 20 }
        );
    }

    #[test]
    fn from_points_degrades_on_bad_input() {
        assert_eq!(CellPixels::from_points(f32::NAN, 16.0, 2.0), CellPixels::UNKNOWN);
        assert_eq!(CellPixels::from_points(7.8, 16.0, 0.0), CellPixels::UNKNOWN);
        // 极小度量（首帧占位）也要退化为未知，而不是给 1×1
        assert_eq!(CellPixels::from_points(0.1, 0.1, 1.0), CellPixels::UNKNOWN);
    }
}
