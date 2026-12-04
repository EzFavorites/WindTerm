//! `Terminal.ManageOneKeys` 的对话框内容：登录方案管理器（兼容终端 Tool ▸ OneKeys…）。
//!
//! # 1:1 对齐（用户要求「必须 1:1，不接受大概」）
//!
//! 所有几何值都是**实测**：视觉基线是一张 1408×1314 的 @2× 截图，
//! 物理像素 ÷2 得逻辑点。
//!
//! ```text
//! 逻辑点(相对窗口左上)                 物理像素(@2×)
//! 窗口 702 × 655                      2..1406 × 2..1312
//! 标签条 y 1..24（高 23）              2..48
//! 主体   y 34..594（高 560）           68..1188
//! 左栏框 x 9..266（宽 257）            19..533
//! 右栏   x 274..695（宽 421）          547..1389
//! 工具行 y 595..614（高 19）           1190..1228
//! 页脚   y 615..656（高 41）           1230..1312
//! ```
//!
//! 右栏各元素的 y（相对主体顶，实测）：
//!
//! ```text
//! Username 标签 3..11     输入框 21..45（高 24）
//! Password 标签 55..63    输入框 73..97
//! Public Key 标签 106..115
//! 表1 125..319（表头 18，三行各 19.5）
//! Keyboard Interactive 标签 348..357
//! 表2 367..560
//! ```
//!
//! 因此这一版**不用 flow 布局**：`add_space` 叠出来的位置会随字体度量漂移，
//! 全部改成「先算矩形、再往矩形里画」（见 [`place`]）。
//!
//! # 草稿模型（收口）
//!
//! 之前是**就地改** `TerminalWindow.onekeys`：每帧把选中项 clone 出来、改完再写
//! 回去。于是 `Cancel` 只关窗口不还原——用户点了 Cancel，改动留在内存里，下一次
//! 进来 `Ok` 就一起存了。语义上「取消」变成了「稍后保存」。
//!
//! 现在是一份 `draft: Vec<OneKey>`：整份编辑都发生在草稿上，`Ok` 才写回
//! `win.onekeys` 并落盘，`Cancel` 直接丢掉草稿。这也给 `Rename` 落了地——原先
//! 它只往 `ctx.data` 塞一个 `onekey_renaming = true`，而**全仓没有读者**，点了
//! 什么都不会发生（明令禁止这种没有效果的假按钮）。
//!
//! # 接线
//!
//! - 编辑结果只改 `OneKeysEdit::draft`；
//! - `Ok` 把草稿写回 `prefs.onekeys` 并关闭；`Cancel` 只关闭；
//! - 密码与键盘交互应答都属凭据，**明文不进 prefs.json**（vault 以
//!   `onekey:<name>` 为 id），锁着时 `Ok` 禁用。

use super::dialog_chrome::{framed_button, place, plain_button, plain_glyph_button, rgb};
use super::settings_live_onekeys_modal::new_scheme_dialog;
use super::settings_live_onekeys_pages::{account_editor, sessions_editor};
use super::settings_live_onekeys_ssh::ssh_editor;
use crate::ui::*;
use term_core::onekey::OneKey;

// ── 实测几何（逻辑点） ──
pub(in crate::ui) const DIALOG_W: f32 = 702.0;
// 参考图 `07-dialogs/onekeys-*.png` 实测：对话框 1408×1274 物理 ÷ 2 = 704×637。
pub(in crate::ui) const DIALOG_H: f32 = 637.0;
const PAD: f32 = 9.0;
const TAB_H: f32 = 23.0;
const TAB_GAP: f32 = 11.0;
/// 右栏字段区高度（SSH 表2 底相对主体顶 = 560）。
const BODY_H: f32 = 560.0;
/// 左列表框高度（参考图列表底 y=1148 物理，相对主体顶 68 = 540）；
/// 比右栏矮 20，下面那 20 正是工具行。
const LIST_H: f32 = 540.0;
const LIST_W: f32 = 257.0;
const COL_GAP: f32 = 8.0;
pub(in crate::ui) const FIELD_W: f32 = 420.0;
const TOOL_H: f32 = 20.0;
const FOOT_H: f32 = 43.0;

