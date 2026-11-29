//! 窗格工具行：**一条**可整块拖走的工具栏。
//!
//! # 结构
//!
//! 2026-11-07 逐像素量视觉基线（`clipboard-…-b4118482.png`，1576×298 @2×）。
//! 下面全是**逻辑点**，0 点 = 本条的 `max_rect().left()`（`tool_row_frame` 的
//! 内边距已经把它推到窗格左缘 + 8）：
//!
//! ```text
//! x  0.. 5     拖动抓手（2 列 × 5 行点阵，17 高）
//! x  9.5..25.5 立体按钮 `+`：新增会话（16 × 16 圆角框）
//! x 26.5..37.5 立体按钮 `▾`：紧贴 `+`、共用一块底；打开新建会话弹窗
//! x 47.5..63   窗口 + 叉（15.5 见方，独立圆角框）：关闭当前 view
//! x 70.5..86   窗口 + 圆圈（15.5 见方，独立圆角框）：历史连接记录菜单
//! x 96..       地址框（ⓘ | 完整会话地址 + 右端 > ▾）；与 ○ 留 10 点空气
//!
//! 原版是 **`+ × ○` 三颗各自带圆角方框、彼此分开的按钮**，加上 `+` 右侧
//! 那一截 `▾` 共 4 个控件；`▾` 与 `+` 共用一块底，另两颗各自独立。
//! ```
//!
//! ## 是「一条」，不是「窗格 chrome + 一块面板」
//!
//! 第一版把 x<98 那一段当成窗格自己的 chrome（画在行底 `#1C1C1C` 上、不跟着走），
//! 只让 x>98 的 `#333333` 面板可拖。用户当场纠正：「左侧那三个也是工具栏的一部分，
//! 你做成脱离的了」——**整条一起拖**才是预期行为。
//!
//! 所以现在从抓手到面板右缘是**一个矩形**、一个 `Area`、一次拖动。两段底色不同
//! 只是视觉分段（左段读 `dialog`、右段读 `tab`），不表示两个控件：
//! 左段的 `#1C1C1C` 与窗格同色，停靠时看起来像是「按钮直接坐在窗格上」，
//! 一拖走就露出它本来就在这条上。
//!
//! # 为什么全部手画
//!
//! 视觉基线的图标是 1 px 描边的几何图形，字体里没有对应字形；用 emoji 或
//! `⚙` 之类还要赌字体覆盖。全部走绘图原语（与 `session_icons.rs` /
//! `menu_tools.rs` 同一原则）。
//!
//! # 拖动的语义
//!
//! - 抓手、三颗按钮、面板空白处**都能拖**（按钮用 `Sense::click_and_drag`：
//!   按下不动是点击，按下移动是拖动，两者不打架）。
//! - 松手时整条的顶边落在工具行这条带里 → 重新停靠（`toolbar_pos = None`）。
//!   这是要求的回程：拖出去必须能拖回来。
//! - 位置存在 `TerminalWindow.toolbar_pos`，是**投影态**（和 `find_input` 同层），
//!   不进 `ViewState`——布局位置不是领域状态。
//!
//! # 为什么放在 `Area` 里
//!
//! 停靠时整条画在工具行内部；一旦被拖走，它就要落到工具行**外面**。而
//! `TopBottomPanel` 给的 `Ui` 的裁剪矩形就是条本身、`Ui::interact` 还会把
//! 点按区与裁剪矩形求交——直接画的话，拖出去之后既看不见也点不到。
//!
//! 所以整条**始终**走 `egui::Area`（`Order::Middle`，压在面板之上、对话框之下）：
//! 停靠时面积恰好等于行带，浮起时等于浮动矩形，裁剪与命中都由屏幕矩形兜底。
//! 两态共用同一个 `Id`，拖动中途由停靠变浮动时 egui 的 drag 状态不会断。
//!
//! # 右端三件（2026-11-08 补上）
//!
//! 视觉基线面板右端还有 `>`、`▾` 与行右端那颗 `⋮`，三颗都是**方形按钮**。
//! `>` = Go to this session（与地址栏 Enter 同一条落地）；`▾` = 展开候选
//! 列表；`⋮` = 窗格动作菜单。三者在本文件里绘制与接线（原 `tool_bar_tail.rs`
//! 的三颗菜单不再是这四控件方案的一部分）。面板段因此收窄 [`TAIL_W`]
//! 给 `⋮` 让出井位，拖动热区也避开右端按钮。

