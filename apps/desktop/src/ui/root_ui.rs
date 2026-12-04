//! 从 `Context` 造一个「根 `Ui`」的兜底入口。
//!
//! 0.32 起面板（`Panel` / `CentralPanel`）只挂 `Ui`，而 `eframe::App::ui` 会把
//! 根 `Ui` 交进来——正常路径不需要本文件。但仓里有一类函数**只拿得到
//! `Context`**（立即视口回调的 fixture 分支、锁屏覆盖层），它们在 0.29 里直接
//! `CentralPanel::show(ctx, ..)`。
//!
//! 与其把整条调用链都改成 `&mut Ui`（那些函数的其余部分确实只需要 `Context`：
//! 读输入、发视口命令、画 `Area`），不如在这里按 `CentralPanel` 的内部做法
//! 手工建一层根 `Ui`：`max_rect` 取 `content_rect()`、层取 `Background`。
//!
//! 这是**兜底**，不是首选：新代码若有根 `Ui`，一律直接往下传。

use eframe::egui;

/// 在 `Background` 层、覆盖整块内容区的根 `Ui` 上执行 `f`。
///
/// `id_salt` 用来区分同时存在的多个兜底根（同一个 pass 里两次调用不能撞 id）。
pub(in crate::ui) fn with_root_ui<R>(
    ctx: &egui::Context,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    f: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let mut ui = root_ui(ctx, id_salt);
    f(&mut ui)
}

/// 造一个覆盖整块内容区、位于 `Background` 层的根 `Ui`。
///
/// 给「手里只有 `Context`，但要用 `CentralPanel::show(ui, ..)`」的位置用：
/// 拿一次、当参数传下去，比把整条调用链改成 `&mut Ui` 便宜。
pub(in crate::ui) fn root_ui(
    ctx: &egui::Context,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
) -> egui::Ui {
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new(&id_salt));
    egui::Ui::new(
        ctx.clone(),
        egui::Id::new(("root_ui", &id_salt)),
        egui::UiBuilder::new()
            .max_rect(ctx.content_rect())
            .layer_id(layer),
    )
}