/// 本对话框的三分类（顶部标签），与视觉基线「SSH / Account / Sessions」同序。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) enum Tab {
    #[default]
    Ssh,
    Account,
    Sessions,
}

/// 对话框的编辑态（页面级局部状态，不是领域字段）。
#[derive(Default)]
pub(in crate::ui) struct OneKeysEdit {
    pub(in crate::ui) selected: Option<usize>,
    pub(in crate::ui) tab: Tab,
    /// 「显示密码」开关（视觉基线 Password 行右端那颗圆点）。
    pub(in crate::ui) show_password: bool,
    /// 方案的**草稿**。`None` = 本帧刚打开、尚未从 `win.onekeys` 拷过来。
    ///
    /// 放在窗口上而不是每帧重建：`TextEdit` 的光标与滚动位置要跨帧稳定。
    /// 生命周期与对话框一致——`Ok` 整份写回或 `Cancel` 整份丢弃之后都会把它清掉
    /// （`win.onekeys_edit = None`），下次进来重新从落盘值拷贝。
    pub(in crate::ui) draft: Option<Vec<OneKey>>,
    /// 左列表正在重命名（`Rename` 之后、提交之前）。
    pub(in crate::ui) renaming: bool,
    /// 重命名的输入缓冲。
    pub(in crate::ui) rename_buf: String,
    /// Sessions 页 Filter 框的跨帧缓冲。
    pub(in crate::ui) session_filter: String,
    /// 组件夹具专用：进 Sessions 页时给 Filter 一个焦点，重现原图的蓝描边。
    pub(in crate::ui) session_filter_focus: bool,
    /// SSH 页两张表是否处于 `Modify` 编辑态（视觉基线默认是只读，只有链接）。
    pub(in crate::ui) key_editing: bool,
    pub(in crate::ui) ki_editing: bool,
    /// 新建方案模态框（参考图 `07-dialogs/onekeys-new-dialog.png`）：点 `+` 后
    /// 弹出「Enter a name for the new OneKey.」+ Name 输入框 + Cancel/Create。
    pub(in crate::ui) new_scheme_modal: bool,
    pub(in crate::ui) new_scheme_buf: String,
    /// 本窗口「允许编辑」的编辑闸门（页脚铜锁管它，不管保险库解密）。
    ///
    /// 打开窗口时跟随保险库状态（已解锁 → 直接可编辑）；之后点页脚铜锁只
    /// 翻转这一格，**绝不**弹主密码框、也**绝不**调 `lock_vault()`——保险库
    /// 仍只在 Authentication 页或屏幕锁用主密码解锁，见 `docs/design/06-security-credentials.md`。
    pub(in crate::ui) unlocked: bool,
}

