//! 地址栏（Address Bar）—— 投影层。
//!
//! # 这是什么
//!
//! 工具栏面板段（视觉基线里那条 `(i) ▸ 分组 ▸ 会话` 的灰条）点一下，会从它的
//! 左下角展开一个**连接目标输入框**：敲 `user@host:2222` 回车就连过去，或者从
//! 下拉里挑「已打开的标签 / 会话库里配好的会话 / 最近用过的地址」。
//! 逻辑判定全在 `term_app::address`（字符串层）与本模块的 [`plan`]（映射层），
//! 本文件只做三件事：**开合**、**绘制**、**把激活意图落到窗口上**。
//!
//! # 文本选择由 `TextEdit` 原生能力满足
//!
//! 光标、拖动选择、双击选词、`Ctrl/Cmd + A`、`Ctrl/Cmd + C/V` 全部是
//! `egui::TextEdit` 自带的。自己画一个输入框去对齐这些行为，只会得到一份
//! 「看起来能选、其实选不了」的假输入框——需求写了「不自己造轮子」，这是
//! 那条要求的实现方式：**用真的控件**。
//!
//! # 为什么是 `Area` 而不是 `Window`
//!
//! 它锚在工具栏面板段上（一个随时会变的矩形），没有标题栏、不该能被拖走、
//! 打开即抢键盘焦点。`Window` 那一套（标题 / 折叠 / 记忆位置）全是负担。
//! `Order::Foreground` 让它盖在一切面板与普通浮层之上——它是直接输入焦点。
//!
//! **唯一压不住的东西是危险操作的模态**：关闭确认 / 粘贴确认挂着的时候整段
//! 不画（见 `draw_address_bar` 第一个早退）。理由很实在——那两个弹窗问的是
//! 「要不要把会话关掉」，此刻在上面盖一个能敲字的框，用户按下的 Enter 就
//! 可能被两边同时认领。

mod plan;
mod rows;

// `↻` 画在地址栏右端（tool_bar.rs 调用），图元与候选行同住 rows.rs。
pub(in crate::ui) use rows::{display_target, normalize_input, paint_reconnect};

/// 激活态全选底色（浅蓝）。渲染级测试按这枚令牌钉色。
pub(in crate::ui) const ACTIVE_SELECTION_BG: egui::Color32 =
    egui::Color32::from_rgb(0xD6, 0xE8, 0xF9);

// 单测单独一个文件：`plan.rs` 的纯函数要逐条钉住（名字里的 `:port`、去重、
// 三种激活意图），而 `mod.rs` 已经贴着 500 行上限。挂载写法照
// `dialogs/session_form.rs` 的 `#[path = ...]`。
#[cfg(test)]
#[path = "address_tests.rs"]
mod address_tests;
#[cfg(test)]
#[path = "focus_gate_tests.rs"]
mod focus_gate_tests;

use crate::ui::shell::{
    apply_popup_style, draw_menu_row, menu_separator, CheckCell, MenuRowState, RowLook,
};
use crate::ui::*;
use term_app::address::{
    move_selection, parse_target, push_recent, render_target, window_start, AddressKind,
    AddressState, Candidate, Target,
};
use term_app::i18n::Lang;
use term_core::session_runtime::SessionId;
use term_core::theme::CHROME_SCALE;

use plan::Activation;

/// 没有锚点时（工具行被关掉 / 还没画过）的浮层宽度。
const FALLBACK_W: f32 = 460.0;
/// 锚点面板被拖得很窄时的下限：再窄连一个 `user@host:22` 都看不全。
const MIN_W: f32 = 320.0;
/// 下拉一屏最多画几行，超出的靠 `window_start` 滚动。
const VISIBLE_ROWS: usize = 10;
/// 输入框的稳定 id：单测按它读 `TextEditState`，验证「点一下即全选」。
pub(in crate::ui) const ADDRESS_INPUT_ID: &str = "address_bar_input";