use crate::ui::*;
use term_core::session_runtime::SessionId;
use term_core::theme::CHROME_SCALE;

/// 画哪一条工具栏（ADR-0026）。
///
/// 单窗格：一条全窗工具栏，`salt = None`、`float = true`（保留整条拖走/回停）。
/// 分屏：每片 pane 各画一条，`salt = Some(pane)` 让所有 `egui` id 唯一、
/// `float = false` 固定在本格行带上——三格共用一个 `toolbar_pos` 会互相抢。
#[derive(Clone, Copy)]
pub(in crate::ui) struct BarScope {
    /// 面包屑取哪条会话的配置（分屏时是**本格**的活动会话，不是全局 `active`）。
    pub session: SessionId,
    /// 分屏时的 pane 身份；`None` = 单窗格全窗那一条（id 保持原样）。
    pub salt: Option<u64>,
    /// 是否允许整条拖走 / 浮起。分屏时 `false`。
    pub float: bool,
}

impl BarScope {
    /// 单窗格默认形态：全窗一条、可拖动。
    pub(in crate::ui) fn single(session: SessionId) -> Self {
        Self { session, salt: None, float: true }
    }

    fn id(&self, name: &'static str) -> egui::Id {
        match self.salt {
            Some(s) => egui::Id::new((name, s)),
            None => egui::Id::new(name),
        }
    }
}

use super::tool_bar_icons::{
    chrome_icon, icon_in, paint_caret, paint_grip, paint_panel, paint_strip,
    paint_window_cross, paint_window_plus, paint_window_ring,
};
use super::tool_bar_tail::TAIL_W;
use crate::ui::address::{self, RecentPick};

/// 行高。视觉基线 y 64..115（2×）→ 26 逻辑点。
pub(in crate::ui) const ROW_H: f32 = 26.0;

// ── 各元素的水平位置：相对**整条**左缘（已减去 8 点内边距） ──
/// 拖动抓手。
const GRIP_W: f32 = 5.0;
const GRIP_H: f32 = 17.0;
// 下面这些数按原版 2× 截图逐像素量出再除 2：+ 框 16 宽、▾ 框 11 宽，
// × / ○ 各 15.5 见方，框高统一 16。不是「通高 26」的大热区。
const BTN_H: f32 = 16.0;
/// 立体按钮组里「窗口 + 加号」那颗。
const NEW_DX: f32 = 9.5;
const NEW_W: f32 = 16.0;
/// 紧贴 `+` 右侧的下拉箭头。两者**同一视觉组**：共用一块立体底，
/// hover 遮罩同时覆盖（用户 2026-11-29 逐字要求：`+` 与 `▾` 一体）。
const CARET_DX: f32 = NEW_DX + NEW_W + 1.0;
const CARET_W: f32 = 11.0;
/// 面包屑右端 `>` / `▾` 两颗方形按钮的边长。
const TAIL_BTN: f32 = 18.0;
/// 窗口 + 叉（关闭视图）。
const CLOSE_DX: f32 = 47.5;
/// 窗口 + 圆圈（历史连接）。
const OPEN_DX: f32 = 70.5;
/// × / ○ 各自独立圆角方框的边长。
const ICON_W: f32 = 15.5;
/// 面板段的起点：这里往右换成 `#333333`。
///
/// `pub(super)`：底色与面板内容在 `tool_bar_icons` 里画，要用到这条分界。
pub(super) const PANEL_DX: f32 = 96.0;
/// 浮动时面板段的固定宽度：停靠宽度随窗口变，浮起来必须有一个确定值。
const PANEL_FLOAT_W: f32 = 520.0;
/// 浮动时整条的宽度 = 抓手与按钮段（0..98）+ 固定面板段。
const FLOAT_W: f32 = PANEL_DX + PANEL_FLOAT_W;
/// 立体底上下各收 1.5：视觉基线里它高 23、行高 26。
const BEVEL_INSET_Y: f32 = 1.5;

/// 一条工具栏的拖动状态：本帧位移 + 本帧是否松手。
///
/// 两者要分开收：位移在拖动中每帧都变，松手只在最后一帧发生一次。
#[derive(Default)]
struct Drag {
    delta: egui::Vec2,
    stopped: bool,
}