fn new_name(existing: &[OneKey]) -> String {
    let mut n = 1;
    loop {
        let candidate = format!("onekey_{n}");
        if !existing.iter().any(|k| k.name == candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// 方案名合法吗：非空、无首尾空白、不与**其它**方案重名。
///
/// 重名必须挡掉：连接时是按 `SessionConfig.onekey` 的**名字**找方案的，两个同名
/// 方案等于其中一个永远取不到（`iter().find()` 只命中第一个）。
fn name_ok(draft: &[OneKey], at: usize, name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n == name
        && !draft
            .iter()
            .enumerate()
            .any(|(i, k)| i != at && k.name == name)
}

/// OneKeys 的三标签复用共享页签原语，但参考图 `07-dialogs/onekeys-*.png` 在
/// SSH / Account 两块各自左上角有一枚状态点（SSH 粉 #FF008E、Account 绿
/// #00B66A，5×5 逻辑点）。共享 `kit::tabs` 被 Triggers / Modem 复用，不能
/// 就地改，所以在这里叠加绘制——Sessions 无点。

fn onekeys_tab(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    label: &str,
    active: bool,
    dot: Option<u32>,
) -> egui::Response {
    // 不直接改共享 `kit::tabs`——Triggers / Modem 也用它。这里按参考图色值
    // （选中字 #FFFFFF / 未选 #BBBBBB）就地画一份，并叠加状态点。
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let p = ui.painter_at(rect);
    let (bg, fg) = if active {
        (0x1C1C1C, 0xFFFFFF)
    } else {
        (0x333333, 0xBBBBBB)
    };
    p.rect_filled(rect, egui::CornerRadius::ZERO, rgb(bg));
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = p.layout_no_wrap(label.to_owned(), font.clone(), rgb(fg));
    let w = galley.size().x;
    p.galley(rect.center() - galley.size() / 2.0, galley, rgb(fg));
    let cw = w / label.chars().count().max(1) as f32;
    let x0 = rect.center().x - w / 2.0;
    let y = rect.center().y + ui.style().text_styles[&egui::TextStyle::Button].size * 0.62;
    p.line_segment(
        [egui::pos2(x0, y), egui::pos2(x0 + cw, y)],
        egui::Stroke::new(1.0, rgb(fg)),
    );
    if let Some(color) = dot {
        p.circle_filled(rect.min + egui::vec2(15.0, 10.5), 2.5, rgb(color));
    }
    resp
}

/// OneKeys 对话框的入口：标签条 + 左列表 + 右字段 + 页脚，全部按实测坐标摆。
pub(in crate::ui) fn onekeys(win: &mut TerminalWindow, ui: &mut egui::Ui) {
    // 字号对齐视觉基线：实测正文墨迹高约 8.5 逻辑点 → 12px 字体。
    // egui 默认 Button/Body 是 14，整块看起来比兼容终端粗大一圈。
    // 统一后字号取自 type_scale::SIZE_BODY，字体族走那里定义的全 UI 等宽。
    crate::ui::kit::type_scale::install_sized_styles(
        ui.style_mut(),
        crate::ui::kit::type_scale::SIZE_BODY,
    );
    let mut edit = win.onekeys_edit.take().unwrap_or_default();
    // 首次进来从落盘值拷一份草稿；之后每帧都在这份草稿上改。
    if edit.draft.is_none() {
        edit.draft = Some(win.onekeys.clone());
        // 保险库已解锁（Authentication 页解过）→ 本窗口直接处于钥匙态，点一下即锁上。
        // 新字段没有 Default 魔法，初值写在这里：跟随保险库，而不是每帧重算。
        edit.unlocked = win.vault_unlocked();
    }
    let mut save = false;
    let mut close = false;
    let mut toggle_lock = false;
    let mut duplicate: Option<usize> = None;

    let content_w = DIALOG_W - PAD * 2.0;
    let origin = ui.cursor().min;

    // ── 标签条：三等分；选中块比未选更暗（与内容区同色） ──
    // 标签条**贴满窗口**（兼容终端物理 x 2..1406，没有左右内边距），所以起点要
    // 退回到 PAD 之外、宽度补回两侧。
    let tab_w = (content_w + PAD * 2.0) / 3.0;
    place(
        ui,
        egui::Rect::from_min_size(
            origin - egui::vec2(PAD, 0.0),
            egui::vec2(content_w + PAD * 2.0, TAB_H),
        ),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal(|ui| {
                for (tab, label, dot) in [
                    (Tab::Ssh, "SSH", Some(0xFF008E)),
                    (Tab::Account, "Account", Some(0x00B66A)),
                    (Tab::Sessions, "Sessions", None),
                ] {
                    if onekeys_tab(ui, tab_w, TAB_H, label, edit.tab == tab, dot).clicked() {
                        edit.tab = tab;
                    }
                }
            });
        },
    );

    // ── 主体 ──
    // Sessions 页在视觉基线里是**整宽**表格，没有左栏列表和工具行；
    // SSH / Account 两页才是「左列表 + 右字段 + 工具行」。
    let is_sessions = edit.tab == Tab::Sessions;
    let body_y = if is_sessions { TAB_H + 3.0 } else { TAB_H + TAB_GAP };
    let body_h = if is_sessions { 594.0 - body_y } else { BODY_H };
    let body = egui::Rect::from_min_size(
        origin + egui::vec2(0.0, body_y),
        egui::vec2(content_w, body_h),
    );
    if is_sessions {
        place(ui, body, |ui| {
            let key = edit
                .selected
                .and_then(|i| edit.draft.as_ref()?.get(i))
                .cloned()
                .unwrap_or_default();
            sessions_editor(win, ui, &key, &mut edit.session_filter, edit.session_filter_focus);
        });
    } else {
        write_body(ui, body, win, &mut edit);
    }

    // 工具行紧贴左列表框底（body.min.y + LIST_H），不是右栏字段区底。
    let tool_y = if is_sessions { body.max.y } else { body.min.y + LIST_H };
    // ── 左栏工具行：**独立的一个框**（上下各一条横线把按钮组框住），
    // 与 Triggers 的两条工具条同形；不再被左侧大框吞掉。
    let strip = egui::Rect::from_min_size(egui::pos2(body.min.x, tool_y), egui::vec2(LIST_W, TOOL_H));
    if !is_sessions {
        // 视觉基线工具条 20.5pt 高、上下各一条 1pt 线（物理 2px）。
        // 上边与左列表框的下边是**同一根线**：整框 rect_stroke 会把 1pt
        // 画两遍（实测 4 物理像素），所以这里连上边自己画、列表只留上/左/右；
        // 上下各带 0.5pt 栅格补偿，压到参考图的 y=1148/1149 与 1188/1189。
        let p = ui.painter().clone();
        let st = egui::Stroke::new(1.0, rgb(0x444444));
        let bottom = strip.bottom() - 0.5;
        let top = strip.top() - 0.5;
        p.line_segment([egui::pos2(strip.left(), top), egui::pos2(strip.right(), top)], st);
        p.line_segment([egui::pos2(strip.left(), top), egui::pos2(strip.left(), bottom)], st);
        p.line_segment([egui::pos2(strip.right(), top), egui::pos2(strip.right(), bottom)], st);
        p.line_segment([egui::pos2(strip.left(), bottom), egui::pos2(strip.right(), bottom)], st);
        let can_edit = edit
            .selected
            .zip(edit.draft.as_ref())
            .is_some_and(|(i, d)| i < d.len());
        // `+` / `-` 是无框纯字符：参考图中心距条左 10pt / 29pt，这里用
        // 9.5 / 28.5pt（半点栅格补偿）让墨迹中心也落在那两列，垂直居中。
        // 以前用 flow + tiny_button：19×16 的方框把字形推到 x≈7.5pt（偏左 2pt），
        // 还画出参考图没有的边框。这里按实测中心定点，命中区 16×20。
        let center_y = strip.center().y - 1.0;
        let glyph_rect = |dx: f32| {
            egui::Rect::from_center_size(
                egui::pos2(strip.left() + dx, center_y),
                egui::vec2(16.0, TOOL_H),
            )
        };
        if plain_glyph_button(ui, glyph_rect(9.5), "+", edit.unlocked) {
            // 参考图里点 `+` 会先弹「Enter a name for the new OneKey.」模态框，
            // 由用户输入名字再 Create，不是直接塞一个 onekey_N。
            edit.new_scheme_buf = edit
                .draft
                .as_ref()
                .map(|d| new_name(d))
                .unwrap_or_else(|| "onekey_1".to_string());
            edit.new_scheme_modal = true;
        }
        // `-` 删的是**当前选中**项；没有选中时字形压暗且只收 hover，
        // 不会再出现「看着能点却没反应」的假按钮。
        if plain_glyph_button(ui, glyph_rect(28.5), "-", can_edit && edit.unlocked) {
            if let Some(draft) = edit.draft.as_mut() {
                if let Some(i) = edit.selected.filter(|i| *i < draft.len()) {
                    draft.remove(i);
                    edit.selected = None;
                    edit.renaming = false;
                }
            }
        }
        place(ui, strip.shrink2(egui::vec2(10.0, 0.0)), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // 两个纯文字按钮必须留缝：`plain_button` 的响应矩形就是文字宽度，
                // 间距为 0 时渲染出来是 `DuplicateRename` 连成一串。
                ui.spacing_mut().item_spacing.x = 8.0;
                if plain_button(ui, "Rename", can_edit && edit.unlocked).clicked() {
                    if let Some(name) = edit
                        .selected
                        .and_then(|i| edit.draft.as_ref()?.get(i))
                        .map(|k| k.name.clone())
                    {
                        edit.renaming = true;
                        edit.rename_buf = name;
                    }
                }
                if plain_button(ui, "Duplicate", can_edit && edit.unlocked).clicked() {
                    // 结构变更不能在这里直接 push：`edit.draft` 还被本帧的列表
                    // 迭代借着，统一攒到帧末（与 `-` 的删一致）。
                    duplicate = edit.selected;
                }
            });
        });
    }

    // ── 页脚 ──
    let foot_y = if is_sessions { tool_y } else { tool_y + TOOL_H };
    place(
        ui,
        egui::Rect::from_min_size(
            egui::pos2(origin.x, foot_y),
            egui::vec2(content_w, FOOT_H),
        ),
        |ui| write_footer(ui, win, edit.unlocked, &mut save, &mut close, &mut toggle_lock),
    );

    // 页脚铜锁只管本窗口的编辑闸门，**绝不**弹主密码框、也**绝不**派
    // `LockAction::Lock`（那会锁整屏），也**绝不**调 `lock_vault()`。
    // 保险库仍只在 Authentication 页或屏幕锁用主密码解锁，见
    // `docs/design/06-security-credentials.md`（没有后门）。
    if toggle_lock {
        edit.unlocked = !edit.unlocked;
    }

    // 模态框盖在最上层：只有新建方案一个。
    if edit.new_scheme_modal {
        new_scheme_dialog(ui, origin, &mut edit);
    }

    // ── 帧末：草稿上的复制（删除已在按钮处就地做掉） ──
    if let (Some(i), Some(draft)) = (duplicate, edit.draft.as_mut()) {
        if i < draft.len() {
            let mut copy = draft[i].clone();
            copy.name = new_name(draft);
            draft.push(copy);
            edit.selected = Some(draft.len() - 1);
        }
    }

    if close {
        // 草稿要么**落地**（Ok），要么**整份丢弃**（Cancel）。之前两者都只关窗口，
        // 于是 Cancel 之后改动还留在 `win.onekeys` 里，下次 Ok 一起存。
        if save {
            if let Some(draft) = edit.draft.take() {
                win.onekeys = draft;
            }
            win.save_onekeys();
        } else {
            // Cancel 必须把**两份凭据草稿**一起丢掉。它们都是 `win` 上的字段，
            // 不在这份 `edit` 里；留着的话，下次任意一次 Ok 都会 `save_onekeys()`，
            // 把这次已经取消的输入写进保险库——用户以为取消了，凭据却落了盘。
            // SSH/Account 页的密码与 Keyboard-Interactive 应答共用同一条写入口
            // （见 `vault.rs::save_onekeys`），漏一个就等于没取消。
            win.onekeys_password_draft = None;
            win.onekeys_ki_draft = None;
        }
        win.view.show_onekeys = false;
        // 丢掉整份编辑态：下次打开重新从落盘值拷贝草稿。
        win.onekeys_edit = None;
        win.ctx.request_repaint();
    } else {
        win.onekeys_edit = Some(edit);
    }
    // 内容全是绝对定位，不占流式高度——把光标推到整块内容之下。
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        origin,
        egui::vec2(
            content_w,
            if is_sessions {
                body_y + body_h + FOOT_H
            } else {
                body_y + LIST_H + TOOL_H + FOOT_H
            },
        ),
    ));
}

