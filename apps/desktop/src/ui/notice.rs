//! （`docs/design/10-crash-hardening.md`）的一行提示条。
//!
//! 两件事共用这一条：**界面某帧内部出错**（说明进程还活着、只是跳过了一帧）
//! 与**上次没走正常退出**（说明恢复自最近留存点、可能丢了几行输出）。
//!
//! # 为什么是浮层而不是界面上的一条固定带
//!
//! 它一天可能都不出现一次，占一行固定高度等于让每次启动都为一次崩溃买单——所有
//! 视觉基线也会跟着整体位移。浮层（`Order::Foreground`）只在真有话说的时候存在，
//! 出现时压在终端区上，不影响任何面板的布局计算。
//!
//! # 为什么画在最前而不是最后
//!
//! 提示条**必须**在可能崩溃的那段代码之前画出来：`catch_unwind` 吞掉 panic
//! 之后本帧剩下的一半不会再执行，画在最后的提示条就永远不会出现。前景层保证它
//! 就算先画也在最上面。

use crate::ui::*;
use term_app::i18n::Lang;
use term_core::theme::CHROME_SCALE;

/// 提示的性质决定配色与措辞的分量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum NoticeKind {
    /// 上次没走正常退出，已恢复最近一次留存。
    Recovered,
    /// 界面某帧内部出错，已跳过该帧。
    UiPanic,
    /// 错误类提示（转义写错 / 偏好写盘冲突 / 待发送被丢弃）。
    ///
    /// 与那两条一样走 `Order::Foreground`：状态栏左区在连接 / 隧道 / 日志
    /// 状态下会被更高优先级标签占住，单靠 `log_note` 会把这类提示吃掉。
    Error,
}

/// 一条提示。
pub(in crate::ui) struct Notice {
    pub(in crate::ui) kind: NoticeKind,
    text: String,
}

impl Notice {
    /// 「恢复自上次留存」：说清**恢复到了哪一刻**以及可能丢了什么。
    pub(in crate::ui) fn recovered(saved_at: Option<u64>, now: u64) -> Self {
        let ago = match saved_at {
            Some(at) => format!("{} 秒", now.saturating_sub(at)),
            None => String::new(),
        };
        Self {
            kind: NoticeKind::Recovered,
            text: format!("上次未正常退出，已恢复到 {ago}前的留存点（这段时间的输出可能丢失）"),
        }
    }

    /// 「这一帧画崩了」：把次数与原因一起说，用户才知道要不要重启。
    pub(in crate::ui) fn ui_panic(times: u32, reason: &str) -> Self {
        Self {
            kind: NoticeKind::UiPanic,
            // 原因可能很长（unwrap 的整段格式化消息），截一段就够定位；完整文本
            // 已经在 stderr 上。
            text: format!("界面内部错误（第 {times} 次，已跳过该帧，会话未受影响）：{}", clip(reason)),
        }
    }

    /// 错误类提示：同一句话既进状态栏左区，也占这条前景浮层。
    pub(in crate::ui) fn error(text: &str) -> Self {
        Self {
            kind: NoticeKind::Error,
            text: clip(text),
        }
    }

    /// 前景条上的文本（供状态栏把错误抢到高优先级那一路）。
    pub(in crate::ui) fn text(&self) -> &str {
        &self.text
    }
}

/// 断开态的**状态型**顶部提示带（原版 WindTerm 两行横幅）。
///
/// 与 `Notice` 的一次性说明语义分开：断着就一直在终端区顶部，连上自然消失。
/// 左端红色圆形 ×、两行文案、右端 × 关闭按钮；文案明说「按回车重连」——
/// 用户按回车时标签标题仍只是 `zsh`，提示只能来自这条带。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct DisconnectBanner {
    pub(in crate::ui) line1: String,
    pub(in crate::ui) line2: String,
}

impl DisconnectBanner {
    pub(in crate::ui) fn new(lang: Lang) -> Self {
        Self {
            line1: t(lang, "The remote host closed the connection").to_string(),
            line2: t(lang, "The session is disconnected, press Enter to reconnect.").to_string(),
        }
    }
}

