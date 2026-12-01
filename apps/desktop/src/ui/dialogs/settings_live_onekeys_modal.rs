//! 新建方案模态框（参考图 `07-dialogs/onekeys-new-dialog.png`）。
//! 独立成文件只为保住 `settings_live_onekeys.rs` 的代码行上限。

use super::dialog_chrome::{framed_button, place, rgb};
use super::settings_live_onekeys::{OneKeysEdit, DIALOG_H, DIALOG_W};
use crate::ui::*;
use term_core::onekey::OneKey;

/// 新建方案模态框（参考图 `07-dialogs/onekeys-new-dialog.png`）：遮罩 + 居中
/// 小窗 + 「Enter a name for the new OneKey.」+ Name 输入框（蓝色聚焦框）+
/// Cancel / Create。几何是原图物理像素 ÷2。
pub(in crate::ui) fn new_scheme_dialog(ui: &mut egui::Ui, origin: egui::Pos2, edit: &mut OneKeysEdit) {
    let dialog = egui::Rect::from_min_size(origin, egui::vec2(DIALOG_W, DIALOG_H));
    ui.painter().rect_filled(
        dialog,
        egui::Rounding::ZERO,
        egui::Color32::from_black_alpha(128),
    );
    ui.allocate_rect(dialog, egui::Sense::click());

    let r = egui::Rect::from_center_size(dialog.center(), egui::vec2(448.0, 98.5));
    let p = ui.painter_at(r);
    p.rect_filled(r, egui::Rounding::same(4.0), rgb(0x1C1C1C));
    p.rect_stroke(
        r,
        egui::Rounding::same(4.0),
        egui::Stroke::new(0.8, rgb(0x333333)),
    );
    let font = egui::TextStyle::Button.resolve(ui.style());
    p.text(
        r.min + egui::vec2(12.0, 10.0),
        egui::Align2::LEFT_TOP,
        "Enter a name for the new OneKey.",
        font.clone(),
        rgb(0xBBBBBB),
    );
    p.text(
        r.min + egui::vec2(12.0, 41.0),
        egui::Align2::LEFT_TOP,
        "Name:",
        font.clone(),
        rgb(0xBBBBBB),
    );
    let fr = egui::Rect::from_min_size(
        r.min + egui::vec2(53.0, 34.0),
        egui::vec2(383.5, 23.5),
    );
    p.rect_filled(fr, egui::Rounding::ZERO, rgb(0x1C1C1C));
    p.rect_stroke(fr, egui::Rounding::ZERO, egui::Stroke::new(1.0, rgb(0x007CD2)));
    let mut create = false;
    let mut cancel = false;
    let mut buf = std::mem::take(&mut edit.new_scheme_buf);
    place(ui, fr.shrink2(egui::vec2(4.0, 2.0)), |ui| {
        ui.add(
            egui::TextEdit::singleline(&mut buf)
                .font(font.clone())
                .frame(false)
                .desired_width(f32::INFINITY),
        );
    });
    place(
        ui,
        egui::Rect::from_min_size(
            r.min + egui::vec2(340.0, 66.0),
            egui::vec2(48.0, 22.0),
        ),
        |ui| {
            if framed_button(ui, "Cancel", true, false).clicked() {
                cancel = true;
            }
        },
    );
    place(
        ui,
        egui::Rect::from_min_size(
            r.min + egui::vec2(392.0, 66.0),
            egui::vec2(44.0, 22.0),
        ),
        |ui| {
            let enabled = !buf.trim().is_empty();
            if framed_button(ui, "Create", enabled, false).clicked() {
                create = true;
            }
        },
    );
    edit.new_scheme_buf = buf;
    if cancel {
        edit.new_scheme_modal = false;
    }
    if create {
        let name = edit.new_scheme_buf.trim().to_string();
        if !name.is_empty() {
            if let Some(draft) = edit.draft.as_mut() {
                if !draft.iter().any(|k| k.name == name) {
                    draft.push(OneKey {
                        name,
                        ..OneKey::default()
                    });
                    edit.selected = Some(draft.len() - 1);
                }
            }
        }
        edit.new_scheme_modal = false;
    }
}