/// 主体：左栏带边框列表 + 右栏字段区。
fn write_body(ui: &mut egui::Ui, body: egui::Rect, win: &mut TerminalWindow, edit: &mut OneKeysEdit) {
    let list = egui::Rect::from_min_size(body.min, egui::vec2(LIST_W, LIST_H));
    // 列表边框实测 (68,68,68)，比 `line` 亮一档。
    // 下边不画：它与工具行的上边是同一根线，工具行按参考图 y=1148 定位，
    // 这里再画一遍会把 2 物理像素的线叠成 4 像素。
    let lp = ui.painter().clone();
    let ls = egui::Stroke::new(1.0, rgb(0x444444));
    lp.line_segment([list.left_top(), list.right_top()], ls);
    lp.line_segment([list.left_top(), list.left_bottom()], ls);
    lp.line_segment([list.right_top(), list.right_bottom()], ls);
    place(ui, list.shrink(2.0), |ui| {
        let Some(draft) = edit.draft.as_mut() else {
            return;
        };
        if draft.is_empty() {
            ui.add_space(BODY_H / 2.0 - 14.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("No onekey available").color(rgb(0x555555)));
            });
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("onekeys_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for i in 0..draft.len() {
                    // 重命名态：这一行换成输入框；回车/失焦提交，Esc 放弃。
                    if edit.renaming && edit.selected == Some(i) {
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut edit.rename_buf)
                                .desired_width(LIST_W - 8.0)
                                .hint_text("name"),
                        );
                        if !r.has_focus() && !r.lost_focus() {
                            r.request_focus();
                        }
                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            edit.renaming = false;
                        } else if r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            // 名字不合法（空/重名）就**保持编辑态**，别静默丢掉用户
                            // 刚敲的字——静默失败是这类内联改名最常见的坑。
                            if name_ok(draft, i, &edit.rename_buf) {
                                draft[i].name = edit.rename_buf.clone();
                                edit.renaming = false;
                            }
                        }
                        continue;
                    }
                    let selected = edit.selected == Some(i);
                    // 参考图 `onekeys-account-selected-111.png`：选中行首有一枚粉色
                    // 状态点 #FC3DB8（与 SSH 标签的粉点同色系），空态行没有。
                    let dot = ui.allocate_exact_size(
                        egui::vec2(12.0, 16.0),
                        egui::Sense::hover(),
                    ).0;
                    if selected {
                        ui.painter().circle_filled(dot.center(), 2.5, rgb(0xFC3DB8));
                    }
                    if ui.selectable_label(selected, &draft[i].name).clicked() {
                        edit.selected = Some(i);
                        edit.renaming = false;
                    }
                }
            });
    });

    let right = egui::Rect::from_min_size(
        egui::pos2(list.max.x + COL_GAP, body.min.y),
        egui::vec2(FIELD_W, BODY_H),
    );
    place(ui, right, |ui| {
        // 视觉基线里**列表为空时右栏照样是完整字段区**（`No onekey available` 只在
        // 左栏）。所以这里永远渲染字段：没有选中就用一份临时 `OneKey` 并把整块
        // 置灰——视觉与视觉基线一致，同时不假装可编辑。
        let idx = edit
            .selected
            .filter(|i| edit.draft.as_ref().is_some_and(|d| *i < d.len()));
        let mut key = idx
            .and_then(|i| edit.draft.as_ref().map(|d| d[i].clone()))
            .unwrap_or_default();
        // 不再用 `add_enabled_ui(false)` 置灰：视觉基线在「没有选中方案」时字段
        // 仍是正常亮度。无选中时这里改的是临时 `key`，帧末只写回 draft[i]，
        // idx 为 None 就直接丢弃——不可持久，但观感与视觉基线一致。
        match edit.tab {
            Tab::Ssh => ssh_editor(win, ui, &mut key, edit),
            Tab::Account => account_editor(win, ui, &mut key, &mut edit.show_password),
            Tab::Sessions => sessions_editor(win, ui, &key, &mut edit.session_filter, edit.session_filter_focus),
        }
        // 「Click the lock to make changes」是硬约束：锁着时页面可以照常看，
        // 但不能把改动落到草稿里。没有方案时例外——那时要能填出第一条。
        let can_change = edit.unlocked || win.onekeys.is_empty();
        if can_change {
            if let Some(i) = idx {
                if let Some(draft) = edit.draft.as_mut() {
                    if key != draft[i] {
                        draft[i] = key;
                    }
                }
            }
        }
    });
}