/// 断开期间把 Enter 收归「重连」：终端拿不到这个键，回车不会既重连又往旧
/// 会话打字。抽成纯函数钉在单测里；**调用方必须先确认提示带真的显示**，
/// 已连接时绝不调用——否则回车会被吃掉，既没重连也没送进 PTY。
pub(in crate::ui) fn take_reconnect_key(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
}

/// × 的关掉状态按标签身份存，切到别的会话不会再被这条带跟着；重连时清掉，
/// 失败后新一次断开仍能重新看到提示。用 egui 临时状态，不给窗口加字段。
pub(in crate::ui) fn banner_dismiss_key(identity: u64) -> egui::Id {
    egui::Id::new(("disconnect_banner_dismissed", identity))
}

/// 顶部提示带的高度：两行 12pt 正文 + 上下各 3 点留白，贴合文字不空旷。
pub(in crate::ui) const DISCONNECT_BANNER_H: f32 = 38.0;

/// 三区之间统一的水平间距。
const BANNER_GAP: f32 = 12.0;
/// 左端红色圆形图标的边长（圆半径即边长一半）。
const BANNER_ICON: f32 = 18.0;
/// 右端关闭 × 的命中框边长。
const BANNER_CLOSE: f32 = 16.0;
/// 细外框到内容的左右留白。
const BANNER_PAD_X: f32 = 10.0;

/// 三区几何：内容区 → 左 icon / 中文字 / 右关闭。
///
/// 左右两块按固定尺寸贴住内容区两端，中间吃满剩余宽度；三段水平间距恒为
/// `BANNER_GAP`，垂直中线一致。关闭块贴内容右沿，不会跟在文字后面换行。
fn banner_zones(content: egui::Rect) -> (egui::Rect, egui::Rect, egui::Rect) {
    let icon = egui::Rect::from_min_size(content.min, egui::vec2(BANNER_ICON, content.height()));
    let close = egui::Rect::from_min_size(
        egui::pos2(content.max.x - BANNER_CLOSE, content.min.y),
        egui::vec2(BANNER_CLOSE, content.height()),
    );
    let text = egui::Rect::from_min_max(
        egui::pos2(icon.max.x + BANNER_GAP, content.min.y),
        egui::pos2(close.min.x - BANNER_GAP, content.max.y),
    );
    (icon, text, close)
}

/// 提示带上唯一的两种点击结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum BannerAction {
    Reconnect,
    Dismiss,
}