/// 地址栏的投影态。
///
/// 逻辑状态（开没开 / 输入 / 选中）在 `term_app::address::AddressState` 里，
/// 这里补三样本层才需要的东西：
///
/// - `anchor`：打开时工具栏面板段的矩形。**每一次开都重取**，因为面板可以随
///   窗口宽度变长、也可以被拖走——上一帧的矩形这一帧就可能是错的；
/// - `problem`：上一帧的解析错误，画在输入框下面一行。不进 `ViewState`
///   （那是领域状态），也不弹 toast（地址栏自己的报错应该长在自己身上）；
/// - `recent`：`prefs.recent_targets` 的**渲染期副本**。每帧都要拿它拼候选，
///   而拼候选在一个帧循环里——不能每帧读一次 `prefs.json`（空闲 0 CPU
///   会当场变成空话）。打开那一刻读一次，之后只在本模块内增删。
pub(in crate::ui) struct AddressBar {
    /// 开没开 / 输入 / 选中下标（判定都在 `term_app::address` 里）。
    pub state: AddressState,
    /// 打开时的锚点（工具栏面板段左下角）。`None` = 窗口左上角兜底。
    pub anchor: Option<egui::Rect>,
    /// 上一帧的解析错误，画在输入框下方（红色一行），不弹 toast。
    pub problem: Option<String>,
    /// `prefs.recent_targets` 的渲染期副本（见结构体注释）。
    pub recent: Vec<String>,
    /// 候选列表是否展开。开关在工具栏面包屑右端的 `▾`（见 `shell/tool_bar.rs`），
    /// 不在输入框里：点输入框只聚焦 + 全选，绝不顺便展开列表。
    pub candidates_open: bool,
}

impl AddressBar {
    pub(in crate::ui) fn new() -> Self {
        Self::default()
    }
}

impl Default for AddressBar {
    fn default() -> Self {
        Self {
            state: AddressState::new(),
            anchor: None,
            problem: None,
            recent: Vec::new(),
            candidates_open: false,
        }
    }
}

/// 「历史连接记录」菜单里选了什么——现在挂在工具栏第 4 颗 `○` 上。
///
/// 三项各自对应一条真动作（不画点了没反应的假条目）：重开最近关闭的视图、
/// 一串最近会话 URL、清空最近地址。`MENU_W` 给 `tool_bar.rs` 复用同一份宽度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum RecentPick {
    /// 重开最近关闭的视图——复用标签右键的那条命令。
    ReopenClosed,
    /// 点「最近使用」里第 n 条 URL：按地址跳过去。
    Recent(usize),
    /// 清空最近地址并落盘。
    ClearRecent,
}

pub(in crate::ui) const MENU_W: f32 = 320.0;

/// 会话配置 → 面包屑层级。`address_crumbs` 的纯函数本体（可单测）。
pub(in crate::ui) fn config_crumbs(config: &term_core::session::SessionConfig) -> Vec<String> {
    let protocol = plan::config_target(config)
        .split("://")
        .next()
        .unwrap_or_default()
        .to_string();
    let mut out = Vec::new();
    if !protocol.is_empty() { out.push(protocol); }
    out.extend(
        config
            .group
            .split('/')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string),
    );
    let name = config.name.trim();
    if !name.is_empty() {
        out.push(name.to_string());
    }
    out
}