impl Drag {
    fn track(&mut self, resp: &egui::Response) {
        if resp.dragged() {
            self.delta = resp.drag_delta();
        }
        if resp.drag_stopped() {
            self.stopped = true;
        }
    }
}

/// 画整条工具栏。发射点在 `ui/mod.rs`（标签条之后的第二条 `TopBottomPanel`），
/// 经 `pane_tools::draw_pane_tools` 进来。
pub(in crate::ui) fn draw(win: &mut TerminalWindow, ui: &mut egui::Ui, scope: BarScope) {
    let dock = ui.max_rect();
    let font = egui::TextStyle::Button.resolve(ui.style());
    // 面包屑按 `scope.session` 取：分屏时是本格活动会话，单窗格时与旧
    // `tabs.get(active_slot())` 完全等价（调用方已把 active 翻成身份）。
    let entries = menu_entries(win);
    let lang = win.lang();
    // 地址栏 / 历史菜单要用的值先取出来：下面的绘制闭包不碰 `win`。
    let show_address = win.show_address_bar;
    let address_open = win.address.state.open;
    // 地址行本身就是输入框：没在编辑时显示当前会话的完整地址。
    // 借用不便，画完再把改动写回（与菜单意图同一个「收集后落地」套路）。
    let mut address_input = if address_open {
        win.address.state.input.clone()
    } else {
        win.address_display_text(scope.session)
    };
    let mut address_clicked = false;
    let mut address_changed = false;
    let recent = win.address.recent.clone();
    let has_recent = !recent.is_empty();
    let (new_on, close_on, open_on) = (
        !hidden(win, ToolAction::NewSession),
        !hidden(win, ToolAction::Disconnect),
        !hidden(win, ToolAction::Connect),
    );
    // 分屏时不允许浮起：`toolbar_pos` 是窗口级单份，三格共用会互相抢位置。
    let pos = if scope.float { win.toolbar_pos } else { None };
    let rect = match pos {
        None => dock,
        Some(p) => egui::Rect::from_min_size(p, egui::vec2(FLOAT_W, ROW_H)),
    };

    let mut drag = Drag::default();
    let mut picked: Option<ToolAction> = None;
    let mut plus_clicked = false;
    let mut caret_clicked = false;
    let mut close_view_clicked = false;
    let mut recent_pick: Option<RecentPick> = None;
    let mut go_clicked = false;
    let mut candidates_clicked = false;
    // 面板段被**点**了一下（而非拖动）。记下它本帧的矩形，画完再开地址栏
    // ——地址栏要拿它当锚点，而这个矩形只有 `Area` 内部才算得出来。
    let mut panel_clicked: Option<egui::Rect> = None;
    let mut panel_rect: Option<egui::Rect> = None;

    egui::Area::new(scope.id("pane_toolbar"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        // `fade_in` 必须关掉：淡入按 `i.time` 算，而夹具把时钟钉在 0，于是整条
        // 停在第一帧——`#333333` 的底被合成成 `#212121`（实测，还带 1 px 抖动），
        // 看起来像「没用设计令牌」。同一坑 `harness` / 浮动面板都踩过。
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            let cy = rect.center().y;
            let left = rect.left();
            paint_strip(ui.painter(), rect);

            // 抓手：点按区比点阵宽一圈，否则 5 点的点阵根本抓不住。
            let grip = egui::Rect::from_center_size(
                egui::pos2(left + GRIP_W / 2.0, cy),
                egui::vec2(GRIP_W + 8.0, ROW_H),
            );
            // 分屏时抓手不接拖动：三格共用 `toolbar_pos`，拖起来会互相躲。
            let grip_sense = if scope.float {
                egui::Sense::drag()
            } else {
                egui::Sense::hover()
            };
            let resp = ui.interact(grip, scope.id("tool_grip"), grip_sense);
            paint_grip(
                ui.painter(),
                egui::Rect::from_center_size(grip.center(), egui::vec2(GRIP_W, GRIP_H)),
            );
            drag.track(&resp);

            // 控件 1+2：`+` 与紧贴它的 `▾` 共用一块立体底，hover 遮罩同时
            // 覆盖两者（原版是一体组合，不是两颗分开的按钮）。
            if new_on {
                let plus = slot(left, cy, NEW_DX, NEW_W);
                let caret = slot(left, cy, CARET_DX, CARET_W);
                let group = egui::Rect::from_min_max(plus.min, caret.max);
                let rp = hit(ui, scope.id("tool_new"), plus);
                let rc = hit(ui, scope.id("tool_caret"), caret);
                paint_combo(ui.painter(), &rp, &rc, group);
                rp.clone().on_hover_text(format!("{}    Meta+N  (Meta+N)", t(lang, "New Session")));
                rc.clone().on_hover_text(t(lang, "New Session"));
                if rp.clicked() {
                    plus_clicked = true;
                }
                if rc.clicked() {
                    caret_clicked = true;
                }
                drag.track(&rp);
                drag.track(&rc);
            }

            // 控件 3：`×` 独立按钮，关闭当前 view。
            if close_on {
                let r = slot(left, cy, CLOSE_DX, ICON_W);
                let resp = hit(ui, scope.id("tool_close"), r);
                paint_button(ui.painter(), &resp, r);
                paint_window_cross(ui.painter(), icon_in(r), chrome_icon());
                resp.clone().on_hover_text(format!("{}    Meta+Shift+W", t(lang, "Close View")));
                if resp.clicked() {
                    // 真关 view（标签消失），不是只断 PTY 的 Disconnect。
                    close_view_clicked = true;
                }
                drag.track(&resp);
            }
            // 控件 4：`○` 独立按钮，展开历史连接记录菜单。
            if open_on {
                let r = slot(left, cy, OPEN_DX, ICON_W);
                let mut history_resp = None;
                ui.scope_builder(egui::UiBuilder::new().id_salt("tool_history").max_rect(r), |ui| {
                    let inner = egui::menu::menu_custom_button(
                        ui,
                        egui::Button::new("").frame(false).min_size(r.size()),
                        |ui| address::draw_recent_menu(ui, lang, &recent, has_recent, &mut recent_pick),
                    );
                    history_resp = Some(inner.response);
                });
                if let Some(resp) = history_resp {
                    paint_button(ui.painter(), &resp, r);
                    resp.on_hover_text(t(lang, "Recent connections"));
                }
                paint_window_ring(ui.painter(), icon_in(r), chrome_icon());
            }

            // 面板段：停靠时铺满剩余宽度，浮动时跟整条一起走（宽 520）。
            // 右端收窄 TAIL_W 给 `⋮` 留井位（视觉基线里地址栏框在它之前结束）。
            let panel = egui::Rect::from_min_max(
                egui::pos2(left + PANEL_DX, rect.top()),
                egui::pos2(rect.right() - TAIL_W, rect.bottom()),
            );
            let tail = egui::Rect::from_min_max(
                egui::pos2(panel.right(), rect.top()),
                rect.max,
            );
            // 拖动热区避开右端三颗菜单：叠上去会跟 `menu_custom_button` 抢同一次按下。
            let drag_area = egui::Rect::from_min_max(
                panel.min,
                egui::pos2(panel.right() - 46.0, panel.bottom()),
            );
            // `click_and_drag`（而不是 `drag`）——按下不动是「开地址栏」，
            // 按下移动是「拖动整条」。两个 sense 在 egui 里本来就互斥判定，
            // `clicked()` 只在「按下又松开且没移动」时为真，所以整条工具栏
            // 照旧拖得动（下面那句 `drag.track(&resp)` 一行没改）。
            // 地址栏关掉时 `clicked()` 不再翻译成「开浮层」，拖动不受影响。
            let resp = ui.interact(
                drag_area,
                scope.id("tool_panel"),
                egui::Sense::click_and_drag(),
            );
            // 地址栏关掉时整段不画也不接点击：左端按钮组与右端三件照旧，
            // 拖动热区也照旧（整条工具栏仍能拖走）。
            if show_address {
                // 空 crumbs：只复用面板底 + `ⓘ` + 竖线，不画面包屑箭头。
                paint_panel(ui.painter(), panel, &[], &font);
                // 这一行本身就是输入框（原版 `ⓘ | shell:///…`），点文字
                // 聚焦并全选；候选浮层只在下方按需弹出。
                let text_rect = egui::Rect::from_min_max(
                    egui::pos2(panel.left() + 36.0, panel.top() + 2.0),
                    egui::pos2(panel.right() - 48.0, panel.bottom() - 2.0),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
                    ui.set_width(text_rect.width());
                    let mut out = egui::TextEdit::singleline(&mut address_input)
                        .id(egui::Id::new(address::ADDRESS_INPUT_ID)).frame(false)
                        .font(font.clone())
                        .hint_text(t(lang, "Host, user@host, or pick a session"))
                        .desired_width(text_rect.width()).show(ui);
                    let resp = out.response.clone();
                    if resp.clicked() || resp.gained_focus() {
                        let len = address_input.chars().count();
                        let all = egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0), egui::text::CCursor::new(len));
                        out.state.cursor.set_char_range(Some(all));
                        out.state.store(ui.ctx(), resp.id);
                        resp.request_focus();
                        address_clicked = true;
                    } else if address_open && !resp.has_focus() {
                        resp.request_focus();
                    }
                    address_changed |= resp.changed();
                    if resp.has_focus() {
                        let stroke = egui::Stroke::new(1.0, ui.visuals().selection.stroke.color);
                        ui.painter().rect_stroke(text_rect.expand(2.0), 2.0, stroke);
                    }
                });
            }
            panel_rect = Some(panel);

            // 面包屑右端三颗**方形**按钮：`>` 落地当前地址、`▾` 展开候选、
            // `⋮` 保留窗格动作菜单。与面板拖动热区互不重叠。
            let ink = chrome_icon();
            let goto = square_at(panel.right() - 34.0, panel.center().y);
            let caret = square_at(panel.right() - 12.0, panel.center().y);
            let kebab = square_at(tail.center().x, tail.center().y);
            ui.painter().rect_filled(tail, 0.0, crate::theme::chrome(CHROME_SCALE.dialog));
            let goto_resp = square_button(ui, scope.id("address_go"), goto);
            let caret_resp = square_button(ui, scope.id("address_candidates"), caret);
            paint_greater(ui.painter(), goto, ink);
            paint_vee(ui.painter(), caret, ink);
            goto_resp.clone().on_hover_text(t(lang, "Go to this session"));
            caret_resp.clone().on_hover_text(t(lang, "Show candidates"));
            if goto_resp.clicked() {
                go_clicked = true;
            }
            if caret_resp.clicked() {
                candidates_clicked = true;
            }
            let mut tool_pick = None;
            ui.scope_builder(
                egui::UiBuilder::new().id_salt("tail_actions").max_rect(kebab),
                |ui| {
                    egui::menu::menu_custom_button(
                        ui,
                        egui::Button::new("").frame(false).min_size(kebab.size()),
                        |ui| {
                            for (action, label) in &entries {
                                if ui.button(*label).clicked() {
                                    tool_pick = Some(*action);
                                    ui.close_menu();
                                }
                            }
                        },
                    );
                },
            );
            // 原版最右 `⋮` 是**裸三点，没有方框**：命中区仍是 kebab 矩形。
            paint_kebab(ui.painter(), kebab, ink);
            if let Some(action) = tool_pick {
                picked = Some(action);
            }

            drag.track(&resp);
            if show_address && resp.clicked() {
                panel_clicked = Some(panel);
            }

            // 浮起来才描边：停靠时整条与窗格同底，加框会凭空多出一条横线。
            if pos.is_some() {
                ui.painter().rect_stroke(
                    rect,
                    0.0,
                    egui::Stroke::new(1.0, crate::theme::chrome(CHROME_SCALE.border)),
                );
            }
        });

    if plus_clicked || caret_clicked {
        // `+` 与 `▾` 都落地到新建会话弹窗（前者主入口，后者同款弹窗入口）。
        picked = Some(ToolAction::NewSession);
    }
    if let Some(action) = picked {
        win.handle_tool_action(action);
    }
    if close_view_clicked {
        // 从菜单树按 label 取 ID，投影层零命令字面量；落到既有的
        // `ShellAction::Close → Effect::CloseActiveTab → close_active_view()`
        // 路径，标签真的消失（而非只断 PTY 后挂着「按 Enter 重连」）。
        if let Some(id) = close_view_command() {
            win.dispatch(id);
        }
    }
    // 历史菜单（第 4 颗 `○`）的三条动作统一在 Area 之外落地。
    if let Some(pick) = recent_pick {
        win.apply_recent_pick(pick);
    }
    // 地址行被点 / 改动：先把编辑缓冲写回，再让 `>` / `▾` 看到最新文本。
    if address_changed || address_clicked {
        if !win.address.state.open {
            let anchor = panel_rect.or(panel_clicked);
            win.open_address_bar(&address_input, anchor);
        } else {
            win.address.state.input = address_input.clone();
            if address_changed {
                win.address.state.selected = 0;
                win.address.problem = None;
            }
        }
    }
    // 右端两颗方形按钮与面板点击共用同一个锚点矩形。
    let anchor = panel_rect.or(panel_clicked);
    if go_clicked {
        win.address_go(anchor);
    }
    if candidates_clicked {
        win.toggle_address_candidates(anchor);
    }
    // 面板段（不是文字区）点了一下 → 地址行进入编辑态，保留当前地址文字。
    if let Some(panel) = panel_clicked {
        if !win.address.state.open {
            win.open_address_bar(&address_input, Some(panel));
        }
    }
    // delta 是**本帧**位移，所以累加到已存的位置上；停靠态第一次拖动时以停靠位
    // 为起点，整条才不会被瞬移。
    // 分屏时 `scope.float == false`：位置是每格自己的行带，不写窗口级 `toolbar_pos`。
    if scope.float {
        if drag.delta != egui::Vec2::ZERO {
            let base = pos.unwrap_or(dock.min);
            win.toolbar_pos = Some(clamp_to(ui.ctx().screen_rect(), base + drag.delta));
        }
        // 回程：松手时顶边落在工具行这条带里就重新停靠。
        if drag.stopped {
            if let Some(p) = win.toolbar_pos {
                if should_redock(p.y, dock.top()) {
                    win.toolbar_pos = None;
                }
            }
        }
    }
}