/// 画断开态提示带，返回用户点了什么（没点则 `None`）。
///
/// 用 `TopBottomPanel` 而不是 `Notice` 的 `Order::Foreground` 浮层：它要占住
/// 终端区顶部自己的一行、随窗口宽度铺开，且不能被新弹出的错误提示覆盖。
/// 只在活动标签断开时调用，因此出厂态与视觉基线零像素变化。
pub(in crate::ui) fn paint_disconnect_banner(
    ui: &mut egui::Ui,
    banner: &DisconnectBanner,
) -> Option<BannerAction> {
    let mut action = None;
    let accent = egui::Color32::from_rgb(0xD9, 0x5C, 0x5C);
    egui::Panel::top("disconnect_banner")
        .exact_size(DISCONNECT_BANNER_H)
        .frame(
            egui::Frame::NONE
                // 背景与终端外壳同色，只靠一圈 1px 灰细线与周围区分。
                .fill(crate::theme::chrome(CHROME_SCALE.dialog))
                .inner_margin(egui::Margin::symmetric(BANNER_PAD_X as i8, 0.0 as i8)),
        )
        .show_separator_line(false)
        .show(ui, |ui| {
            // `TopBottomPanel` 会把 frame 的 stroke 画在面板矩形**外沿**、又被自己的
            // clip_rect 裁掉（egui 0.29 `PathStroke::outside()`），所以细外框要自己
            // 往内画一圈：缩小 1px 后的矩形，其「外沿描边」正好落在原矩形首末像素。
            ui.painter().rect_stroke(
                ui.painter().clip_rect().shrink(1.0),
                egui::CornerRadius::ZERO,
                egui::Stroke::new(1.0, crate::theme::chrome(CHROME_SCALE.border)), egui::StrokeKind::Outside
            );
            let (icon, text, close) = banner_zones(ui.available_rect_before_wrap());

            // 左端红色圆形 ×：与原版一致的「出错」记号，不靠文字表意。
            ui.allocate_rect(icon, egui::Sense::hover());
            ui.painter().circle_filled(icon.center(), BANNER_ICON / 2.0, accent);
            crate::ui::shell::paint_cross(ui.painter(), icon.center(), egui::Color32::WHITE);

            // 中间两行文字：吃满剩余宽度、左对齐、垂直居中。
            let mut text_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(text)
                    .layout(egui::Layout::top_down(egui::Align::LEFT).with_main_align(egui::Align::Center)),
            );
            text_ui.spacing_mut().item_spacing.y = 2.0;
            text_ui.label(
                egui::RichText::new(&banner.line1)
                    .color(egui::Color32::from_rgb(0xF2, 0xF2, 0xF2))
                    .size(crate::ui::type_scale::SIZE_BODY)
                    .strong(),
            );
            let hint = text_ui.add(
                egui::Label::new(
                    egui::RichText::new(&banner.line2).color(egui::Color32::from_rgb(0xCC, 0xCC, 0xCC)),
                )
                .sense(egui::Sense::click()),
            );
            if hint.clicked() {
                action = Some(BannerAction::Reconnect);
            }

            // 右端 × 独立命中框贴内容右沿，只关这条提示，不改变连接状态。
            let resp = ui.allocate_rect(close, egui::Sense::click());
            crate::ui::shell::paint_cross(
                ui.painter(),
                close.center(),
                if resp.hovered() { accent } else { crate::theme::chrome(CHROME_SCALE.icon) },
            );
            if resp.clicked() {
                action = Some(BannerAction::Dismiss);
            }
        });
    action
}

/// 连续崩到这么多次就不再主动要重绘。
///
/// 目的是**留活口**而不是「放弃」：每帧都炸的画面如果还每帧 `request_repaint`，
/// CPU 会一直烧在一个永远画不出来的帧上。停在这里之后进程、会话、隧道全都还在，
/// 用户任何一次交互（点一下、按个键）都会重新触发一帧——真修好了就自动恢复。
const REPAINT_BACKOFF_AFTER: u32 = 10;

impl TerminalWindow {
    /// 界面这一帧没画完。记账 + 出提示条 + 要下一帧。
    pub(crate) fn note_ui_panic(&mut self, ctx: &egui::Context, reason: &str) {
        self.frame_panics = self.frame_panics.saturating_add(1);
        self.notice = Some(Notice::ui_panic(self.frame_panics, reason));
        if self.frame_panics < REPAINT_BACKOFF_AFTER {
            ctx.request_repaint();
        }
    }

    /// 一帧画完了：把「连续崩」计数清零（重绘退避据此放大）。
    ///
    /// **不清提示条**：一条「界面内部出过错」的痕迹不该因为下一帧画成功了就消失
    /// ——那正好是最容易发生的情况（错一次、之后全好），也正好是最容易让人误以为
    /// 「什么都没发生过」的情况。用户点 × 才消失；再崩一次则更新成「第 N 次」。
    pub(crate) fn note_frame_ok(&mut self) {
        self.frame_panics = 0;
    }