/// 激活态：整条地址区就是一个输入框（浅蓝全选 + 深字），主题蓝外框铺满整条；
/// `ⓘ |` 与右端三颗画在框内/框侧，不另造一个小输入框。
pub(in crate::ui) fn draw_active_input(
    ui: &mut egui::Ui,
    panel: egui::Rect,
    font: egui::FontId,
    text: &mut String,
    id: egui::Id,
    clicked: &mut bool,
    changed: &mut bool,
    lost_focus: &mut bool,
) {
    const FG: egui::Color32 = egui::Color32::from_rgb(0x1C, 0x1C, 0x1C);
    // owner 素材：整条地址区**就是输入框**，蓝色是它的外框；浅蓝全选只包文字。
    // 框从竖线右侧起、铺到面板右缘，右端三颗按钮画在框之上。
    let field = egui::Rect::from_min_max(
        egui::pos2(panel.left() + 31.0, panel.top() + 1.0),
        egui::pos2(panel.right() - 2.0, panel.bottom() - 1.0));
    // owner 实拍：蓝框从面板最左缘起，把 `ⓘ` 也包在里面；`field` 只管文字，
    // 两者不能合并——改动 field 会让浅蓝全选文字跟着挪位。
    let frame_rect = egui::Rect::from_min_max(
        egui::pos2(panel.left() + 1.0, panel.top()),
        egui::pos2(panel.right() - 2.0, panel.bottom()));
    // 垂直留白按「行高在整条框里居中」算：`singleline` 的文本行盒约一行高，
    // 上下 margin 各占剩余高度的一半（工具行 24pt / 行高 16pt 时约 4pt）。
    // 不能强行 `.max(4.0)`：框比行高+8 矮时 outer rect 会顶出框、中心反偏。
    // `vertical_align(Center)` 再保证 galley 落在 inner rect 中线——浅蓝全选
    // 底色画进 galley 的 mesh，所以文字居中时它必然跟着居中。
    let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
    let v_margin = ((field.height() - row_h) * 0.5).max(0.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| {
        ui.set_width(field.width());
        ui.visuals_mut().selection.bg_fill = ACTIVE_SELECTION_BG;
        // egui 0.35 的 `TextEdit` 一旦给了 `frame` 就**不再读 `margin`**
        // （builder.rs：`frame.unwrap_or_else(|| Frame::new().inner_margin(margin))`）。
        // 0.29 里是两件事：`margin` 决定正文内边距、`frame` 只管背景。所以升级后
        // 只留 `.margin(..)` 会被静默丢弃——文字水平内缩少了 10pt、又因为正文行高
        // （15）比框高（14）大，AtomLayout 把 galley 顶到上缘（不再像 0.29 那样
        // 溢出居中），整行就低了 2.5pt。这里把旧 `margin(10, v_margin)` 合进
        // frame 的 `inner_margin`，正文位置才回到 0.29 的样子。
        let mut out = egui::TextEdit::singleline(text)
            .id(id)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(
                10,
                v_margin as i8,
            )))
            .font(font.clone())
            .text_color(FG)
            .vertical_align(egui::Align::Center)
            .min_size(field.size())
            .show(ui);
        let resp = out.response.clone();
        // 打开 / 再点一次 → 全选。用临时标记而不是 `gained_focus()`：焦点是本帧末
        // 请求来的，`gained_focus` 下一帧恒为 false（egui 的 id_previous_frame）。
        let selected = ui.memory(|m| m.data.get_temp::<bool>(id).unwrap_or(false));
        if resp.clicked() || (resp.has_focus() && !selected) {
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(text.chars().count()),
            );
            out.state.cursor.set_char_range(Some(all));
            out.state.store(ui.ctx(), resp.id);
            ui.memory_mut(|m| m.data.insert_temp(id, true));
            *clicked = true;
        }
        // 失焦即收起：点别处要把地址行还原成面包屑，不能永远停在编辑态。
        if resp.lost_focus() { *lost_focus = true; }
        // 不再在这里**每帧自动夺回焦点**：地址栏开着的下一帧，`open_address_bar`
        // 已经请求过焦点；而「点了终端」时终端的 `request_focus`（`pane.rs`）跑在
        // 工具行之后，同一帧就赢。若这里再无条件 `request_focus`，终端拿到的焦点
        // 会在下一帧被地址输入框抢回去（`!selected` 恒真时每帧都抢），方向键从此
        // 不再进 PTY。开 / 点两条路都已请求焦点，这里不需要兜底。
        *changed |= resp.changed();
        // 原版是方角（0 圆角），不是之前的 2pt 圆角。
        ui.painter().rect_stroke(
            frame_rect,
            0.0,
            egui::Stroke::new(1.0, crate::theme::chrome(CHROME_SCALE.focus)), egui::StrokeKind::Outside
        );
    });
}

