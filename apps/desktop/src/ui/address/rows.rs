//! 地址栏下拉的**一行**：类别（绿）+ 菱形图标 + 名称 + 目标串（蓝）+ 动作提示（青）。
//!
//! # 与视觉基线的关系
//!
//! 四栏的观感照 `shell::popup_lists::draw_address_dropdown`
//! （`06-button-popups/11-address-bar-down.png` 的逐字节基线源）：那一列绿字、
//! 那颗四色菱形、链接蓝的地址、青蓝的动作提示都是**同一个组件**的不同实例。
//! 所以颜色与图标一律从那边取（只有可见性被放宽），本文件一个颜色字面量都
//! 不写——两份拷贝迟早会漂，而基线图不许跟着漂。
//!
//! # 与视觉基线的一处**故意**不同
//!
//! 视觉基线那两行是静态图；这里每行是**可点击控件**，选中态铺
//! `CHROME_SCALE.selected`、悬停铺 `hover`。
//!
//! 基线里 `Alt+1` / `Alt+2` 那两列**不画**：本仓没有 `Alt+n` 的默认绑定
//! （只有 `Alt+T, Alt+N` 的Margin number），画出来只会骗用户去按一个
//! 不存在的快捷键。动作提示（`switch to tab` / `connect`）照旧画。

use eframe::egui;
use term_app::address::Candidate;
use term_app::i18n::Lang;
use term_core::theme::CHROME_SCALE;

use crate::ui::shell::{action_cyan, address_blue, draw_session_glyph, group_green, paint_right};
use crate::ui::t;

use super::plan;
use term_core::session::{Protocol, SessionConfig};

/// 激活态原位的 URL：照 owner 素材，空用户位的 SSH 写成 `ssh:///host`（默认端口省略）。
pub(in crate::ui) fn display_target(config: &SessionConfig) -> String {
    let rendered = plan::config_target(config);
    if config.protocol != Protocol::Ssh || !config.username.trim().is_empty() {
        return rendered;
    }
    let port = if config.port != 0 && config.port != Protocol::Ssh.default_port() {
        format!(":{}", config.port)
    } else {
        String::new()
    };
    format!("ssh:///{}{}", config.host.trim(), port)
}

/// `ssh:///host` 是**展示**形态（空用户位），解析前折回 `ssh://host`。
pub(in crate::ui) fn normalize_input(text: &str) -> String {
    text.replace("ssh:///", "ssh://")
}

/// 断开态地址栏右端第一颗：`↻`（刷新 / 重连）。裸图标，与 `▾` / `⋮` 同档墨色。
pub(in crate::ui) fn paint_reconnect(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    const RAD: f32 = 6.5;
    const SWEEP: f32 = 0.82 * std::f32::consts::TAU;
    let center = r.center();
    let pts: Vec<_> = (0..=24)
        .map(|i| {
            let a = (i as f32 / 24.0) * SWEEP;
            egui::pos2(center.x + RAD * a.cos(), center.y + RAD * a.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, egui::Stroke::new(1.2, c)));
    let end = egui::pos2(center.x + RAD * SWEEP.cos(), center.y + RAD * SWEEP.sin());
    let a = SWEEP;
    let tangent = egui::vec2(-a.sin(), a.cos());
    let normal = egui::vec2(tangent.y, -tangent.x);
    let back = end - tangent * 4.0;
    let stroke = egui::Stroke::new(1.2, c);
    p.line_segment([back + normal * 2.5, end], stroke);
    p.line_segment([back - normal * 2.5, end], stroke);
}

/// 类别列的宽度。与 `popup_lists::draw_address_dropdown` 的 `group_w` 同值：
/// 两处画的是同一列，宽一格就会让两个弹层的地址起点差几个像素。
const GROUP_W: f32 = 92.0;
/// 菱形中心相对类别列右缘的偏移（同上）。
const ICON_INSET: f32 = 14.0;
/// 名称列起点：菱形右缘再留 8 点（同上）。
const NAME_INSET: f32 = 32.0;
/// 行内左右留白。
const PAD_X: f32 = 6.0;
/// 名称与目标串之间、目标串与提示之间的空气。
const GAP: f32 = 10.0;

/// 画一行候选，返回它的 `Response`（调用方据此判 `clicked()`）。
///
/// `selected` 由键盘的选中下标决定；鼠标悬停在**未选中**的行上只铺一层更淡的
/// `hover`，不改变选中下标——否则指针飘过一行就会把回车打到那行上。
pub(in crate::ui) fn draw_candidate_row(
    ui: &mut egui::Ui,
    lang: Lang,
    candidate: &Candidate,
    selected: bool,
) -> egui::Response {
    let row_h = ui.text_style_height(&egui::TextStyle::Button)
        + 2.0 * ui.spacing().button_padding.y;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), row_h),
        egui::Sense::click(),
    );
    if selected {
        ui.painter()
            .rect_filled(rect, 0.0, crate::theme::chrome(CHROME_SCALE.selected));
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, 0.0, crate::theme::chrome(CHROME_SCALE.hover));
    }

    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_color = crate::theme::chrome(CHROME_SCALE.text);
    let mid_y = rect.center().y;
    let painter = ui.painter();

    // ① 类别（绿）：`Opened` / `Session` / `Host`，与视觉基线那一列同一句话。
    painter.text(
        egui::pos2(rect.left() + PAD_X, mid_y),
        egui::Align2::LEFT_CENTER,
        t(lang, candidate.kind.label()),
        font.clone(),
        group_green(),
    );
    // ② 菱形（四色）：视觉基线里每行地址左侧那个会话标记。
    draw_session_glyph(painter, rect.left() + GROUP_W + ICON_INSET, mid_y);

    // ③ 名称。宽度要量出来才知道目标串从哪儿开始。
    let name_x = rect.left() + GROUP_W + NAME_INSET;
    let name = painter.layout_no_wrap(candidate.label.clone(), font.clone(), text_color);
    let name_w = name.size().x;
    painter.galley(
        egui::pos2(name_x, mid_y - name.size().y / 2.0),
        name,
        text_color,
    );

    // ④ 右端动作提示（青），右对齐。`Alt+n` 那列刻意不画：没有真绑定。
    let hint = plan::hint_text(lang, &candidate.hint);
    let mut right = rect.right() - PAD_X;
    if !hint.is_empty() {
        right -= paint_right(ui, painter, right, mid_y, &hint, &font, action_cyan()) + GAP;
    }

    // ⑤ 目标串（链接蓝），紧跟在名称后面。`label` 与 `target` 相同时不重复写
    // 一遍——最近使用那一段两者都是裸地址串（见 `plan::candidates`）。
    if candidate.target != candidate.label {
        let target_x = name_x + name_w + GAP;
        if target_x < right {
            painter.text(
                egui::pos2(target_x, mid_y),
                egui::Align2::LEFT_CENTER,
                candidate.target.clone(),
                font,
                address_blue(),
            );
        }
    }
    response
}