/// 松手位置算不算「放回工具行」。
///
/// 判据是**整条顶边与停靠位的距离**，不是指针位置：指针可以落在条里而整条还
/// 在下面。留半个行高的容差，是为了让「差一点没放进去」也能回位。
fn should_redock(panel_top: f32, dock_top: f32) -> bool {
    (panel_top - dock_top).abs() <= ROW_H / 2.0
}

/// 浮动位置不许飘出窗口：至少留 `KEEP` 点露在外面，否则拖丢了就再也抓不回来。
fn clamp_to(screen: egui::Rect, p: egui::Pos2) -> egui::Pos2 {
    const KEEP: f32 = 60.0;
    egui::pos2(
        p.x.clamp(screen.right() - FLOAT_W + KEEP, screen.right() - KEEP),
        p.y.clamp(screen.top(), screen.bottom() - ROW_H),
    )
}

// ── 小工具 ────────────────────────────────────────────────────────────────

fn slot(left: f32, cy: f32, dx: f32, w: f32) -> egui::Rect {
    egui::Rect::from_center_size(egui::pos2(left + dx + w / 2.0, cy), egui::vec2(w, ROW_H))
}

/// 工作台「工具栏定制」页写的隐藏位。索引对的是 `TerminalWindow.tools`，
/// 所以这里必须按**动作**回查，不能按下标——工具栏上这三颗的位置是钉死的。
fn hidden(win: &TerminalWindow, action: ToolAction) -> bool {
    win.tools.iter().enumerate().any(|(i, t)| {
        t.action == action && win.view.center.hidden_tools.get(i).copied().unwrap_or(false)
    })
}