/// 画历史连接记录菜单（工具栏 `○` 与地址栏共用这一份，不写第二套）。
pub(in crate::ui) fn draw_recent_menu(
    ui: &mut egui::Ui,
    lang: Lang,
    recent: &[String],
    has_recent: bool,
    out: &mut Option<RecentPick>,
) {
    apply_popup_style(ui);
    ui.set_width(MENU_W);
    // ① 重开最近关闭的视图：R 是助记符，快捷键列照原版。
    if menu_row(
        ui,
        t(lang, "Reopen Closed View"),
        Some(0),
        "Meta+Shift+T",
        true,
    ) {
        *out = Some(RecentPick::ReopenClosed);
        ui.close();
    }
    // ②③ 最近会话 URL 是**数据**（`prefs.recent_targets`），一条也不造假。
    if !recent.is_empty() {
        menu_separator(ui);
        for (index, url) in recent.iter().enumerate() {
            if menu_row(ui, url, None, "", true) {
                *out = Some(RecentPick::Recent(index));
                ui.close();
            }
        }
        menu_separator(ui);
    }
    // ④ 清空最近地址，与菜单栏那条命令落地到同一个函数。
    if menu_row(ui, t(lang, "Clear Recent Urls"), None, "", has_recent) {
        *out = Some(RecentPick::ClearRecent);
        ui.close();
    }
}

/// 一帧里在浮层内部收集到的意图：候选行被点了几号。
///
/// 不开下拉时输入框只聚焦；`>` / `▾` 两颗方形按钮在工具栏那一行，它们的
/// 意图由 `tool_bar.rs` 直接落到 [`TerminalWindow::address_go`] /
/// [`TerminalWindow::toggle_address_candidates`]，不经过这里。
#[derive(Default)]
struct Outcome {
    row: Option<usize>,
}

impl TerminalWindow {
    /// 工具行那一行地址输入框默认显示的文字：当前会话的完整地址。
    ///
    /// 原版那一行本身就是输入框（`ⓘ | shell:///…`），不是面包屑 + 下面另一个
    /// 空框。所以没在编辑时也要拿当前标签的配置拼出这一串。
    pub(in crate::ui) fn address_display_text(&self, session: SessionId) -> String {
        self.tabs
            .iter()
            .find(|tab| tab.identity == session)
            .or_else(|| self.tabs.first())
            .map(|tab| display_target(&tab.config))
            .unwrap_or_default()
    }

    /// 未激活时面板段显示的**面包屑**（`▸ 协议 ▸ 分组 ▸ 会话名`）。
    ///
    /// 协议取 `config_target` 的 `://` 前缀（与 URL 同一份规则，不会写出第二套
    /// 协议拼写）；分组按 `/` 拆层级、跳过空段；末段是会话名。空分组不画空箭头。
    pub(in crate::ui) fn address_crumbs(&self, session: SessionId) -> Vec<String> {
        let Some(tab) = self.tabs.iter().find(|t| t.identity == session)
            .or_else(|| self.tabs.first()) else { return Vec::new() };
        config_crumbs(&tab.config)
    }

    /// 活动标签是否已断开。断开时右端第一颗画 `↻`（重连）而不是 `>`。
    pub(in crate::ui) fn address_disconnected(&self, session: SessionId) -> bool {
        self.tabs.iter().find(|t| t.identity == session).or_else(|| self.tabs.first())
            // 没有标签时没有「那条连接」可重连，退回 `>`（空夹具也照此画）。
            .map(|t| t.session.is_none()).unwrap_or(false)
    }

