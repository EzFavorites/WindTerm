//! 工具栏 `ⓘ` 的会话属性浮层。
//!
//! owner 原版里 `ⓘ` 点开的是一个贴着图标的小面板：前三行（Url / Connect Time /
//! Elapsed Time）右侧各有一枚复制图标，一条细分隔线之后是 Buffer Lines /
//! Buffer Characters；顶部一枚指向 `ⓘ` 的小三角，点别处即收回。
//!
//! # 为什么独立成文件
//!
//! `tool_bar.rs` 已经贴着 500 代码行门禁，而浮层的内容、时间格式化与复制图标
//! 加起来远超那点余量。这里只认一份只读 [`Props`]，夹具与生产都调同一个 [`draw`]
//! ——组件图因此不可能画出一份「夹具专属」的属性面板。
//!
//! 数据全部来自当前 tab 的真实状态：地址取地址栏当前显示的串，连接时刻取
//! `Tab.connected_at`（连上边沿记下、断开不清），字节数取原始字节环的累计值。

use crate::ui::*;
use chrono::{Datelike, Timelike};
use term_app::i18n::Lang;
use term_core::session_runtime::SessionId;
use term_core::theme::CHROME_SCALE;

/// 窗口上的投影态：哪条会话的 `ⓘ` 开着，锚点（图标命中矩形）在哪。
///
/// 与 `AddressBar` 同类——带一个每帧重取的矩形，不进 `ViewState`。
/// 整个窗口只留一份，所以点别的 `ⓘ` 会直接切换过去，不会两层叠着。
#[derive(Clone, Copy)]
pub(in crate::ui) struct SessionPropertyState {
    pub session: SessionId,
    pub anchor: egui::Rect,
}

/// 一帧里浮层需要的全部只读输入（owned 字符串：绘制期不借 `Tab`）。
pub(in crate::ui) struct Props {
    pub url: String,
    pub connected_at: Option<u64>,
    pub elapsed_secs: Option<u64>,
    pub buffer_lines: u64,
    pub buffer_bytes: u64,
    pub anchor: egui::Rect,
    pub lang: Lang,
    /// 刚由 `ⓘ` 点开的那一帧：这一次点击不算「点到别处」。
    pub just_opened: bool,
}

/// 从一条真实 tab 投影出属性面板的数据。`now` 由调用方注入（生产是
/// `now_secs()`，夹具钉死），所以出图不会随时间漂。
pub(in crate::ui) fn from_tab(
    tab: &Tab,
    anchor: egui::Rect,
    lang: Lang,
    now: u64,
    just_opened: bool,
) -> Props {
    Props {
        url: crate::ui::address::display_target(&tab.config),
        connected_at: tab.connected_at,
        elapsed_secs: tab.connected_at.map(|at| now.saturating_sub(at)),
        buffer_lines: buffer_lines(tab),
        buffer_bytes: tab.raw.ring.total(),
        anchor,
        lang,
        just_opened,
    }
}

/// 快照的行数；快照还没起来时用原始字节环里的换行数兜底。
fn buffer_lines(tab: &Tab) -> u64 {
    let from_grid = tab.snapshot.history.max(tab.view.history);
    if from_grid > 0 {
        return from_grid as u64;
    }
    let ring = &tab.raw.ring;
    ring.take(ring.first(), ring.len())
        .iter()
        .filter(|&&b| b == b'\n')
        .count() as u64
}

/// `YYYY年M月D日 CST HH:MM:SS`（UTC+8）；无连接时刻显示 `-`。
fn connect_text(at: Option<u64>) -> String {
    let Some(at) = at else { return "-".to_string() };
    let Some(utc) = chrono::DateTime::from_timestamp(at as i64, 0) else {
        return "-".to_string();
    };
    // 偏移 8h 恒合法，但这条不许是 panic：拿不到就照「没有连接时刻」显示 `-`。
    let Some(offset) = chrono::FixedOffset::east_opt(8 * 3600) else {
        return "-".to_string();
    };
    let cst = utc.with_timezone(&offset);
    format!(
        "{}年{}月{}日 CST {:02}:{:02}:{:02}",
        cst.year(), cst.month(), cst.day(), cst.hour(), cst.minute(), cst.second()
    )
}

