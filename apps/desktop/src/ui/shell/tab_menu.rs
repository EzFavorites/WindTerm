//! ViewTab 右键菜单全套、12 色标签、Reopen Closed、会话树 12 行 tooltip。
//!
//! `closed_sessions` 之前是**预留但无读者的死字段**；这里把它接成
//! 「关掉的会话名」队列，右键菜单的 `Reopen Closed` 真的能按名字把会话开回来。
//! 颜色是投影层的控件状态（`tab_colors`，按标签下标），不是领域状态——
//! 与 `find_input` 同一类，不进 `ViewState`。

use crate::ui::*;
// Reopen 重建的是一个独立窗格（PaneId + group）。
use crate::ui::layout::PaneGroup;
use crate::ui::layout::mint_pane_identity;
// 标签右键的语义现在住在纯层，这里只发强类型 Action。
use term_app::shell::ShellAction;
use term_app::tab::TabAction;
use term_app::vocab::{CenterAction, CenterPage};
// 内置 SSH 是异步连接的，「连上之后落在哪儿」要跟着连接一起存着。
use crate::ui::dialogs::ssh_connect::PendingOpen;

/// 标签少了一条时，颜色表跟着挪一格。
///
/// `tab_colors` 与 `tabs` 用同一个下标（见模块文档「按标签下标」）。以前它只
/// 增不减：关掉中间那条标签后，后面每一条的颜色都**整体前移一格**——
/// 红的变成蓝的，看起来像「关一个标签把别人的颜色改了」。
///
/// 抽成不依赖 `TerminalWindow` 的自由函数，是为了能单测：这条规则只有三行，
/// 但错了以后症状离原因很远（颜色乱跳），值得钉住。
pub(in crate::ui) fn drop_color_at(colors: &mut Vec<Option<usize>>, index: usize) {
    if index < colors.len() {
        colors.remove(index);
    }
}

/// 官网 #117 的本地 Rename Tab：复用既有的会话属性对话框（改名就在那里），
/// 不新增命令 ID、不新增设置字段。右键先按标签名选中对应会话，再走这条动作，
/// 落地路径与菜单 `Session Settings…` / 侧边栏 `Properties` 完全相同。
pub(in crate::ui) fn rename_tab_action() -> Action {
    Action::Center(CenterAction::Open(CenterPage::SessionSettings))
}

/// 一行菜单的**投影层覆盖**：纯 `Item` 只说 label / id，标签右键还要带
/// 「右键的是哪一条」的下标、颜色 slot、色块、勾选态与自定义落地回调。
///
/// 不把它们塞进 `term_app::menu::Item`：纯层不认识窗口下标，也不认识带参数的
/// `Action`。与纯层同构并列，既有菜单栏一棵树都不带覆盖，行为逐字节不变。
pub(in crate::ui) type MenuRun = fn(&mut TerminalWindow, usize, usize);

#[derive(Default)]
pub(in crate::ui) struct RowOverride {
    /// 有值时点这一行派发这个强类型 `Action`，不走 `win.dispatch(id)`。
    pub action: Option<Action>,
    /// 已有 `Action` 表达不了的落地（加入同步通道 / 移到指定组）走这里。
    pub run: Option<MenuRun>,
    /// 回调的第三个参数（通道号 / 分组序号）。
    pub payload: usize,
    /// 强制灰化（`Item::Action` 本身没有「此刻不可用」这一态）。
    pub disabled: bool,
    /// 颜色名左侧的小色块。
    pub swatch: Option<egui::Color32>,
    /// 覆盖勾选框（Move To Group ▸ 的当前组）。
    pub check: Option<bool>,
}

/// 按 label 索引的一级覆盖表。同一级菜单里 label 唯一（标签右键那棵已核过）。
#[derive(Default)]
pub(in crate::ui) struct Overrides {
    rows: Vec<(&'static str, RowOverride)>,
    target_slot: Option<usize>,
}

impl Overrides {
    pub(in crate::ui) fn new() -> Self {
        Self::default()
    }

    /// `action = None` 表示不改派发路径，只改灰化。
    pub(in crate::ui) fn row(self, label: &'static str, action: Option<Action>, disabled: bool) -> Self {
        self.with(label, RowOverride { action, ..RowOverride::default() }) .with_disabled(label, disabled)
    }

    /// 用自定义回调落地一行；`payload` 原样交给回调。
    pub(in crate::ui) fn run(self, label: &'static str, run: MenuRun, payload: usize) -> Self {
        self.with(label, RowOverride { run: Some(run), payload, ..RowOverride::default() })
    }

