//! `Show tooltip` 页（视觉基线 `30` / `31`）：Match + `Tooltip:` 框 + Mark 两行。
//!
//! 与 `Send text` 页的区别：中间那块不再是「发送内容 + 发送条件 + 延迟」，而是
//! 一段**提示内容**（纯文本）。真正的脚本片段走 `Send text` 页的 `Script` 选项卡，
//! 这里不再保留没有求值后端的假 `Script` 选项卡。页脚主按钮是 `Next`。

use super::fields::{label_ul, mono, multiline, rgb};
use super::View;
use crate::ui::view::trigger_pages_spec as ps;
use crate::ui::view::trigger_spec as spec;
use crate::ui::view::trigger_spec::color as c;
use crate::ui::*;

fn origin(o: egui::Pos2) -> egui::Pos2 {
    o + egui::vec2(spec::BODY.0, spec::BODY.1)
}

/// 画整页。
pub(in crate::ui) fn page(
    ui: &mut egui::Ui,
    o: egui::Pos2,
    view: &mut View,
    rule: &mut crate::ui::dialogs::triggers::model::Rule,
) {
    use ps::tooltip as tt;
    let base = origin(o);
    super::edit::match_box(ui, base, rule, tt::MATCH_H, true);

    label_ul(ui, base.x, base.y + tt::LABEL_Y + super::fields::FS / 2.0, "Tooltip:", 'T');

    let box_r = egui::Rect::from_min_size(
        base + egui::vec2(tt::BOX.0, tt::BOX.1),
        egui::vec2(tt::BOX.2, tt::BOX.3),
    );
    let hint = format!("{}\n{}", tt::HINT[0], tt::HINT[1]);
    multiline(ui, box_r, &mut rule.config.tooltip.text, &hint, false);

    // 右端 `Captures` 标签：这一页只有纯文本，没有第二套脚本求值路径。
    let p = ui.painter().clone();
    let tabs = egui::Rect::from_min_size(
        base + egui::vec2(0.0, tt::MODE_TABS_TOP),
        egui::vec2(spec::BODY.2, tt::MODE_TABS_H),
    );
    p.line_segment(
        [tabs.left_bottom(), tabs.right_bottom()],
        egui::Stroke::new(0.75, rgb(c::FIELD_LINE)),
    );
    let cap = egui::Rect::from_min_size(
        egui::pos2(tabs.right() - tt::CAPTURES_W, tabs.top()),
        egui::vec2(tt::CAPTURES_W, tabs.height()),
    );
    p.text(
        cap.right_center(),
        egui::Align2::RIGHT_CENTER,
        "Captures",
        mono(super::fields::FS),
        rgb(c::TEXT_2),
    );
    if ui.allocate_rect(cap, egui::Sense::click()).clicked() {
        view.toggle_at(super::Open::Captures, cap);
    }

    let style = rule.config.mark.mark_style.label().to_owned();
    super::edit::mark_row(
        ui,
        base,
        super::edit::MarkRow {
            top: tt::MARK_STYLE_TOP,
            name: "Mark Style:",
            value: &style,
            swatch: None,
            open: super::Open::LineStyle,
        },
        view,
    );
    let color = super::edit::color_label(&rule.config.mark.mark_color);
    let swatch = super::style::color_of(&rule.config.mark.mark_color);
    super::edit::mark_row(
        ui,
        base,
        super::edit::MarkRow {
            top: tt::MARK_COLOR_TOP,
            name: "Mark Color:",
            value: &color,
            swatch: Some(swatch),
            open: super::Open::MarkColor,
        },
        view,
    );
    super::sync_actions(rule);
}