    /// 打开地址栏。`prefill` 为空 = 打开即览全部候选（点工具栏那一下就该这样）。
    pub(in crate::ui) fn open_address_bar(&mut self, prefill: &str, anchor: Option<egui::Rect>) {
        // 所有入口的统一门：dispatch 的 Alt+D 与工具栏那一下都走这里，
        // 专注模式下 AddressState 连 open 位都不置（不只是「不画」）。
        if self.view.focus_mode {
            return;
        }
        self.address.state.open_with(prefill);
        self.address.anchor = anchor;
        self.address.problem = None;
        // 打开时只显示输入框；候选列表要用户点工具栏那颗 `▾` 才展开。
        self.address.candidates_open = false;
        self.ctx.data_mut(|d| d.insert_temp(egui::Id::new(ADDRESS_INPUT_ID), false));
        // 一次性请求焦点（替代旧的「每帧夺回」）：工具行画在终端之前，
        // 同帧里终端点一下会把焦点赢走；下一帧起地址输入框不再抢，方向键
        // 留在终端。Alt+D 这条没有点击的入口则在这里把焦点给到输入框。
        self.ctx.memory_mut(|m| m.request_focus(egui::Id::new(ADDRESS_INPUT_ID)));
        // 「最近使用」只在打开这一刻读盘：它每帧都要参与候选拼接，而帧循环里
        // 不许碰文件（见 `AddressBar::recent` 的注释）。
        self.address.recent = term_runtime::prefs::load()
            .map(|p| p.recent_targets)
            .unwrap_or_default();
    }

    /// 工具栏面包屑右端 `▾`：展开 / 收起候选列表。
    ///
    /// 浮层没开时顺手打开（带锚点），然后展开；输入框点击走的是另一条路，
    /// 永远只会聚焦 + 全选。
    pub(in crate::ui) fn toggle_address_candidates(&mut self, anchor: Option<egui::Rect>) {
        if self.view.focus_mode {
            return;
        }
        if !self.address.state.open {
            self.open_address_bar("", anchor);
        }
        self.address.candidates_open = !self.address.candidates_open;
    }

    /// 工具栏面包屑右端 `>`：与 Enter 共用落地路径。
    pub(in crate::ui) fn address_go(&mut self, anchor: Option<egui::Rect>) {
        if self.view.focus_mode {
            return;
        }
        if !self.address.state.open {
            self.open_address_bar("", anchor);
            return;
        }
        let list = self.current_candidates();
        let selected = if list.is_empty() {
            0
        } else {
            self.address.state.selected.min(list.len() - 1)
        };
        let lang = self.lang();
        self.commit_input(&list, selected, lang);
    }

    /// 这一帧的候选表（绘制与工具栏 `>` 共用一份口径）。
    fn current_candidates(&self) -> Vec<Candidate> {
        plan::candidates(
            &self.open_tab_rows(),
            &self.sessions,
            &self.address.recent,
            &self.address.state.input,
            plan::CANDIDATE_CAP,
        )
    }

    /// 关掉地址栏。输入**保留**（`AddressState::close` 的既定语义）：连错端口
    /// 之后重开，用户多半要继续改同一个地址。
    pub(in crate::ui) fn close_address_bar(&mut self) {
        self.address.state.close();
        self.address.anchor = None;
        self.address.problem = None;
    }

