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

/// 右键菜单的一行：左侧标签、右侧快捷键，禁用项照原版灰掉。
///
/// 不往文案里拼快捷键字符串——那样快捷键会跟着标签一起左对齐，和原版那张
/// 右对齐的菜单对不上。按钮本体空文本、文字自己画，命中区仍是整行宽度。
fn menu_row(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let width = ui.available_width().clamp(120.0, 320.0);
    let resp = ui.add_enabled(
        enabled,
        egui::Button::new("").min_size(egui::vec2(width, 18.0)),
    );
    let rect = resp.rect;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let fg = if enabled { strong_text() } else { egui::Color32::from_gray(0x80) };
    let p = ui.painter();
    p.text(
        egui::pos2(rect.left() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font.clone(),
        fg,
    );
    if !shortcut.is_empty() {
        p.text(
            egui::pos2(rect.right() - 6.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            shortcut,
            font,
            egui::Color32::from_gray(0x99),
        );
    }
    resp.clicked()
}

fn strong_text() -> egui::Color32 {
    crate::theme::chrome(term_core::theme::CHROME_SCALE.text_strong)
}

impl TerminalWindow {
    /// 标签上的右键菜单。收集动作，循环画完再落地，避免借着 `self.tabs` 改它。
    pub(in crate::ui) fn draw_tab_context_menu(&mut self, resp: &egui::Response, index: usize, is_active: bool) {
        // 私有 `Work` 枚举已提升为 `term_app::tab::TabAction`。
        // 右键菜单收集的是**意图**，画完统一派发；落地由 `reduce` →
        // `Effect::Tab` → `ui/effects.rs::apply_tab_action` 完成，
        // 不再在闭包外直接改 `TerminalWindow` 的字段。
        let mut work: Vec<Action> = Vec::new();
        let mut rename_target: Option<usize> = None;
        // 文案在闭包外取好：闭包里还要借 `self.closed_sessions`，别把 `self`
        // 的另一份只读借用混进去（借用纪律）。
        let lang = self.lang();
        let tr = |en: &'static str| t(lang, en);
        // 顺序 / 分组按原版 WindTerm 的 17 组对齐；没有对应能力的行灰掉，不造假开关。
        let set_color = tr("Set Tab Color");
        let sync_input = tr("Sync Input");
        let rename_view = tr("Rename View");
        let duplicate = tr("Duplicate Session");
        let duplicate_ssh = tr("Duplicate SSH Channel");
        let copy_name = tr("Copy Session Name");
        let copy_url = tr("Copy Session URL");
        let reconnect = tr("Reconnect Session");
        let save = tr("Save Session");
        let split_h = tr("Split View Horizontally");
        let split_v = tr("Split View Vertically");
        let split_group = tr("Split To Group");
        let move_group = tr("Move To Group");
        let close_view = tr("Close View");
        let close_all = tr("Close All Views");
        let close_others = tr("Close All Views But Active");
        let close_right = tr("Close All Views To The Right");
        let reopen = tr("Reopen Closed View");
        let settings = tr("Session Settings");
        let default_color = tr("Default");
        let color_names: Vec<&'static str> = term_core::config::TAB_COLORS
            .iter()
            .skip(1)
            .map(|(name, ..)| tr(name))
            .collect();
        let closed = self.closed_sessions.last().cloned();
        let has_closed = !self.closed_sessions.is_empty();
        // 挂在标签 Response 上：右键才出现，标签栏不会多一个可见按钮。
        resp.context_menu(|ui| {
            // 1. Set Tab Color ▸ / Sync Input ▸ / Rename View
            ui.menu_button(set_color, |ui| {
                if menu_row(ui, default_color, "", true) {
                    work.push(Action::Tab(TabAction::Color { target: Some(index), slot: None }));
                    ui.close_menu();
                }
                for (i, (_, r, g, b)) in term_core::config::TAB_COLORS.iter().enumerate().skip(1) {
                    let color = egui::Color32::from_rgb(*r, *g, *b);
                    let name = color_names[i - 1];
                    let resp = ui.add(egui::Button::new(egui::RichText::new(name).color(color)));
                    if resp.clicked() {
                        work.push(Action::Tab(TabAction::Color {
                            target: Some(index),
                            slot: Some(i),
                        }));
                        ui.close_menu();
                    }
                }
            });
            ui.menu_button(sync_input, |ui| {
                // 同步输入通道尚未接线：只画灰掉的占位行，不给假开关。
                let _ = menu_row(ui, tr("None"), "", false);
            });
            if menu_row(ui, rename_view, "", true) {
                // 本地标签改名：打开既有会话属性对话框，不造新设置字段。
                rename_target = Some(index);
                work.push(rename_tab_action());
                ui.close_menu();
            }
            ui.separator();
            // 3. Duplicate Session / Duplicate SSH Channel（灰）
            if menu_row(ui, duplicate, "Ctrl+Shift+D", true) {
                work.push(Action::Tab(TabAction::Duplicate { target: Some(index) }));
                ui.close_menu();
            }
            let _ = menu_row(ui, duplicate_ssh, "", false);
            ui.separator();
            // 5. Copy Session Name / Copy Session Url
            if menu_row(ui, copy_name, "", true) {
                work.push(Action::Tab(TabAction::CopyName));
                ui.close_menu();
            }
            if menu_row(ui, copy_url, "", true) {
                work.push(Action::Tab(TabAction::CopyUrl));
                ui.close_menu();
            }
            ui.separator();
            // 7. Reconnect Session (Return) / Save Session (Meta+S)
            if menu_row(ui, reconnect, "Return", true) {
                work.push(Action::Shell(ShellAction::ReconnectSession));
                ui.close_menu();
            }
            if menu_row(ui, save, "Meta+S", true) {
                work.push(Action::Center(CenterAction::Open(CenterPage::Save)));
                ui.close_menu();
            }
            ui.separator();
            // 9. Split View Horizontally / Vertically
            if menu_row(ui, split_h, "Alt+W, Alt+H", true) {
                work.push(Action::Tab(TabAction::Split { horizontal: true }));
                ui.close_menu();
            }
            if menu_row(ui, split_v, "Alt+W, Alt+V", true) {
                work.push(Action::Tab(TabAction::Split { horizontal: false }));
                ui.close_menu();
            }
            ui.separator();
            // 11. Split To Group ▸ / Move To Group ▸（没有对应能力时灰掉）
            ui.menu_button(split_group, |ui| {
                let _ = menu_row(ui, tr("None"), "", false);
            });
            ui.menu_button(move_group, |ui| {
                let _ = menu_row(ui, tr("None"), "", false);
            });
            ui.separator();
            // 13. Close View / Close All Views / But Active / To The Right
            if menu_row(ui, close_view, "Meta+Shift+W", true) {
                work.push(Action::Tab(TabAction::Close { target: Some(index) }));
                ui.close_menu();
            }
            if menu_row(ui, close_all, "", true) {
                work.push(Action::Tab(TabAction::CloseAll));
                ui.close_menu();
            }
            if menu_row(ui, close_others, "", true) {
                work.push(Action::Tab(TabAction::CloseOthers { target: Some(index) }));
                ui.close_menu();
            }
            let _ = menu_row(ui, close_right, "", false);
            ui.separator();
            // 15. Reopen Closed View（最近一条会话名跟在后面）
            let reopen_label = match &closed {
                Some(name) => format!("{reopen} ({name})"),
                None => reopen.to_string(),
            };
            if menu_row(ui, &reopen_label, "Meta+Shift+T", has_closed) {
                work.push(Action::Tab(TabAction::Reopen));
                ui.close_menu();
            }
            ui.separator();
            // 17. Session Settings…
            if menu_row(ui, settings, "", true) {
                rename_target = Some(index);
                work.push(rename_tab_action());
                ui.close_menu();
            }
            let _ = is_active;
        });
        // 属性对话框读的是 `selected_session`，所以先把右键那条标签对应的
        // 会话选中；名字对不上时保留原选中项，绝不把别的会话改名。
        if let Some(i) = rename_target {
            let name = self.tabs.get(i).map(|t| t.config.name.clone());
            if let Some(name) = name {
                if let Some(idx) = self.sessions.iter().position(|s| s.name == name) {
                    self.selected_session = idx;
                }
            }
        }
        // 每一个 `Action` 都走 `reduce` → `Effect::Tab` → `apply_tab_action`。
        // 菜单这里一个字段都不写：改标签列表的只有投影层的落地方法。
        // `context_menu` 每帧都要注册（菜单开着时才画得出来），所以只有真的
        // 点了某项才落盘；否则每帧一次 `save_layout` 会把布局文件写爆。
        if !work.is_empty() {
            for action in work {
                self.dispatch_action(action);
            }
            self.save_layout();
        }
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
