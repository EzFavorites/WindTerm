//! egui 0.35 菜单 API 的薄兼容层。
//!
//! 0.31 之前，菜单按钮是自由函数 `crate::ui::menu_compat::menu_custom_button(ui, button, 内容)`，
//! 返回 `InnerResponse<R>`；0.35 换成了构建器
//! `egui::menu::MenuButton::from_button(button).ui(ui, 内容)`，返回
//! `(Response, Option<InnerResponse<R>>)`。
//!
//! 本仓有 7 处调用点，且都只读 `.response`（按钮矩形 / 焦点 / id 用来画边框与
//! hover 底）。与其把 7 处全改成解构元组、再逐个核对「弹层没展开时 inner 为
//! `None`」，不如在这里补齐形状差异：调用点保持原样，弹层是否真的展开仍可从
//! `inner` 读到。
//!
//! 为什么不是「用 `Response` 直接顶替」：`menu_custom_button` 的返回值在
//! `menu_items.rs` 的夹具里还读 `inner.inner`（菜单体的返回值），丢掉它就是丢
//! 语义。这里保留 `Option<InnerResponse<R>>`，只是把「元组」换成具名字段。
//!
//! 菜单栏同理：`crate::ui::menu_compat::menu_bar(ui, f)` → `egui::MenuBar::new().ui(ui, f)`，
//! 返回类型不变，直接转发。

use eframe::egui;

/// `menu_custom_button` 的返回值：按钮自己的 `Response` + 弹层（未展开时为 `None`）。
pub(in crate::ui) struct MenuButtonOut<R> {
    pub response: egui::Response,
    pub inner: Option<egui::InnerResponse<R>>,
}

/// 用一个自定义按钮开合一个菜单弹层。
///
/// 与旧 `egui::menu::menu_custom_button` 同名同参，调用点无需改动。
pub(in crate::ui) fn menu_custom_button<R>(
    ui: &mut egui::Ui,
    button: egui::Button<'_>,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> MenuButtonOut<R> {
    let (response, inner) = egui::menu::MenuButton::from_button(button).ui(ui, content);
    MenuButtonOut { response, inner }
}

/// 菜单栏（水平一排菜单按钮）。
pub(in crate::ui) fn menu_bar<R>(
    ui: &mut egui::Ui,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    egui::MenuBar::new().ui(ui, content)
}
