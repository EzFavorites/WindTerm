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
    p.rect_stroke(r.translate(egui::vec2(2.0, 2.0)), 1.5, st, egui::StrokeKind::Outside);
    p.rect_filled(r, 1.5, bg);
    p.rect_stroke(r, 1.5, st, egui::StrokeKind::Outside);
}

/// 画浮层本体。`close` 由调用方在返回后写回窗口状态（Area 的借用里不能改窗口）。
pub(in crate::ui) fn draw(ctx: &egui::Context, props: &Props, close: &mut bool) {
    const W: f32 = 380.0;
    const PAD_X: f32 = 6.0;
    const PAD_Y: f32 = 6.0;
    /// 标签列宽的下限；本页最长标签更宽时按实测加宽（见下面的 `label_w`）。
    const LABEL_W: f32 = 110.0;
    /// 实测最长标签之外再留的空隙。标签按右缘对齐，所以这多出来的宽度就是
    /// 最长标签墨迹到面板内缘的距离。
    const LABEL_PAD: f32 = 13.0;
    const GAP: f32 = 10.0;
    const ROW_H: f32 = 18.0;
    const COPY_W: f32 = 9.0;
    /// 值与复制图标之间的空隙：长值到这里为止，不再压在图标上。
    const COPY_GAP: f32 = 4.0;
    /// 面板**内宽**。`Frame` 的底色与描边按 `content_ui.min_rect() + inner_margin` 画，
    /// 所以列宽、图标位置一律按内宽算：拿面板外宽 W 排内容会左右各溢出 `PAD_X`。
    const INNER_W: f32 = W - 2.0 * PAD_X;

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
            egui::Frame::NONE
                .fill(bg)
                .stroke(egui::Stroke::new(1.0, border))
                .corner_radius(3.0)
                .inner_margin(egui::Margin::symmetric(PAD_X as i8, PAD_Y as i8))
                .show(ui, |ui| {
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
                    // 标签列宽按本页最长标签**实测**（同 `kit/form.rs::label_col` 的套路）：
                    // 写死的 110 只放得下 15 个等宽字符，`Buffer Characters`（实测 ≈116.5）
                    // 顶穿面板左缘，其余标签却右对齐在 145——同一列两条基线。
                    let label_w = rows
                        .iter()
                        .map(|(label, ..)| {
                            ui.ctx().fonts_mut(|f| {
                                f.layout_no_wrap(label.to_string(), font.clone(), ink)
                                    .size()
                                    .x
                            })
                        })
                        .fold(0.0_f32, f32::max)
                        .max(LABEL_W)
                        + LABEL_PAD;
                    // 先把整块内宽与总高**占住**：`Frame::Prepared::paint` 画的矩形是
                    // `content_ui.min_rect() + inner_margin`，而 painter 画的文字与线不登记
                    // 空间——旧版 min_rect 只剩三次 `ui.interact` 的 13×13，于是面板底色只
                    // 画出一个小方块、分隔线零长、复制图标落在面板左缘。
                    let content_top = ui.cursor().min.y;
                    ui.allocate_space(egui::vec2(INNER_W, rows.len() as f32 * ROW_H));
                    let left = pos.x + PAD_X;
                    let right = pos.x + W - PAD_X;
                    let label_right = left + label_w;
                    let value_x = label_right + GAP;
                    let copy_x = right - COPY_W;
                    // 一行的值最长写到这儿，不再压在复制图标上。
                    let value_w = (copy_x - COPY_GAP - value_x).max(0.0);
                    let p = ui.painter();
                    for (i, (label, value, copyable)) in rows.iter().enumerate() {
                        let y = content_top + i as f32 * ROW_H;
                        if i == 3 {
                            // 分隔线在第 3 行与 Buffer Lines 之间（原版同一位置）。
                            p.line_segment(
                                [egui::pos2(left, y - 3.0), egui::pos2(right, y - 3.0)],
                                egui::Stroke::new(1.0, border),
                            );
                        }
                        let galley = p.layout_no_wrap(label.to_string(), font.clone(), ink);
                        p.galley(egui::pos2(label_right - galley.size().x, y), galley, ink);
                        // 值按 value_w 截断：夹具那条 `ssh://…` 实测 208 宽 < 219 可用宽，
                        // 整条写完；更长才在末尾补 `…`。
                        let mut job = egui::text::LayoutJob::default();
                        job.append(value, 0.0, egui::TextFormat::simple(font.clone(), ink));
                        job.wrap = egui::text::TextWrapping::truncate_at_width(value_w);
                        p.galley(egui::pos2(value_x, y), p.layout_job(job), ink);
                        if *copyable {
                            // 行内垂直居中：9 高的图标顶对齐会在 18 高的行里贴上一沿。
                            let icon = egui::Rect::from_min_size(
                                egui::pos2(copy_x, y + (ROW_H - COPY_W) * 0.5),
                                egui::vec2(COPY_W, COPY_W),
                            );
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
                    }
                });
            // 顶部指向 ⓘ 的实心小三角：与底色同色，**尖端顶到面板上沿之外**、底边压在
            // 描边内侧盖住那一段。旧版把整个三角画在面板内：面板底色与三角同色，
            // 面板画满宽度后三角就融进底色，指针看不见。
            let tip_x = props.anchor.center().x.clamp(pos.x + 8.0, pos.x + W - 8.0);
            let top = ui.min_rect().top();
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(tip_x, top - 5.0),
                    egui::pos2(tip_x - 5.0, top + 1.0),
                    egui::pos2(tip_x + 5.0, top + 1.0),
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