    /// 画地址栏浮层（含键盘解释、下拉、`▾` 菜单、错误行）。
    ///
    /// 默认关闭时一行都不画——五张整窗视觉基线因此完全不受影响。
    pub(in crate::ui) fn draw_address_bar(&mut self, ctx: &egui::Context) {
        // 调用点已有 `!focus` 门控；这里再兜一层，避免将来新调用点漏掉时
        // 专注模式里凭空冒出输入框。
        if self.view.focus_mode || !self.address.state.open {
            return;
        }
        // 危险操作的模态优先（见模块文档末段）：它挂着的时候地址栏整段不画，
        // 于是「Enter 该归谁」永远不会成为一个问题。
        if self.confirm.pending.is_some() || self.pending_paste.is_some() {
            return;
        }

        let lang = self.lang();
        let list = self.current_candidates();
        let total = list.len();

        // ── 键盘 ──────────────────────────────────────────────────────
        // 浮层里统一解释 ↑↓/Enter/Esc；终端区那条路有 `resp.has_focus()` 兜着，
        // 输入框拿着焦点时同一批键不会第二次发给 PTY（`terminal/pane.rs`）。
        let (up, down, enter, escape) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });

        if escape {
            self.close_address_bar();
            return;
        }
        // ↑↓ 在**夹紧后**的下标上移动：候选刚变少时旧下标可能越界，拿它去
        // `move_selection` 会得到「跳到末尾」这种莫名其妙的结果。
        let current = if total == 0 {
            0
        } else {
            self.address.state.selected.min(total - 1)
        };
        self.address.state.selected = if up && !down {
            move_selection(current, -1, total)
        } else if down && !up {
            move_selection(current, 1, total)
        } else {
            current
        };
        let selected = self.address.state.selected;
        // Enter 与 `>` 走同一个落地方法，不在两处各写一遍解析（那两份迟早会漂）。
        if enter && self.commit_input(&list, selected, lang) {
            return;
        }

        // ── 几何 ──────────────────────────────────────────────────────
        let width = self
            .address
            .anchor
            .map(|rect| rect.width().max(MIN_W))
            .unwrap_or(FALLBACK_W);
        // 锚点左下角；没有锚点就用中央区左上角（工具行被关掉时的兜底）。
        let pos = match self.address.anchor {
            Some(rect) => rect.left_bottom(),
            None => ctx.content_rect().left_top(),
        };
        let mut outcome = Outcome::default();
        draw_popup(
            ctx,
            lang,
            &mut self.address.problem,
            DrawInput {
                list: &list,
                selected,
                width,
                pos,
                candidates_open: self.address.candidates_open,
            },
            &mut outcome,
        );

        if let Some(index) = outcome.row {
            if let Some(candidate) = list.get(index).cloned() {
                self.activate_candidate(&candidate);
            }
        }
    }

    /// 工具栏第 4 颗 `○` 的历史菜单落地：三项各有真动作。
    pub(in crate::ui) fn apply_recent_pick(&mut self, pick: RecentPick) {
        match pick {
            RecentPick::ReopenClosed => {
                self.close_address_bar();
                self.reopen_closed();
            }
            RecentPick::Recent(index) => {
                // 最近地址是**数据**，不在这里造假候选：借 `plan::activation_for`
                // 的 Host 分支重新解析、落地，和下拉里那一行走同一条路。
                if let Some(text) = self.address.recent.get(index).cloned() {
                    let candidate = Candidate {
                        kind: AddressKind::Host,
                        label: text.clone(),
                        target: text,
                        hint: String::new(),
                        index: None,
                    };
                    self.close_address_bar();
                    self.activate_candidate(&candidate);
                }
            }
            RecentPick::ClearRecent => self.clear_recent_targets(),
        }
    }

    /// 输入框 Enter 与 `>` 按钮共用的落地路径。
    ///
    /// 返回 `true` = 已经完成一次落地（连接 / 切换标签），调用方应当结束本帧；
    /// 返回 `false` = 地址解析不了，报错已经写在 `problem` 上，浮层继续留着让人改。
    fn commit_input(&mut self, list: &[Candidate], selected: usize, lang: Lang) -> bool {
        match parse_target(&normalize_input(&self.address.state.input)) {
            Ok(target) => {
                self.quick_connect(&target);
                true
            }
            Err(problem) => {
                if let Some(candidate) = list.get(selected).cloned() {
                    self.activate_candidate(&candidate);
                    true
                } else {
                    self.address.problem = Some(plan::problem_text(lang, &problem));
                    false
                }
            }
        }
    }

    /// 已打开标签的（标题，目标串）。`Opened` 段只有投影层拿得到。
    fn open_tab_rows(&self) -> Vec<(String, String)> {
        self.tabs
            .iter()
            .map(|tab| {
                (
                    tab.config.name.clone(),
                    plan::config_target(&tab.config),
                )
            })
            .collect()
    }

    /// 一条候选被激活（回车或点击）。
    fn activate_candidate(&mut self, candidate: &Candidate) {
        match plan::activation_for(candidate) {
            Some(Activation::SwitchTab(index)) => {
                if index < self.tabs.len() {
                    self.set_active_slot(index);
                    self.close_address_bar();
                }
            }
            Some(Activation::ConnectSession(index)) => {
                self.selected_session = index;
                self.connect_selected_session();
                self.close_address_bar();
            }
            Some(Activation::QuickConnect(target)) => self.quick_connect(&target),
            // 过期的那一行（会话被删 / 手改过的 prefs 里有一条坏地址）：
            // 什么都不做。拿下标去索引才是真事故。
            None => {}
        }
    }

    /// 「输入即连接」：记住这次的目标、关掉浮层、起连接。
    fn quick_connect(&mut self, target: &Target) {
        // 先记 MRU 再关浮层：关掉之后输入框就读不到了，目标串得在这里定下来。
        self.push_recent_target(&render_target(target));
        self.close_address_bar();
        self.connect_target(target);
    }

    /// 目标 → 连接。**瞬时**：不进会话库、不 `save_sessions()`。
    fn connect_target(&mut self, target: &Target) {
        let mut config = plan::config_for(target, &plan::name_hint(target));
        config.group.clear(); // 瞬时连接不进会话库，没有分组层级可画
        if crate::ui::panels::sidebar::uses_builtin_ssh(&config) {
            // SSH：握手是异步的（十几秒），必须先起后台线程再等结果回来建标签。
            self.begin_builtin_ssh(config, None);
            return;
        }
        let index = self.tabs.len();
        let tab = make_tab(
            &self.pool,
            config,
            egui::Id::new(format!("tab_{index}")),
            &self.ctx,
        );
        let index = self.add_tab(tab);
        self.activate_new_tab(index);
    }

    /// 把目标串推进「最近使用」并落盘（`push_recent` 负责去重 + 裁剪）。
    fn push_recent_target(&mut self, rendered: &str) {
        push_recent(&mut self.address.recent, rendered, plan::RECENT_CAP);
        self.save_recent_prefs();
    }

    /// 清空「最近使用」并落盘。
    ///
    /// `pub(in crate::ui)`：菜单命令 `Terminal.ClearRecentUrls` 也从这里落地
    /// （经 `Effect::ClearRecentUrls`，见 `ui/effects.rs`）。地址栏右键的
    /// 「Clear Recent」是第一个调用方——两条入口共用一次清理，避免出现
    /// 「菜单清了缓存但盘上还在，重开又冒出来」的半截实现。
    pub(in crate::ui) fn clear_recent_targets(&mut self) {
        self.address.recent.clear();
        self.save_recent_prefs();
    }

    /// 「最近使用」落盘：load-modify-save。
    ///
    /// 整份重建会把语言与其余几十项设置一起清掉（`prefs` 字段只增不减，这个
    /// 坑 `confirm.rs::save_confirm_prefs` 里记过一次）。语言顺带写回当前值：
    /// 与那份实现同一个口径，谁落盘都带上当前语言。
    fn save_recent_prefs(&self) {
        let mut prefs = term_runtime::prefs::load().unwrap_or_default();
        prefs.language = self.view.lang.tag().to_string();
        prefs.recent_targets = self.address.recent.clone();
        term_runtime::prefs::save(&prefs);
    }
}