    /// 一帧里攒下的提示落地。
    ///
    /// `note` 是每帧新建的局部缓冲（`let mut note = None`），由 `poll_with_note`
    /// / `lifecycle_events::poll` 写入。帧末在这里交回窗口：普通提示只进
    /// `log_note`，错误类还升到前景 Notice——后者不会被「复制成功 / 模式切换」
    /// 这些普通提示冲掉，状态栏被连接 / 隧道标签占住时也看得见。
    pub(in crate::ui) fn commit_note(&mut self, note: Option<String>) {
        let Some(text) = note else {
            return;
        };
        // 已有错误时追加而不是替换：帧首（写盘冲突 / 迁移提示）与帧末
        // （poll 的转义错误）两条都要留在状态栏单槽里，谁也别吃掉谁。
        // 普通提示仍走直接赋值那条路（由各功能模块自己写 log_note）。
        if self.error_notice_text().is_some() {
            if let Some(prev) = self.log_note.as_mut() {
                if !prev.contains(&text) {
                    prev.push('\n');
                    prev.push_str(&text);
                }
            } else {
                self.log_note = Some(text.clone());
            }
        } else {
            self.log_note = Some(text.clone());
        }
        // 状态栏是一帧的易失状态：刷新、关窗、重开都拿不回这句话。把它同步
        // 写进当前会话日志（若正在记录），事后排查才有据可查。同一句已经
        // 在前景条上就不再重复写，避免每帧刷日志。
        let already = self.error_notice_text().is_some_and(|cur| cur.contains(&text));
        if !already {
            let active = self.active_slot();
            if let Some(id) = self.tabs.get(active).and_then(|t| t.session) {
                self.pool.log_note(id, &text);
            }
        }
        self.raise_error_notice(&text);
    }

    /// 把一条错误类提示抬到前景条；已有错误时**合并文本**而不是替换。
    ///
    /// 恢复 / 帧 panic 的通知优先，不被错误提示顶掉；同一句话也不重复抬，
    /// 否则用户点 × 之后下一帧又会冒出来。
    pub(in crate::ui) fn raise_error_notice(&mut self, text: &str) {
        if self
            .notice
            .as_ref()
            .is_some_and(|n| n.kind != NoticeKind::Error)
        {
            return;
        }
        let incoming = Notice::error(text);
        if incoming.text.is_empty() {
            return;
        }
        if let Some(existing) = self.notice.as_mut() {
            if existing.kind == NoticeKind::Error {
                // 已经含这句话就不重复抬（点 × 之后不能自己长回来）。
                if existing.text.contains(&incoming.text) {
                    return;
                }
                if !existing.text.is_empty() {
                    existing.text.push('\n');
                }
                existing.text.push_str(&incoming.text);
                return;
            }
        }
        self.notice = Some(incoming);
    }

    /// 状态栏左区要念的错误提示。只有错误类越过其它标签的优先级。
    pub(in crate::ui) fn error_notice_text(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|n| n.kind == NoticeKind::Error)
            .map(Notice::text)
    }

    /// 画提示条（在 `draw` 的最前面调，理由见模块注释）。
    ///
    /// 重连的回车入口**不在这里**：它必须和提示带的显示条件共用同一份判据，
    /// 因此挪到 `draw_disconnect_banner`（见那里），避免「带还没画出来就抢键」
    /// 或「已连接却仍抢键」——后者会让回车既不重连也送不进 PTY。
    pub(in crate::ui) fn draw_notice(&mut self, ctx: &egui::Context) {
        let Some(notice) = &self.notice else { return };
        if draw(ctx, notice) {
            // 错误提示点 × 就别让下一帧的同名 note 又把它抬回来。
            let clear_log = notice.kind == NoticeKind::Error && self.log_note.as_deref() == Some(notice.text.as_str());
            self.notice = None;
            if clear_log {
                self.log_note = None;
            }
            // 用户点了 ×：这一帧的交互要落地（否则提示条要等下一次输入才消失）。
            ctx.request_repaint();
        }
    }

    /// 断开态顶部提示带：常驻、断开时出现、连上消失。
    ///
    /// 画在标签条下方的终端区顶部（见 `ui/mod.rs::draw` 的调用点），不用
    /// `Notice` 的前景浮层——那条是「一次性说明」，会被点 × 或错误提示顶掉。
    /// 画在中央面板之前，所以在这里消费 Enter 仍早于终端吃键；已连接时这个
    /// 函数一个输入事件都不碰，回车原样送进 PTY（`\r`）。
    pub(in crate::ui) fn draw_disconnect_banner(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        let Some((connected, identity)) = self.tabs.get(self.active_slot()).map(|t| (t.session.is_some(), t.identity)) else { return };
        let key = banner_dismiss_key(identity);
        // 连上：带立刻消失；Dismiss 也一起作废，下一次真断开要能重新看到。
        if connected { ctx.data_mut(|d| d.remove_temp::<bool>(key)); return }
        let visible = self.disconnect_banner_visible(ctx);
        // 模态 / 输入框 / 锁屏时不抢；短路保证只在带真的显示时才调用 take_reconnect_key。
        let reconnect_by_key = visible && !self.view.lock.locked && !self.modal_dialog_open()
            && !ctx.memory(|m| m.focused().is_some()) && take_reconnect_key(ctx);
        if reconnect_by_key { ctx.data_mut(|d| d.remove_temp::<bool>(key)); self.reconnect_active_tab(); return }
        if !visible { return }
        let banner = DisconnectBanner::new(self.lang());
        match paint_disconnect_banner(ui, &banner) {
            Some(BannerAction::Dismiss) => { ctx.data_mut(|d| d.insert_temp(key, true)); }
            Some(BannerAction::Reconnect) => { ctx.data_mut(|d| d.remove_temp::<bool>(key)); self.reconnect_active_tab(); }
            None => {}
        }
    }
}