    fn with(mut self, label: &'static str, row: RowOverride) -> Self {
        match self.rows.iter_mut().find(|(l, _)| *l == label) {
            Some((_, existing)) => *existing = row,
            None => self.rows.push((label, row)),
        }
        self
    }

    pub(in crate::ui) fn swatch(mut self, label: &'static str, color: egui::Color32) -> Self {
        if let Some((_, row)) = self.rows.iter_mut().find(|(l, _)| *l == label) { row.swatch = Some(color) }
        self
    }

    pub(in crate::ui) fn check(mut self, label: &'static str, on: bool) -> Self {
        if let Some((_, row)) = self.rows.iter_mut().find(|(l, _)| *l == label) { row.check = Some(on) }
        self
    }

    pub(in crate::ui) fn with_disabled(mut self, label: &'static str, disabled: bool) -> Self {
        if let Some((_, row)) = self.rows.iter_mut().find(|(l, _)| *l == label) { row.disabled = disabled }
        self
    }

    /// 右键目标的标签下标；未设时系统与菜单栏一样取活动标签。
    pub(in crate::ui) fn target(mut self, index: usize) -> Self {
        self.target_slot = Some(index);
        self
    }

    pub(in crate::ui) fn get(&self, label: &str) -> Option<&RowOverride> {
        self.rows.iter().find(|(l, _)| *l == label).map(|(_, r)| r)
    }