/// 画浮层本体要的全部输入。攒成一个结构是因为参数已经六个——散在签名里，
/// 调用处会变成一串没法读的位置参数。
struct DrawInput<'a> {
    list: &'a [Candidate],
    selected: usize,
    width: f32,
    pos: egui::Pos2,
    /// 候选列表是否展开（由工具栏那颗 `▾` 控制）。
    candidates_open: bool,
}

/// 浮层：按需展开的候选列表 + 错误行。
///
/// 输入框本体在工具行那一行里（`shell/tool_bar.rs`），这里只在它下方弹出候选。
/// 是个自由函数而不是 `TerminalWindow` 的方法：它只需要一个
/// `&mut AddressState`、一条待显示的报错与一份候选表，拿到整个窗口反而会
/// 诱使后来的人在这里顺手改领域状态（守住边界）。
///
/// `problem` 是 `&mut`：用户一改动输入就把上一帧的报错擦掉——「刚刚那句
/// 报错说的是我改之前那半截地址」，留着它只会误导。
fn draw_popup(
    ctx: &egui::Context,
    lang: Lang,
    problem: &mut Option<String>,
    input: DrawInput<'_>,
    out: &mut Outcome,
) {
    let DrawInput {
        list,
        selected,
        width,
        pos,
        candidates_open,
    } = input;
    if !candidates_open && problem.is_none() {
        return;
    }
    egui::Area::new(egui::Id::new("address_bar"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .pivot(egui::Align2::LEFT_TOP)
        // 与工具栏 / 浮动面板同一个坑：`Area` 默认淡入，而夹具把 `i.time` 钉在
        // 0，整块会停在淡入第一帧（看起来像没用设计令牌）。
        .fade_in(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(crate::theme::chrome(CHROME_SCALE.tab))
                .stroke(egui::Stroke::new(
                    1.0,
                    crate::theme::chrome(CHROME_SCALE.border),
                ))
                .show(ui, |ui| {
                    // `Area` 里的 `available_width` 是整屏宽，必须钉死。
                    ui.set_width(width);
                    // 输入框是工具行那一行本身；这里只画它下面的候选浮层。
                    if candidates_open {
                        draw_list(ui, lang, list, selected, out);
                    }
                    if let Some(text) = problem.as_deref() {
                        // 与 `overlays/goto.rs` / `panels/tools_sender_row.rs` 的
                        // 既有错误红同值（本仓没有 `CHROME_SCALE` 的警示色令牌）。
                        ui.colored_label(egui::Color32::from_rgb(0xE0, 0x60, 0x60), text);
                    }
                });
        });
}

/// 菜单里的一行。`enabled == false` 时画成 `Disabled`——**点了没反应的空转
/// 开关**是明确禁止的，宁可让它看起来就不能点。
fn menu_row(
    ui: &mut egui::Ui,
    text: &str,
    underline: Option<usize>,
    shortcut: &str,
    enabled: bool,
) -> bool {
    let look = RowLook {
        state: if enabled {
            MenuRowState::Enabled
        } else {
            MenuRowState::Disabled
        },
        check: CheckCell::None,
        indent: false,
        cells: 0,
    };
    draw_menu_row(ui, text, underline, shortcut, look, false).clicked()
}

/// 候选列表：最多 [`VISIBLE_ROWS`] 行，超出靠 `window_start` 围绕选中项滚动。
fn draw_list(
    ui: &mut egui::Ui,
    lang: Lang,
    list: &[Candidate],
    selected: usize,
    out: &mut Outcome,
) {
    if list.is_empty() {
        ui.label(t(lang, "No matches"));
        return;
    }
    let start = window_start(list.len(), Some(selected), VISIBLE_ROWS);
    for (index, candidate) in list.iter().enumerate().skip(start).take(VISIBLE_ROWS) {
        if rows::draw_candidate_row(ui, lang, candidate, index == selected).clicked() {
            out.row = Some(index);
        }
    }
}