/// 提示里最多显示多少个字符。超出部分用省略号——留出宽度给右侧的 ×。
fn clip(text: &str) -> String {
    const MAX: usize = 80;
    if text.chars().count() <= MAX {
        return text.to_string();
    }
    let head: String = text.chars().take(MAX).collect();
    format!("{head}…")
}

/// 画这条提示，返回 `true` 表示用户点了右侧的 ×。
///
/// 位置钉在底部居中线上方 40 点（状态栏高度 27.5，再留一点缝），与窗口宽度无关
/// ——提示条比窗口窄得多，窗口被拖多大都不会跟着变形。
pub(in crate::ui) fn draw(ctx: &egui::Context, notice: &Notice) -> bool {
    let (accent, fill) = match notice.kind {
        // 崩溃恢复是「一句解释」，不是错误：琥珀色。
        NoticeKind::Recovered => (egui::Color32::from_rgb(0xDC, 0xB4, 0x3C), egui::Color32::from_rgb(0x2A, 0x24, 0x18)),
        // 界面内部错误：红色，明确「出问题了」。
        NoticeKind::UiPanic => (egui::Color32::from_rgb(0xD9, 0x5C, 0x5C), egui::Color32::from_rgb(0x2C, 0x1C, 0x1C)),
        // 操作失败：同属红色系，但边框比帧 panic 略亮一档。
        NoticeKind::Error => (egui::Color32::from_rgb(0xE0, 0x6C, 0x4C), egui::Color32::from_rgb(0x2C, 0x1C, 0x1C)),
    };
    let mut dismissed = false;
    egui::Area::new(egui::Id::new("zterm-notice"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -40.0))
        .movable(false)
        // 关掉淡入。`Area` 默认 `fade_in(true)`，与 `tool_bar.rs` 的 pane 工具条
        // 同一个坑：夹具把 `i.time` 钉在 0，整条提示永远停在淡入第一帧（几乎全透明）。
        // 交互路径上只是少一个 100ms 的动画——一条「出过错」的提示本来也不该
        // 慢悠悠地浮现。
        .fade_in(false)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(fill)
                .stroke(egui::Stroke::new(1.0, accent))
                .corner_radius(egui::CornerRadius::same(2))
                .inner_margin(egui::Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(
                            egui::RichText::new(&notice.text)
                                .color(egui::Color32::from_rgb(0xE6, 0xE6, 0xE6))
                                .size(crate::ui::type_scale::SIZE_BODY),
                        );
                        // × 用全软件那一份画法（`shell::glyph`），尺寸与各处标题栏一致。
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
                        let color = if resp.hovered() { accent } else { egui::Color32::from_rgb(0x99, 0x99, 0x99) };
                        shell::paint_cross(ui.painter(), rect.center(), color);
                        if resp.clicked() {
                            dismissed = true;
                        }
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    });
                });
        });
    dismissed
}


#[cfg(test)]
#[path = "notice_tests.rs"]
mod tests;
