//! 本帧的**原始**滚轮增量。
//!
//! egui 0.32 删掉了 `InputState::raw_scroll_delta`，只留 `smooth_scroll_delta`——
//! 后者是给「惯性滚动」用的：一帧只放出 `exponential_smooth_factor` 那一小段，
//! 余量留到后续帧慢慢追。对终端来说这是错的语义：
//!
//! * 终端滚动必须**行对齐**。用户滚一格要正好一行；平滑值四舍五入后要么 0、
//!   要么两帧后才凑够一行，手感变成「滚了没反应，然后一次跳两行」。
//! * 鼠标报告（`DECSET 1000/1006`）里回的滚轮事件也要一模一样：远端按行计数，
//!   平滑出来的小数没有意义。
//!
//! 所以这里从 `InputState::raw.events` 自己累加本帧的 `MouseWheel` 事件。
//! `unit` 的换算沿用 egui 的默认值（`InputOptions::line_scroll_speed` = 50，
//! `Page` 按整屏高），这样「一格」的量级与上游一致，只是不再被摊到多帧。

use eframe::egui;

/// egui 的 `InputOptions::line_scroll_speed` 默认值（非 web 平台）。
const LINE_SCROLL_SPEED: f32 = 50.0;

/// 本帧全部滚轮事件的合计增量（逻辑点）。水平分量同样返回。
pub(in crate::ui) fn raw_scroll(ui: &egui::Ui) -> egui::Vec2 {
    raw_scroll_in(ui.ctx())
}

/// 同 [`raw_scroll`]，只是手里只有 `Context`。
pub(in crate::ui) fn raw_scroll_in(ctx: &egui::Context) -> egui::Vec2 {
    ctx.input(|i| {
        let page_h = i.viewport_rect().height();
        i.raw
            .events
            .iter()
            .fold(egui::Vec2::ZERO, |acc, event| match event {
                egui::Event::MouseWheel { unit, delta, .. } => {
                    let d = match unit {
                        egui::MouseWheelUnit::Point => *delta,
                        egui::MouseWheelUnit::Line => *delta * LINE_SCROLL_SPEED,
                        egui::MouseWheelUnit::Page => *delta * page_h,
                    };
                    acc + d
                }
                _ => acc,
            })
    })
}