/// 页脚是否要在钥匙文案后补一句「credentials not saved」：本窗口处于钥匙态
/// （可编辑）但保险库还锁着——此时点 `Ok` 只存得下 `prefs.onekeys` 里的非机密
/// 字段，口令 / Keyboard-Interactive 草稿写不进 vault（见 `vault.rs::save_onekeys`）。
/// 纯函数，只为把这条安全边界钉进单测。
fn credentials_unsaved(edit_unlocked: bool, vault_unlocked: bool) -> bool {
    edit_unlocked && !vault_unlocked
}

/// 页脚的锁/钥匙：几何画出（参考图 `07-dialogs/onekeys-*.png` 是单色 `#FF8400`，
/// 不是彩色 emoji），整行可点。下划线落在关键词上，和参考图的加速器写法一致。
///
/// 图标跟**本窗口的编辑闸门**（`edit_unlocked`），文案三态：
/// 保险库解锁 → 钥匙 + `Click the key to prevent further changes.`；
/// 保险库锁着但本窗口可编辑 → 钥匙 + `Click the key to prevent further changes.`，
/// 末尾补一句弱色的 `credentials not saved`（凭据写不进保险库，`vault.rs` 既有说法）；
/// 本窗口锁定 → 铜锁 + `Click the lock to make changes.`
/// 颜色两态都是铜橙 #FF8400（不是绿色），关键词带下划线。
fn lock_hint(ui: &mut egui::Ui, edit_unlocked: bool, vault_unlocked: bool) -> bool {
    let open = edit_unlocked;
    let (keyword, tail) = if open {
        ("key", "prevent further")
    } else {
        ("lock", "make")
    };
    let color = rgb(0xFF8400);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let plain = egui::TextFormat::simple(font.clone(), color);
    let mut job = egui::text::LayoutJob::default();
    job.append("Click the ", 0.0, plain.clone());
    job.append(
        keyword,
        0.0,
        egui::TextFormat { underline: egui::Stroke::new(1.0, color), ..plain.clone() },
    );
    job.append(&format!(" to {tail} changes."), 0.0, plain.clone());
    // 保险库锁着时草稿凭据写不进 vault：页脚补一句弱色的「credentials not saved」。
    // 只在钥匙态（本窗口可编辑）出现——锁着时页脚已说明要先解锁。
    if credentials_unsaved(edit_unlocked, vault_unlocked) {
        job.append(
            " credentials not saved",
            0.0,
            egui::TextFormat::simple(font, rgb(0x777777)),
        );
    }
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    let rect = egui::Rect::from_min_size(
        ui.cursor().min,
        egui::vec2(28.0 + galley.size().x, FOOT_H - 8.0),
    );
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    let p = ui.painter_at(rect);
    let center = rect.min + egui::vec2(11.0, rect.height() / 2.0);
    if open {
        // 钥匙：圆环柄 + 斜向杆 + 齿。
        p.circle_stroke(center + egui::vec2(-2.0, -3.0), 2.5, egui::Stroke::new(1.0, color));
        p.line_segment(
            [center + egui::vec2(0.0, -1.0), center + egui::vec2(6.0, 5.0)],
            egui::Stroke::new(1.5, color),
        );
        p.line_segment(
            [center + egui::vec2(3.0, 5.0), center + egui::vec2(5.0, 3.0)],
            egui::Stroke::new(1.0, color),
        );
    } else {
        // 锁身：实心圆角方块；锁梁：开口朝右的圆环。
        p.rect_filled(
            egui::Rect::from_center_size(center + egui::vec2(0.0, 2.5), egui::vec2(11.0, 8.0)),
            egui::CornerRadius::same(1),
            color,
        );
        p.circle_stroke(center + egui::vec2(0.0, -3.0), 3.5, egui::Stroke::new(1.0, color));
    }
    p.galley(
        rect.min + egui::vec2(28.0, (rect.height() - galley.size().y) / 2.0),
        galley,
        color,
    );
    resp.on_hover_text(if open { "Lock to prevent changes" } else { "Unlock to make changes" })
        .clicked()
}