/// 整条上的按钮用 `click_and_drag`：按下不动是点击，按下移动是拖动整条。
///
/// 只用 `Sense::click()` 的话，在按钮上起手就拖不动整条；只用 `Sense::drag()`
/// 则按钮永远点不亮。这两个 sense 在 egui 里本来就是互斥判定的，合起来用不会
/// 互相抢——`clicked()` 只在「按下又松开且没移动」时为真。
fn hit(ui: &mut egui::Ui, id: egui::Id, rect: egui::Rect) -> egui::Response {
    ui.interact(rect, id, egui::Sense::click_and_drag())
}

/// 一颗平面按钮的 hover 遮罩。点击判定在调用处——那里才知道它对应哪个动作。
fn paint_button(p: &egui::Painter, resp: &egui::Response, rect: egui::Rect) {
    if resp.hovered() || resp.is_pointer_button_down_on() {
        p.rect_filled(rect.shrink2(egui::vec2(0.0, 3.0)), 2.0,
            crate::theme::chrome(CHROME_SCALE.hover));
    }
}

/// `+` 与 `▾` 的**共用**立体底：任一按钮 hover / 按下，整组一起亮。
/// 这正是原版「新建和历史那两个按钮 hover 遮罩同时覆盖」的要求。
fn paint_combo(
    p: &egui::Painter,
    plus: &egui::Response,
    caret: &egui::Response,
    group: egui::Rect,
) {
    let lit = plus.hovered()
        || caret.hovered()
        || plus.is_pointer_button_down_on()
        || caret.is_pointer_button_down_on();
    if lit {
        super::bevel(p, group.shrink2(egui::vec2(0.0, BEVEL_INSET_Y)));
    }
    let ink = chrome_icon();
    // 图标各自落在自己那一半命中区，绘制与点击都用同一组几何常量。
    let plus_rect = egui::Rect::from_center_size(
        egui::pos2(group.left() + NEW_W / 2.0, group.center().y),
        egui::vec2(NEW_W, ROW_H),
    );
    paint_window_plus(p, icon_in(plus_rect), ink);
    let caret_center_x = group.left() + NEW_W + CARET_W / 2.0;
    paint_caret(
        p,
        egui::Rect::from_center_size(
            egui::pos2(caret_center_x, group.center().y),
            egui::vec2(4.5, 3.0),
        ),
        ink,
    );
}