/// `HH:MM:SS`；小时不取模（原版 14:45:41 这种长会话照实显示）。
fn elapsed_text(secs: Option<u64>) -> String {
    let Some(secs) = secs else { return "-".to_string() };
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

/// 两枚叠放的圆角小方框：原版的「复制」图标就是这么画的。
fn paint_copy(p: &egui::Painter, r: egui::Rect, ink: egui::Color32, bg: egui::Color32) {
    let st = egui::Stroke::new(1.0, ink);
    p.rect_stroke(r.translate(egui::vec2(2.0, 2.0)), 1.5, st);
    p.rect_filled(r, 1.5, bg);
    p.rect_stroke(r, 1.5, st);
}

/// 画浮层本体。`close` 由调用方在返回后写回窗口状态（Area 的借用里不能改窗口）。
pub(in crate::ui) fn draw(ctx: &egui::Context, props: &Props, close: &mut bool) {
    const W: f32 = 320.0;
    const PAD_X: f32 = 6.0;
    const PAD_Y: f32 = 6.0;
    const LABEL_W: f32 = 110.0;
    const GAP: f32 = 10.0;
    const ROW_H: f32 = 18.0;
    const COPY_W: f32 = 9.0;

    let font = crate::ui::type_scale::font(crate::ui::type_scale::SIZE_BODY);
    let ink = crate::theme::chrome(CHROME_SCALE.text);
    let bg = super::popup_bg();
    let border = crate::theme::chrome(CHROME_SCALE.border);
    // 锚在 ⓘ 下方；小三角的尖端对准图标中心（见下面的 triangle）。
    let pos = egui::pos2(props.anchor.center().x - 30.0, props.anchor.bottom() + 5.0);

    let response = egui::Area::new(egui::Id::new("session_property_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .pivot(egui::Align2::LEFT_TOP)
        // 夹具把 i.time 钉在 0；淡入会把底色合成成别的颜色。
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_width(W);
            egui::Frame::none()
                .fill(bg)
                .stroke(egui::Stroke::new(1.0, border))
                .rounding(3.0)
                .inner_margin(egui::Margin::symmetric(PAD_X, PAD_Y))
                .show(ui, |ui| {
                    let inner = ui.min_rect();
                    let label_right = inner.left() + LABEL_W;
                    let value_x = label_right + GAP;
                    let copy_x = inner.right() - COPY_W;
                    let rows = [
                        (t(props.lang, "Url"), props.url.clone(), true),
                        (t(props.lang, "Connect Time"), connect_text(props.connected_at), true),
                        (t(props.lang, "Elapsed Time"), elapsed_text(props.elapsed_secs), true),
                        (t(props.lang, "Buffer Lines"), props.buffer_lines.to_string(), false),
                        (
                            t(props.lang, "Buffer Characters"),
                            format!("{} {}", props.buffer_bytes, t(props.lang, "Bytes")),
                            false,
                        ),
                    ];
                    let p = ui.painter();
                    let mut y = inner.top();
                    for (i, (label, value, copyable)) in rows.iter().enumerate() {
                        if i == 3 {
                            // 分隔线在第 3 行与 Buffer Lines 之间（原版同一位置）。
                            p.line_segment(
                                [
                                    egui::pos2(inner.left(), y - 3.0),
                                    egui::pos2(inner.right(), y - 3.0),
                                ],
                                egui::Stroke::new(1.0, border),
                            );
                        }
                        let galley = p.layout_no_wrap(label.to_string(), font.clone(), ink);
                        p.galley(egui::pos2(label_right - galley.size().x, y), galley, ink);
                        p.text(egui::pos2(value_x, y), egui::Align2::LEFT_TOP,
                            value, font.clone(), ink);
                        if *copyable {
                            let icon = egui::Rect::from_min_size(
                                egui::pos2(copy_x, y), egui::vec2(COPY_W, COPY_W));
                            let hit = icon.expand(2.0);
                            let resp = ui.interact(
                                hit,
                                egui::Id::new(("session_property_copy", i)),
                                egui::Sense::click(),
                            );
                            paint_copy(p, icon, if resp.hovered() { border } else { ink }, bg);
                            if resp.clicked() {
                                ctx.copy_text(value.clone());
                            }
                        }
                        y += ROW_H;
                    }
                });
            // 顶部指向 ⓘ 的实心小三角：与底色同色，画在描边之上盖住那条边。
            let tip_x = props.anchor.center().x.clamp(pos.x + 8.0, pos.x + W - 8.0);
            let top = ui.min_rect().top();
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(tip_x, top),
                    egui::pos2(tip_x - 5.0, top + 6.0),
                    egui::pos2(tip_x + 5.0, top + 6.0),
                ],
                bg,
                egui::Stroke::NONE,
            ));
        });
    // 开那一帧的点击不算「点到别处」，否则浮层会在打开的同一帧立刻收回。
    if !props.just_opened && response.response.clicked_elsewhere() {
        *close = true;
    }
}