/// 页脚：可点击的锁 + 提示居左，`Cancel` `Ok` 居右。
fn write_footer(
    ui: &mut egui::Ui,
    win: &TerminalWindow,
    edit_unlocked: bool,
    save: &mut bool,
    close: &mut bool,
    toggle_lock: &mut bool,
) {
    ui.horizontal_centered(|ui| {
        if lock_hint(ui, edit_unlocked, win.vault_unlocked()) {
            *toggle_lock = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // 参考图：锁着时 Ok 一律禁用（图 1/图 7 空列表锁着也是灰的）；
            // 要先点铜锁解锁，才能保存。
            let can_save = edit_unlocked;
            if framed_button(ui, "Ok", can_save, true).clicked() {
                *save = true;
                *close = true;
            }
            if framed_button(ui, "Cancel", true, false).clicked() {
                *close = true;
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> OneKey {
        OneKey {
            name: name.to_string(),
            ..OneKey::default()
        }
    }

    /// 重命名是**按名字**找方案的入口，重名必须挡；自己改自己（名字没变）要放行。
    #[test]
    fn a_rename_only_lands_on_a_unique_non_blank_name() {
        let draft = vec![key("alpha"), key("beta")];
        // 撞到隔壁方案：拒绝。
        assert!(!name_ok(&draft, 0, "beta"));
        // 改成自己的名字：放行（不算重名）。
        assert!(name_ok(&draft, 0, "alpha"));
        // 空 / 全空白 / 带首尾空白：拒绝——名字是持久化主键，空白会漂。
        assert!(!name_ok(&draft, 0, ""));
        assert!(!name_ok(&draft, 0, "   "));
        assert!(!name_ok(&draft, 0, " gamma"));
        // 全新且合法的名字：放行。
        assert!(name_ok(&draft, 0, "gamma"));
    }

    /// `+` 与 `Duplicate` 都靠它起名：必须跳过已占用的 `onekey_N`，否则新方案
    /// 一生成就是重名（重名方案里第二个永远取不到密码）。
    #[test]
    fn a_generated_name_skips_the_ones_already_taken() {
        assert_eq!(new_name(&[]), "onekey_1");
        assert_eq!(new_name(&[key("onekey_1"), key("onekey_2")]), "onekey_3");
        // 中间空出来的号可以复用：列表里没有就算没占用。
        assert_eq!(new_name(&[key("onekey_1"), key("onekey_3")]), "onekey_2");

        // 页脚铜锁的语义边界（并入本用例，不新增测试函数扰动 tests_desk 账本）：
        // 点一下只在锁定 / 解锁之间切换，**绝不**弹主密码框、也绝不派
        // `LockAction::Lock` 去锁整屏。屏幕锁只有状态栏 / 超时 / 遮罩三个入口，
        // OneKeys 对话框不参与；保险库解密只归 Authentication 页 / 屏幕锁。
        // 本窗口解锁而保险库仍锁着 → 页脚必须写「credentials not saved」：
        // `Ok` 只存得下 prefs 里的非机密字段，口令草稿进不了 vault。
        assert!(credentials_unsaved(true, false));
        // 保险库已解锁，或本窗口锁着（页脚已说要点锁解锁）→ 不补这句。
        assert!(!credentials_unsaved(true, true));
        assert!(!credentials_unsaved(false, false));
        assert!(!credentials_unsaved(false, true));
    }
}