/// 面包屑右端方形按钮的命中矩形（正方形，不是通高竖条）。
fn square_at(cx: f32, cy: f32) -> egui::Rect {
    egui::Rect::from_center_size(egui::pos2(cx, cy), egui::vec2(TAIL_BTN, TAIL_BTN))
}

/// 方形按钮：hover 铺遮罩 + 描边，未悬停也能看出它是一颗独立按钮。
fn square_button(ui: &mut egui::Ui, id: egui::Id, rect: egui::Rect) -> egui::Response {
    let resp = ui.interact(rect, id, egui::Sense::click());
    let p = ui.painter();
    if resp.hovered() || resp.is_pointer_button_down_on() {
        p.rect_filled(rect.shrink(2.0), 2.0, crate::theme::chrome(CHROME_SCALE.hover));
    }
    p.rect_stroke(
        rect.shrink(1.0),
        2.0,
        egui::Stroke::new(1.0, crate::theme::chrome(CHROME_SCALE.border)),
    );
    resp
}

fn paint_greater(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    let (cx, cy) = (r.center().x, r.center().y);
    let stroke = egui::Stroke::new(1.2, c);
    p.line_segment(
        [egui::pos2(cx - 3.0, cy - 5.0), egui::pos2(cx + 3.0, cy)],
        stroke,
    );
    p.line_segment(
        [egui::pos2(cx + 3.0, cy), egui::pos2(cx - 3.0, cy + 5.0)],
        stroke,
    );
}