/// 页脚铜锁（锁态）的解锁模态框：半透明遮罩 + 居中深色小窗，样式与
/// [`new_scheme_dialog`] 一致（圆角 4pt、深灰描边、蓝色聚焦输入框、Cancel/主按钮）。
///
/// **只操作 OneKeys 保险库**：密码交给 `submit_vault_form(false)`（只读解锁，不写盘），
/// 既不派 `LockAction::Lock` 也不碰 `view.lock`——后者会弹全屏遮罩把整个应用锁上。
pub(in crate::ui) fn unlock_dialog(
    ui: &mut egui::Ui,
    origin: egui::Pos2,
    win: &mut TerminalWindow,
    edit: &mut OneKeysEdit,
) {
    let dialog = egui::Rect::from_min_size(origin, egui::vec2(DIALOG_W, DIALOG_H));
    ui.painter().rect_filled(
        dialog,
        egui::Rounding::ZERO,
        egui::Color32::from_black_alpha(128),
    );
    ui.allocate_rect(dialog, egui::Sense::click());

    // 错误行只在失败时出现：窗口长高一截把红字收进框内，别把诊断甩到窗外。
    let error = win.vault_form.error.clone();
    let h = 98.5 + if error.is_some() { 20.0 } else { 0.0 };
    let r = egui::Rect::from_center_size(dialog.center(), egui::vec2(448.0, h));
    let p = ui.painter_at(r);
    p.rect_filled(r, egui::Rounding::same(4.0), rgb(0x1C1C1C));
    p.rect_stroke(r, egui::Rounding::same(4.0), egui::Stroke::new(0.8, rgb(0x333333)));
    let font = egui::TextStyle::Button.resolve(ui.style());
    p.text(
        r.min + egui::vec2(12.0, 10.0),
        egui::Align2::LEFT_TOP,
        "Unlock to make changes.",
        font.clone(),
        rgb(0xBBBBBB),
    );
    p.text(
        r.min + egui::vec2(12.0, 41.0),
        egui::Align2::LEFT_TOP,
        "Master password:",
        font.clone(),
        rgb(0xBBBBBB),
    );
    // 密码框与 new_scheme_dialog 的 Name 框同款：蓝描边 + 深色底，只是多 .password(true)。
    let fr = egui::Rect::from_min_size(r.min + egui::vec2(132.0, 34.0), egui::vec2(304.5, 23.5));
    p.rect_filled(fr, egui::Rounding::ZERO, rgb(0x1C1C1C));
    p.rect_stroke(fr, egui::Rounding::ZERO, egui::Stroke::new(1.0, rgb(0x007CD2)));
    if let Some(err) = &error {
        p.text(
            r.min + egui::vec2(12.0, 64.0),
            egui::Align2::LEFT_TOP,
            err,
            font.clone(),
            egui::Color32::LIGHT_RED,
        );
    }

    let mut buf = std::mem::take(&mut edit.unlock_buf);
    let mut unlock = false;
    let mut cancel = false;
    let resp = place(ui, fr.shrink2(egui::vec2(4.0, 2.0)), |ui| {
        ui.add(
            egui::TextEdit::singleline(&mut buf)
                .font(font.clone())
                .password(true)
                .frame(false)
                .desired_width(f32::INFINITY),
        )
    });
    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        unlock = true;
    }

    // 按钮贴底：错误行出现时随窗口下移，不挤在密码框上。
    let by = r.max.y - 32.5;
    place(
        ui,
        egui::Rect::from_min_size(egui::pos2(r.min.x + 340.0, by), egui::vec2(48.0, 22.0)),
        |ui| {
            if framed_button(ui, "Cancel", true, false).clicked() {
                cancel = true;
            }
        },
    );
    place(
        ui,
        egui::Rect::from_min_size(egui::pos2(r.min.x + 392.0, by), egui::vec2(44.0, 22.0)),
        |ui| {
            if framed_button(ui, "Unlock", !buf.trim().is_empty(), false).clicked() {
                unlock = true;
            }
        },
    );
    edit.unlock_buf = buf;

    if cancel {
        // 保持保险库锁定，不弹屏幕锁；连错误一起清，下次打开是干净的一框。
        edit.unlock_modal = false;
        edit.unlock_buf.clear();
        win.vault_form.error = None;
        return;
    }
    if unlock && !edit.unlock_buf.trim().is_empty() {
        win.vault_form.password = std::mem::take(&mut edit.unlock_buf);
        win.submit_vault_form(false);
        // 提交路径只在成功时清 vault_form.password；这里无条件清掉内存里的明文。
        win.vault_form.password.clear();
        if win.vault_unlocked() {
            // 成功：草稿凭据等现有状态都不动，只关模态框。
            edit.unlock_modal = false;
            win.vault_form.error = None;
        }
        // 失败：模态不关，`vault_form.error` 下一帧显示在框内；缓冲已清空可直接重输。
    }
}
