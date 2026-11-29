//! New Session 正文的 egui ID 冲突回归。
//!
//! 左右两栏各由一个没有 id_salt 的子 Ui（`allocate_ui_with_layout`）画出，
//! ScrollArea 的默认 id 是 `ui.id().with("scroll_area")`，所以两栏曾经拿到
//! 同一个 id：debug 构建会画「First / Second use of ScrollArea ID …」红字，
//! 并让两栏共用滚动状态。这里跑一帧真实正文，直接从形状里查红字。

use super::*;

fn all_texts(out: &egui::FullOutput) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &out.shapes {
        walk(&clipped.shape, &mut found);
    }
    found
}

#[test]
fn new_session_body_has_no_scroll_area_id_clash() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());
    let kind = SessionDialogKind::New { group: None };
    win.session_dialog = kind.clone();

    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 760.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                win.draw_new_session_body(ui, &kind);
            });
        },
    );

    let clashes: Vec<String> = all_texts(&out)
        .into_iter()
        .filter(|t| t.contains("ScrollArea ID"))
        .collect();
    assert!(
        clashes.is_empty(),
        "New Session 正文出现 ScrollArea ID 冲突红字：{clashes:?}"
    );
}