fn paint_vee(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    let (cx, cy) = (r.center().x, r.center().y);
    let stroke = egui::Stroke::new(1.2, c);
    p.line_segment(
        [egui::pos2(cx - 4.0, cy - 2.0), egui::pos2(cx, cy + 2.0)],
        stroke,
    );
    p.line_segment(
        [egui::pos2(cx, cy + 2.0), egui::pos2(cx + 4.0, cy - 2.0)],
        stroke,
    );
}

fn paint_kebab(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    for dy in [-4.5, 0.0, 4.5] {
        p.circle_filled(egui::pos2(r.center().x, r.center().y + dy), 1.1, c);
    }
}

/// 按菜单树的 label 找命令 ID（和右键菜单的 `menu_id` 同一口径，不写死 ID）。
///
/// 用的是「Close Window」那条：`parse` → `ShellAction::Close` →
/// `Effect::CloseActiveTab` → `close_active_view()` → `close_tab()`，
/// 才是用户要的「关掉当前 view」。菜单里那条叫「Close View」的
/// `Window.CloseActiveView` 目前只映射到 `Effect::Disconnect`（断线但留标签），
/// 不能拿来兑现 tooltip 的承诺。
fn close_view_command() -> Option<&'static str> {
    fn find(items: &[term_app::menu::Item]) -> Option<&'static str> {
        items.iter().find_map(|item| match item {
            term_app::menu::Item::Action { label, id }
            | term_app::menu::Item::Check { label, id, .. } if *label == "Close Window" => Some(*id),
            term_app::menu::Item::Submenu { items, .. } => find(items),
            _ => None,
        })
    }
    term_app::menu::menus().iter().find_map(|m| find(&m.items))
}