    pub(in crate::ui) fn target_slot(&self) -> Option<usize> {
        self.target_slot
    }
}

/// 从纯层菜单数据表按 label 取命令 ID。
///
/// `ui/` 不许硬编码命令 ID（verify.sh 4e），而 `draw_menu_items` 的树要带 id
/// 才能算列宽 / 快捷键；纯层两张表（`menus()` 与 `SHADOW_ENTRIES`）已是唯一
/// 出处，这里只是按显示文案反查，不新增任何 ID 字面量。
fn id_from_tree(items: &[Item], label: &'static str) -> Option<&'static str> {
    for item in items {
        match item {
            Item::Action { label: l, id } | Item::Check { label: l, id, .. } if *l == label => {
                return Some(*id)
            }
            Item::Submenu { items, .. } => {
                if let Some(id) = id_from_tree(items, label) {
                    return Some(id);
                }
            }
            _ => {}
        }
    }
    None
}

/// 右键菜单的 label → 纯层命令 ID。别名只换查表的 label，不造新 ID。
fn menu_id(label: &'static str) -> &'static str {
    let lookup = match label {
        "Set Tab Color" => "Tab Color",
        "Close All Views But Active" | "Close All Views To The Right" => "Close Others",
        "Reopen Closed View" => "Reopen Closed",
        "Rename View" => "Session Settings",
        other => other,
    };
    term_app::menu::menus()
        .iter()
        .find_map(|menu| id_from_tree(&menu.items, lookup))
        .or_else(|| {
            term_app::tab::SHADOW_ENTRIES
                .iter()
                .find(|entry| entry.label == lookup)
                .map(|entry| entry.id)
        })
        .unwrap_or_else(|| term_app::tab::SHADOW_ENTRIES[0].id)
}

/// Move To Group ▸ 的分组字母（PaneId 身份派生；超过 26 格的极端布局不列）。
const GROUP_LETTERS: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M",
    "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
];

/// 现存的分组字母 + 序号 + 右键那条标签所在的组是否为它。
fn tab_groups(win: &TerminalWindow, index: usize) -> Vec<(&'static str, usize, bool)> {
    let id = win.tabs.get(index).map(|t| t.identity).unwrap_or(0);
    let current = win.pane_of_session(id);
    win.layout
        .leaf_panes()
        .into_iter()
        .enumerate()
        .filter_map(|(i, pane)| {
            GROUP_LETTERS.get(i).map(|letter| (*letter, i, Some(pane) == current))
        })
        .collect()
}

/// 加入 / 离开同步输入通道。纯层 `sync_input` 已有 4 条通道的成员表，
/// 右键菜单直接写它；没接到 PTY 风扇出前也不会造假「已同步」的勾选。
fn sync_join(win: &mut TerminalWindow, index: usize, channel: usize) {
    let Some(id) = win.tabs.get(index).map(|t| t.identity) else { return };
    term_app::sync_input::join(&mut win.view, channel, id);
}

fn sync_leave_all(win: &mut TerminalWindow, index: usize, _: usize) {
    let Some(id) = win.tabs.get(index).map(|t| t.identity) else { return };
    term_app::sync_input::leave_all(&mut win.view, id);
}

/// Split To Group ▸ 的四个方位：左 / 上要把新组放到 first 而不是 second。
fn split_to_group(win: &mut TerminalWindow, _: usize, dir: usize) {
    let horizontal = dir < 2;
    win.split_view(horizontal, true);
    if dir == 0 || dir == 2 {
        if let Layout::Split { first, second, .. } = &mut win.layout {
            std::mem::swap(first, second);
        }
    }
}

/// Move To Group ▸：把右键那条标签从当前窗格移到序号对应的窗格。
fn move_to_group(win: &mut TerminalWindow, index: usize, ordinal: usize) {
    let Some(id) = win.tabs.get(index).map(|t| t.identity) else { return };
    let Some(from) = win.pane_of_session(id) else { return };
    let Some(to) = win.layout.leaf_panes().into_iter().nth(ordinal) else { return };
    if from == to {
        return;
    }
    let removed = match win.pane_groups.get_mut(&from) {
        Some(group) => {
            let before = group.order.len();
            group.order.retain(|member| *member != id);
            if group.active == id {
                group.active = group.order.first().copied().unwrap_or(0);
            }
            before != group.order.len()
        }
        None => false,
    };
    if !removed {
        return;
    }
    if win.pane_groups.get(&from).is_some_and(|g| g.order.is_empty()) {
        win.layout.close_leaf(from);
        win.pane_groups.remove(&from);
    }
    let group = win.pane_groups.entry(to).or_insert_with(|| PaneGroup {
        order: Vec::new(),
        active: id,
    });
    if !group.order.contains(&id) {
        group.order.push(id);
    }
    group.active = id;
    win.active = Some(id);
    win.ctx.request_repaint();
    win.pending_save_layout = true;
}

/// 原版 17 组的菜单树：**只用** `menu_items::Item`（Action / Check / Separator / Submenu）。
/// 四张原版子菜单逐项列出；没接线的行走覆盖表的灰化，不造假开关。
fn tab_menu_items(groups: &[(&'static str, usize, bool)]) -> Vec<Item> {
    let color_id = menu_id("Set Tab Color");
    let mut colors = vec![
        Item::Action { label: "Color…", id: color_id },
        Item::Separator,
    ];
    for (name, ..) in term_core::config::TAB_COLORS.iter().skip(1) {
        colors.push(Item::Action { label: name, id: color_id });
    }
    colors.push(Item::Separator);
    colors.push(Item::Action { label: "Empty", id: color_id });
    let sync_id = menu_id("Session Settings");
    let sync = ["Join Channel A", "Join Channel B", "Join Channel C", "Join Channel D"]
        .into_iter()
        .map(|label| Item::Action { label, id: sync_id })
        .chain(std::iter::once(Item::Separator))
        .chain(std::iter::once(Item::Action { label: "Leave All Channels", id: sync_id }))
        .collect();
    let split_id = menu_id("Session Settings");
    let split = ["Left Group", "Right Group", "Top Group", "Bottom Group"]
        .into_iter()
        .map(|label| Item::Action { label, id: split_id })
        .collect();
    let move_id = menu_id("Set Tab Color");
    let move_items = groups
        .iter()
        .map(|(letter, ..)| Item::Check {
            label: letter,
            id: move_id,
            checked: term_app::menu::CheckState::Fixed(false),
        })
        .collect();
    vec![
        // 1. Set Tab Color ▸（Color… / 12 色 / Empty）
        Item::Submenu { label: "Set Tab Color", items: colors },
        // 2. Sync Input ▸（4 条通道 + Leave All）
        Item::Submenu { label: "Sync Input", items: sync },
        // 3. Rename View
        Item::Action { label: "Rename View", id: menu_id("Session Settings") },
        Item::Separator,
        // 4/5. Duplicate Session / Duplicate SSH Channel（灰）
        Item::Action { label: "Duplicate Session", id: menu_id("Duplicate Session") },
        Item::Action { label: "Duplicate SSH Channel", id: menu_id("Duplicate Session") },
        Item::Separator,
        // 6/7. Copy Session Name / Copy Session Url（文案与纯层菜单表同一大小写）
        Item::Action { label: "Copy Session Name", id: menu_id("Copy Session Name") },
        Item::Action { label: "Copy Session Url", id: menu_id("Copy Session Url") },
        Item::Separator,
        // 8/9. Reconnect Session / Save Session
        Item::Action { label: "Reconnect Session", id: menu_id("Reconnect Session") },
        Item::Action { label: "Save Session", id: menu_id("Save Session") },
        Item::Separator,
        // 10/11. Split View Horizontally / Vertically
        Item::Action { label: "Split View Horizontally", id: menu_id("Split View Horizontally") },
        Item::Action { label: "Split View Vertically", id: menu_id("Split View Vertically") },
        Item::Separator,
        // 12/13. Split To Group ▸ / Move To Group ▸
        Item::Submenu { label: "Split To Group", items: split },
        Item::Submenu { label: "Move To Group", items: move_items },
        Item::Separator,
        // 14~17. Close View / All / But Active / To The Right（最后一条灰）
        Item::Action { label: "Close View", id: menu_id("Close View") },
        Item::Action { label: "Close All Views", id: menu_id("Close All Views") },
        Item::Action { label: "Close All Views But Active", id: menu_id("Close All Views But Active") },
        Item::Action { label: "Close All Views To The Right", id: menu_id("Close All Views But Active") },
        Item::Separator,
        Item::Action { label: "Reopen Closed View", id: menu_id("Reopen Closed View") },
        Item::Separator,
        Item::Action { label: "Session Settings", id: menu_id("Session Settings") },
    ]
}

/// 右键专属的覆盖表：目标下标 / 颜色 slot 与色块 / 通道与分组回调 /
/// 当前组勾选 / 没能力行的灰化。纯 `Item` 树一个字段都不改。
fn tab_menu_overrides(
    index: usize,
    has_closed: bool,
    groups: &[(&'static str, usize, bool)],
) -> Overrides {
    let color = |slot| Some(Action::Tab(TabAction::Color { target: Some(index), slot }));
    let mut over = Overrides::new().target(index).row("Color…", None, true);
    for (i, (name, r, g, b)) in term_core::config::TAB_COLORS.iter().enumerate().skip(1) {
        over = over
            .row(name, color(Some(i)), false)
            .swatch(name, egui::Color32::from_rgb(*r, *g, *b));
    }
    over = over
        .row("Empty", color(None), false)
        .row("Rename View", Some(rename_tab_action()), false)
        .row("Session Settings", Some(rename_tab_action()), false)
        .row("Duplicate Session", Some(Action::Tab(TabAction::Duplicate { target: Some(index) })), false)
        .row("Duplicate SSH Channel", None, true)
        .row("Reconnect Session", Some(Action::Shell(ShellAction::ReconnectSession)), false)
        .row("Close View", Some(Action::Tab(TabAction::Close { target: Some(index) })), false)
        .row("Close All Views", Some(Action::Tab(TabAction::CloseAll)), false)
        .row("Close All Views But Active", Some(Action::Tab(TabAction::CloseOthers { target: Some(index) })), false)
        .row("Close All Views To The Right", None, true)
        .row("Reopen Closed View", Some(Action::Tab(TabAction::Reopen)), !has_closed);
    for (n, label) in ["Join Channel A", "Join Channel B", "Join Channel C", "Join Channel D"]
        .into_iter()
        .enumerate()
    {
        over = over.run(label, sync_join, n);
    }
    over = over
        .run("Leave All Channels", sync_leave_all, 0)
        .run("Left Group", split_to_group, 0)
        .run("Right Group", split_to_group, 1)
        .run("Top Group", split_to_group, 2)
        .run("Bottom Group", split_to_group, 3);
    for (letter, ordinal, checked) in groups {
        over = over.run(letter, move_to_group, *ordinal).check(letter, *checked);
    }
    over
}

impl TerminalWindow {
    /// 标签上的右键菜单。
    ///
    /// 菜单本体**完全**交给系统统一的 `menu_items::draw_menu_items_with`：
    /// 助记下划线、快捷键右对齐、分隔线、灰化、子菜单展开都由那一个组件负责。
    /// 这里只提供纯 `Item` 树与一张覆盖表（目标下标 / 颜色 slot / 灰行），
    /// 不再自己用 `painter.text` 画标签和快捷键——那正是文字与快捷键叠一行的根因。
    /// 仍挂在标签 `resp.context_menu` 上；分屏标签走同一条路径（见 pane_chrome）。
    pub(in crate::ui) fn draw_tab_context_menu(
        &mut self,
        resp: &egui::Response,
        index: usize,
        _is_active: bool,
    ) {
        let groups = tab_groups(self, index);
        let items = tab_menu_items(&groups);
        let over = tab_menu_overrides(index, !self.closed_sessions.is_empty(), &groups);
        resp.context_menu(|ui| {
            // Rename View / Session Settings 走既有属性对话框，对话框读的是
            // `selected_session`。菜单打开时先按右键那条标签选中对应会话，
            // 名字对不上时保留原选中项，绝不把别的会话改名。
            if let Some(name) = self.tabs.get(index).map(|t| t.config.name.clone()) {
                if let Some(slot) = self.sessions.iter().position(|s| s.name == name) {
                    self.selected_session = slot;
                }
            }
            super::menu_items::draw_menu_items_with(self, ui, &items, &over);
        });
    }

    /// 记进「最近关闭」再关。`close_tab` 是标签栏 × 与菜单共用的那条路径。
    ///
    /// 2026-11-08：先经关闭确认弹窗（标签 × / 菜单 Close 都从这走）；
    /// Yes 之后落到 `confirm_close_tab`（无拦截版）。
    /// 2026-11-10：判据收进 `confirm::should_confirm_close`——三处关闭共用一份，
    /// 「只剩一条标签仍要问」这条写在那个函数里，不在这里各写一遍。
    pub(in crate::ui) fn close_tab_with_history(&mut self, index: usize) {
        if crate::ui::dialogs::confirm::should_confirm_close(
            self.tabs.len(),
            self.confirm.suppress_session,
            self.confirm.multi_tabs,
        ) {
            let Some(kind) = crate::ui::dialogs::confirm::tab_at(&self.tabs, index) else {
                return;
            };
            self.confirm.pending = Some(kind);
            self.confirm.check = false;
            return;
        }
        self.confirm_close_tab(index);
    }

    /// 按名字从会话库里重新查配置——不恢复进程态（05 §2.2）。
    pub(in crate::ui) fn reopen_closed(&mut self) {
        let Some(name) = self.closed_sessions.pop() else { return };
        let Some(cfg) = self.sessions.iter().find(|s| s.name == name).cloned() else {
            return;
        };
        if let Some(i) = self.tabs.iter().position(|t| t.config.name == name) {
            self.set_active_slot(i);
            return;
        }
        // 内置 SSH 要握手，tab 只能连上之后才存在，所以布局（单窗格）
        // 也交给落地那一刻做——在这里先改了布局，失败时会留下一棵指向
        // 不存在标签的树。
        if panels::sidebar::uses_builtin_ssh(&cfg) {
            self.begin_builtin_ssh_with(cfg, None, PendingOpen::AppendSingle);
            return;
        }
        let idx = self.tabs.len();
        let tab = make_tab(
            &self.pool,
            cfg,
            egui::Id::new(format!("tab_reopen_{idx}")),
            &self.ctx,
        );
        let idx = self.add_tab(tab);
        self.set_active_slot(idx);
        // Reopen 是独立视图——清掉旧窗格，只留这一片新窗格。
        self.pane_groups.clear();
        let new_id = self.tabs[idx].identity;
        let pane = mint_pane_identity();
        self.pane_groups
            .insert(pane, PaneGroup { order: vec![new_id], active: new_id });
        self.layout = Layout::single(pane);
    }

    /// 落地方法从 `ui/effects.rs::apply_tab_action` 调用，
    /// 所以可见性要覆盖整个 `ui` 模块，而不只是本文件。
    pub(in crate::ui) fn duplicate_tab(&mut self, index: usize) {
        let Some(cfg) = self.tabs.get(index).map(|t| t.config.clone()) else { return };
        let mut copy = cfg;
        copy.name = format!("{} (copy)", copy.name);
        self.sessions.push(copy.clone());
        // 内置 SSH 的副本同样走异步连接。以前这里直接 `make_tab`，
        // 拿到的是一个「(disconnected)」空标签——点了有反应，但什么也没连上。
        if panels::sidebar::uses_builtin_ssh(&copy) {
            self.begin_builtin_ssh_with(copy, None, PendingOpen::Append);
            self.save_sessions();
            return;
        }
        let idx = self.tabs.len();
        let tab = make_tab(
            &self.pool,
            copy,
            egui::Id::new(format!("tab_dup_{idx}")),
            &self.ctx,
        );
        let idx = self.add_tab(tab);
        // 复制出来的是**新标签**，同样受 `prefs.focus_new_tab` 管。
        self.activate_new_tab(idx);
        self.save_sessions();
    }

    pub(in crate::ui) fn set_tab_color(&mut self, index: usize, color: Option<usize>) {
        if self.tab_colors.len() <= index {
            self.tab_colors.resize(index + 1, None);
        }
        self.tab_colors[index] = color;
    }

    /// 标签标题的颜色（Default 返回 None，由 egui 用默认文本色）。
    pub(in crate::ui) fn tab_color(&self, index: usize) -> Option<egui::Color32> {
        let i = self.tab_colors.get(index).copied().flatten()?;
        let (_, r, g, b) = term_core::config::TAB_COLORS.get(i).copied()?;
        Some(egui::Color32::from_rgb(r, g, b))
    }

    /// 会话树 12 行 tooltip（13 §2.2）。数据来自 `SessionConfig::tooltip_rows`，
    /// 空值保留空白行，表格形状不随会话变。
    pub(in crate::ui) fn session_tooltip(&self, ui: &mut egui::Ui, config: &SessionConfig) {
        ui.set_min_width(240.0);
        egui::Grid::new("session_tooltip_grid").num_columns(2).show(ui, |ui| {
            for (key, value) in config.tooltip_rows() {
                ui.colored_label(egui::Color32::from_gray(150), key);
                ui.label(value);
                ui.end_row();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_tab_reuses_the_existing_properties_dialog_path() {
        assert_eq!(
            rename_tab_action(),
            Action::Center(CenterAction::Open(CenterPage::SessionSettings))
        );
        // 落地仍是既有的 Effect：打开当前选中会话的属性对话框（改名在其中）。
        assert_eq!(
            term_app::action::reduce(
                &mut term_app::state::ViewState::default(),
                rename_tab_action(),
                None
            ),
            vec![term_app::effect::Effect::OpenActiveSessionSettings]
        );
        // 原版右键菜单新增的两条也走既有强类型 Effect，落地口径不变。
        assert_eq!(
            term_app::action::reduce(
                &mut term_app::state::ViewState::default(),
                Action::Shell(ShellAction::ReconnectSession),
                None
            ),
            vec![term_app::effect::Effect::Reconnect]
        );
        assert_eq!(
            term_app::action::reduce(
                &mut term_app::state::ViewState::default(),
                Action::Tab(TabAction::CloseOthers { target: Some(2) }),
                None
            ),
            vec![term_app::effect::Effect::Tab(TabAction::CloseOthers {
                target: Some(2)
            })],
            "Close All Views But Active 只带目标下标，由投影层落地"
        );
    }

    #[test]
    fn twelve_tab_colors_include_a_default() {
        // 第 0 项是「不着色」(Default)，其后 12 项取自 DESIGN_TOKENS.tab_colors 的
        // 实测色（Dark Cyan … Teal），共 13 项。
        assert_eq!(term_core::config::TAB_COLORS.len(), 13);
        assert_eq!(term_core::config::TAB_COLORS[0].0, "Default");
        // 末项必须是实测的第 12 色 Teal（0x8CB4C8）。
        assert_eq!(term_core::config::TAB_COLORS[12].0, "Teal");
        assert_eq!(term_core::config::TAB_COLORS[12].1, 0x8C);
        assert_eq!(term_core::config::TAB_COLORS[12].2, 0xB4);
        assert_eq!(term_core::config::TAB_COLORS[12].3, 0xC8);
    }

    #[test]
    fn tooltip_is_always_twelve_rows() {
        let cfg = SessionConfig::new(Protocol::Ssh);
        assert_eq!(cfg.tooltip_rows().len(), 12);
    }

    #[test]
    fn closing_a_middle_tab_shifts_the_colors_with_the_tabs() {
        // 三条标签，颜色分别是 红 / 蓝 / 绿。关掉中间的蓝，剩下两条必须还是
        // 红 绿——而不是「红 蓝」（整条前移一格，位置对不上名字）。
        let mut colors = vec![Some(1), Some(2), Some(3)];
        drop_color_at(&mut colors, 1);
        assert_eq!(colors, vec![Some(1), Some(3)]);
    }

    #[test]
    fn dropping_a_color_beyond_the_table_is_a_no_op() {
        // 关掉一条从来没上过色的标签（颜色表比标签表短）不该 panic，
        // 也不该把别人的颜色挤掉。
        let mut colors = vec![Some(1)];
        drop_color_at(&mut colors, 7);
        assert_eq!(colors, vec![Some(1)]);
        let mut empty: Vec<Option<usize>> = Vec::new();
        drop_color_at(&mut empty, 0);
        assert!(empty.is_empty());
    }
}