/// 下拉菜单的条目：`self.tools` 里**已接线**且未被隐藏的那些。
///
/// 为什么不写死一张表：工作台的「工具栏定制」页改的是 `hidden_tools`，写死一张
/// 表就等于让那个开关对着空气生效。同理，`Refresh` / `SFTP` / `Serial`
/// 三个动作在 `handle_tool_action` 里是 `_ => {}`，列出来就是点了没反应的假条目。
fn menu_entries(win: &TerminalWindow) -> Vec<(ToolAction, &'static str)> {
    win.tools
        .iter()
        .enumerate()
        .filter(|(i, t)| {
            !win.view.center.hidden_tools.get(*i).copied().unwrap_or(false) && wired(t.action)
        })
        .map(|(_, t)| (t.action, t.tooltip))
        .collect()
}

/// `handle_tool_action` 里真的有分支的动作。
fn wired(action: ToolAction) -> bool {
    matches!(
        action,
        ToolAction::NewSession
            | ToolAction::Connect
            | ToolAction::Disconnect
            | ToolAction::Settings
            | ToolAction::Terminal
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_dropped_back_in_the_row_redocks() {
        // 顶边与停靠位差不到半个行高 → 回位。
        assert!(should_redock(62.0, 62.0));
        assert!(should_redock(62.0 + ROW_H / 2.0 - 0.1, 62.0));
        assert!(should_redock(62.0 - ROW_H / 2.0 + 0.1, 62.0));
    }

    #[test]
    fn a_panel_dragged_away_stays_floating() {
        // 拖到终端里就不该自己弹回去——否则「拖出去」这件事根本没发生。
        assert!(!should_redock(62.0 + ROW_H, 62.0));
        assert!(!should_redock(400.0, 62.0));
    }

    #[test]
    fn the_floating_panel_keeps_a_handle_on_screen() {
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0));
        // 往右拖出屏幕：左边至少留 60 点可抓，右缘可以溢出。
        let far = clamp_to(screen, egui::pos2(5000.0, 100.0));
        assert_eq!(far.x, 1280.0 - 60.0);
        assert!(far.x + FLOAT_W > screen.right());
        // 往上/下超界：夹在屏幕内，整条始终完整可见。
        assert_eq!(clamp_to(screen, egui::pos2(100.0, -50.0)).y, 0.0);
        assert_eq!(
            clamp_to(screen, egui::pos2(100.0, 5000.0)).y,
            800.0 - ROW_H
        );
    }

    #[test]
    fn the_whole_row_travels_as_one_piece() {
        // 抓手与面板段在同一个矩形里，宽度差就是按钮段——这条守着「别再把它拆开」。
        // 两个都是布局常量之间的不变式，用 `const {}` 块让它在编译期就炸，不必等
        // 测试跑到这里；clippy 的 `assertions_on_constants` 也是这么要求的。
        const { assert!(FLOAT_W == PANEL_DX + PANEL_FLOAT_W) };
        const { assert!(FLOAT_W > PANEL_DX) };
        // 四控件都到面板左缘为止，谁也没越过分界线；`▾` 紧贴 `+`，与它一体。
        const { assert!(OPEN_DX + ICON_W <= PANEL_DX) };
        const { assert!(CARET_DX == NEW_DX + NEW_W + 1.0) };
        const { assert!(CLOSE_DX > CARET_DX + CARET_W) };
        const { assert!(OPEN_DX > CLOSE_DX + ICON_W) };

        // 原版：`+` 与 `▾` 共用一块立体底，任一悬停整组一起亮；两颗平面
        // 图标（`×` / `○`）各自独立，遮罩只在自己 hover 时出现。
        let source = include_str!("tool_bar.rs");
        let combo_fn = source
            .split("fn paint_combo")
            .nth(1)
            .expect("+ / ▾ 组合的绘制函数")
            .split("/// 面包屑右端方形按钮")
            .next()
            .expect("组合绘制函数体");
        assert!(
            combo_fn.contains("plus.hovered()") && combo_fn.contains("caret.hovered()"),
            "+ 与 ▾ 的共用遮罩必须绑到两颗按钮的 hover，不能常显、也不能只亮一颗"
        );
        assert!(
            source.contains("Meta+N  (Meta+N)") && source.contains("Meta+Shift+W"),
            "+ 与 × 的 hover 文案必须带原版快捷键"
        );
        // 真渲染点击（+ / ▾ / ×）折进 address_tests.rs 既有用例，避免本文件
        // 顶破 4j 的 500 代码行门禁；这里只留几何与源码判据。
    }
}
