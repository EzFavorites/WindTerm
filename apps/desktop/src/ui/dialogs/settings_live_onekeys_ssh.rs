//! OneKeys 对话框的 `SSH` 页（从 `settings_live_onekeys` 拆出，满足单文件上限）。
//!
//! 右栏各元素的 y 均为视觉基线（1408×1314 @2×）物理像素 ÷2 的实测值，
//! 相对右栏内容原点；绘制走 `place` 绝对定位，不用 flow。

use super::dialog_chrome::{
    fill_field, labeled_field, place, plain_glyph_button, rgb, table_frame, FIELD_HH, TABLE_FOOT_H,
};
use super::settings_live_onekeys::{OneKeysEdit, FIELD_W};
use crate::ui::*;
use term_core::onekey::{ChallengeHint, OneKey, SYSTEM_NAMES};

// ── 右栏各元素的相对 y（相对主体顶，实测） ──
const Y_USER_LABEL: f32 = 2.0;
const Y_USER_FIELD: f32 = 21.0;
const Y_PASS_LABEL: f32 = 54.0;
const Y_PASS_FIELD: f32 = 73.0;
const Y_KEY_LABEL: f32 = 105.0;
const Y_KEY_TABLE: f32 = 125.0;
// 参考图 `07-dialogs/onekeys-*.png` 实测（相对主体顶）：两表各高 203，
// 表2 顶 357、底 560——与右栏总高 560 对齐。
const Y_KEY_TABLE_H: f32 = 203.0;
const Y_KI_LABEL: f32 = 337.0;
const Y_KI_TABLE: f32 = 357.0;
const Y_KI_TABLE_H: f32 = 203.0;

/// OneKeys 的密码显示开关。参考图 `07-dialogs/onekeys-*.png` 关态是实心
/// #444444 胶囊 + 白滑块、**没有**亮描边；共享 `dialog_chrome::toggle` 给
/// Triggers 用的 #3A3A3A + #4A4A4A 描边版本在这里会显得厚一圈，故本地化。
fn onekeys_toggle(ui: &mut egui::Ui, size: egui::Vec2, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let p = ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(rect);
    let r = size.y / 2.0;
    p.rect_filled(rect, egui::CornerRadius::same(r as u8), rgb(if *on { 0x003E69 } else { 0x444444 }));
    let knob = size.y - 4.0;
    let cx = if *on {
        rect.right() - 2.0 - knob / 2.0
    } else {
        rect.left() + 2.0 + knob / 2.0
    };
    p.circle_filled(egui::pos2(cx, rect.center().y), knob / 2.0, rgb(0xFFFFFF));
    resp
}

/// 表格右下角那枚 `Modify`：纯文字 + 下划线，点击切到编辑态。
fn modify_link(ui: &mut egui::Ui, rect: egui::Rect, label: &str, enabled: bool) -> bool {
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    // 参考图：无选中/无条目时 Modify 是禁用灰 #555555，有选中才是 #BBBBBB。
    let c = rgb(if enabled { 0xBBBBBB } else { 0x555555 });
    let mut job = egui::text::LayoutJob::default();
    job.append(
        label,
        0.0,
        egui::TextFormat {
            underline: egui::Stroke::new(1.0, c),
            ..egui::TextFormat::simple(egui::TextStyle::Button.resolve(ui.style()), c)
        },
    );
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(
        egui::pos2(rect.right() - galley.size().x, rect.center().y - galley.size().y / 2.0),
        galley,
        c,
    );
    resp.clicked()
}

/// Password 行输入框右端的眼睛：两段弧 + 瞳孔 + 左下→右上斜杠（隐藏态）。
///
/// 视觉基线是一枚 13.5×11pt 的线描图标，不是圆点/胶囊；斜杠只在隐藏态出现。
/// 全部走几何绘制，不依赖 emoji 字体（跨平台不会变彩色或缺字）。命中区沿用
/// 原来的 16×14，点击照样只切 `show_password`。
fn eye_icon(ui: &mut egui::Ui, center: egui::Pos2, visible: bool) -> bool {
    let rect = egui::Rect::from_center_size(center, egui::vec2(16.0, 14.0));
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    let p = ui.painter_at(rect);
    let c = rgb(0xBBBBBB);
    let st = egui::Stroke::new(1.0, c);
    // 命中区保持原来的 16×14；墨迹相对它右移 1.5pt / 上移 0.5pt——
    // 原实现的眼睛本身就偏左 3 物理像素，这里只挪画、不挪点击区。
    let center = center + egui::vec2(1.5, -0.5);
    let at = |x: f32, y: f32| center + egui::vec2(x, y);
    p.add(egui::Shape::line(
        vec![
            at(-6.0, 0.0), at(-4.0, -2.5), at(0.0, -3.5), at(4.0, -2.5),
            at(6.0, 0.0), at(4.0, 2.0), at(0.0, 3.0), at(-4.0, 2.0), at(-6.0, 0.0),
        ],
        st,
    ));
    p.circle_stroke(center, 2.0, st);
    p.circle_filled(center, 1.0, c);
    if !visible {
        p.add(egui::Shape::line(vec![at(-6.0, 5.0), at(6.0, -5.5)], st));
    }
    resp.clicked()
}

/// Public Key 表里的系统图标：三枚灰度矢量 logo，居中于行、约 10–14pt 高。
///
/// 视觉基线分别是 Tux 企鹅、Apple 剪影、Windows 2×2 四格窗；早先的
/// `◆ / ● / ▦` 字符一眼认不出系统，且受字体影响。这里全用几何图元，
/// 因此在 Linux / Windows / macOS 上颜色与形状都一致。
fn os_glyph(p: &egui::Painter, center: egui::Pos2, idx: usize) {
    // 几何按 1.1 倍铺开：实测三枚 logo 的墨迹约 26–30 物理像素宽（13–15pt），
    // 比初版手画的轮廓略大一圈才与参考图同重。
    const S: f32 = 1.1;
    let at = |x: f32, y: f32| center + egui::vec2(x * S, y * S);
    let sz = |x: f32, y: f32| egui::vec2(x * S, y * S);
    match idx {
        0 => {
            // Tux：灰身 + 亮肚皮 + 白眼/深色瞳孔 + 三角形嘴，脚下两只脚掌。
            let body = rgb(0xA8A8A8);
            let belly = rgb(0xCACACA);
            let dark = rgb(0x4A4A4A);
            let none = egui::Stroke::NONE;
            p.add(egui::Shape::ellipse_filled(at(-3.4, 4.6), sz(1.9, 1.2), body));
            p.add(egui::Shape::ellipse_filled(at(3.4, 4.6), sz(1.9, 1.2), body));
            p.add(egui::Shape::convex_polygon(
                vec![at(-3.0, -0.6), at(-5.0, 2.6), at(-3.4, 3.4), at(-1.7, 0.6)],
                body, none,
            ));
            p.add(egui::Shape::convex_polygon(
                vec![at(3.0, -0.6), at(5.0, 2.6), at(3.4, 3.4), at(1.7, 0.6)],
                body, none,
            ));
            p.add(egui::Shape::ellipse_filled(at(0.0, 1.0), sz(3.6, 4.8), body));
            p.add(egui::Shape::ellipse_filled(at(0.0, -3.6), sz(2.7, 3.0), body));
            p.add(egui::Shape::ellipse_filled(at(0.0, 1.8), sz(2.3, 3.5), belly));
            p.add(egui::Shape::ellipse_filled(at(-1.1, -4.0), sz(0.9, 1.2), belly));
            p.add(egui::Shape::ellipse_filled(at(1.1, -4.0), sz(0.9, 1.2), belly));
            p.circle_filled(at(-1.0, -4.0), 0.45 * S, dark);
            p.circle_filled(at(1.0, -4.0), 0.45 * S, dark);
            p.add(egui::Shape::convex_polygon(
                vec![at(-1.1, -1.9), at(1.1, -1.9), at(0.0, 0.2)],
                dark, none,
            ));
        }
        1 => {
            // Apple：右上叶子 + 右侧咬痕（凹多边形）+ 下方三个圆瓣。
            let c = rgb(0x828282);
            let none = egui::Stroke::NONE;
            p.add(egui::Shape::Path(egui::epaint::PathShape {
                points: vec![
                    at(0.2, -5.2), at(1.0, -7.0), at(2.8, -7.4), at(2.2, -5.2),
                ],
                closed: true,
                fill: c,
                stroke: none.into(),
            }));
            p.add(egui::Shape::Path(egui::epaint::PathShape {
                points: vec![
                    at(-5.0, -1.4), at(-5.0, -3.2), at(-3.8, -4.7), at(-2.0, -5.0),
                    at(-0.9, -4.2), at(0.2, -5.2), at(2.0, -5.2), at(3.4, -3.8),
                    at(3.5, -2.1), at(1.9, -1.2), at(1.4, 0.2), at(2.2, 1.4),
                    at(3.0, 1.8), at(2.3, 3.8), at(0.9, 5.0), at(-1.0, 5.2),
                    at(-3.2, 4.4), at(-4.6, 2.8), at(-5.0, 0.8),
                ],
                closed: true,
                fill: c,
                stroke: none.into(),
            }));
        }
        _ => {
            // Windows：2×2 四格窗，灰度。
            let c = rgb(0x6E6E6E);
            for (dx, dy) in [(0.0, 0.0), (7.8, 0.0), (0.0, 7.8), (7.8, 7.8)] {
                p.rect_filled(
                    egui::Rect::from_min_size(at(dx - 7.2, dy - 7.2), sz(6.8, 6.8)),
                    egui::CornerRadius::ZERO,
                    c,
                );
            }
        }
    }
}

/// 只读格子：视觉基线默认态连底色都不带（`#1C1C1C` 直接透出），只有文字；
/// `#333` 底是 `Modify` 之后才出现的编辑态，别在这里提前铺。
fn readonly_cell(ui: &mut egui::Ui, rect: egui::Rect, text: &str) {
    // 5.5pt：行内墨迹顶距行顶实测 10 物理像素（参考图 359..398 行的字在 369）。
    ui.painter().text(
        rect.min + egui::vec2(3.0, 5.5),
        egui::Align2::LEFT_TOP,
        text,
        egui::TextStyle::Button.resolve(ui.style()),
        rgb(0xC8C8C8),
    );
}

/// 表格单元格里的输入框：`#333` 底 + 内缩 1 点，与 `dark_field` 同观感但更薄。
fn dark_cell(ui: &mut egui::Ui, rect: egui::Rect, value: &mut String) {
    fill_field(ui, rect, 0x333333);
    place(ui, rect.shrink2(egui::vec2(3.0, 1.0)), |ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .desired_width(f32::INFINITY)
                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2))),
        );
    });
}

/// 单行标签（`Public Key:` / `Keyboard Interactive:` 这类）。
fn label_at(ui: &mut egui::Ui, at: egui::Pos2, text: &str) {
    place(ui, egui::Rect::from_min_size(at, egui::vec2(FIELD_W, 12.0)), |ui| {
        ui.label(egui::RichText::new(text).color(rgb(0xC8C8C8)));
    });
}

/// SSH 标签：Username / Password / Public Key 表 / Keyboard Interactive 表。
pub(in crate::ui) fn ssh_editor(
    win: &mut TerminalWindow,
    ui: &mut egui::Ui,
    key: &mut OneKey,
    edit: &mut OneKeysEdit,
) {
    // 必须先取原点：`labeled_field` 内部用 `place`，出来时光标已经推进到
    // 输入框下方。以前在这里重取 `ui.cursor().min`，后面所有表格都下移
    // 45pt（实测视觉基线表格顶 y=318，实现 y=413）。
    let o = ui.cursor().min;
    // 参考图 `onekeys-account-selected-111.png`：选中方案时 Username 框是
    // #444444 1pt 描边 + #1C1C1C 内部；空列表时是 #333333 实心无边框。
    if edit.selected.is_some() {
        place(
            ui,
            egui::Rect::from_min_size(
                o + egui::vec2(0.0, Y_USER_LABEL),
                egui::vec2(FIELD_W, 12.0),
            ),
            |ui| {
                ui.label(egui::RichText::new("Username:").color(rgb(0xC8C8C8)));
            },
        );
        let rect = egui::Rect::from_min_size(
            o + egui::vec2(0.0, Y_USER_FIELD),
            egui::vec2(FIELD_W, FIELD_HH),
        );
        let p = ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(rect.expand(2.0));
        p.rect_filled(rect, egui::CornerRadius::ZERO, rgb(0x1C1C1C));
        p.rect_stroke(rect, egui::CornerRadius::ZERO, egui::Stroke::new(1.0, rgb(0x444444)), egui::StrokeKind::Outside);
        place(ui, rect.shrink2(egui::vec2(3.0, 2.0)), |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut key.username)
                    .desired_width(f32::INFINITY)
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2))),
            );
        });
    } else {
        labeled_field(ui, FIELD_W, "Username:", Y_USER_LABEL, Y_USER_FIELD, &mut key.username);
    }

    label_at(ui, o + egui::vec2(0.0, Y_PASS_LABEL), "Password:");
    place(
        ui,
        egui::Rect::from_min_size(
            o + egui::vec2(FIELD_W - 32.0, Y_PASS_LABEL - 4.0),
            egui::vec2(32.0, 16.0),
        ),
        |ui| {
            onekeys_toggle(ui, egui::vec2(32.0, 16.0), &mut edit.show_password)
                .on_hover_text("Reveal password");
        },
    );
    let field = egui::Rect::from_min_size(
        o + egui::vec2(0.0, Y_PASS_FIELD),
        egui::vec2(FIELD_W, FIELD_HH),
    );
    let mut password = win.onekey_password(&key.name);
    fill_field(ui, field, 0x333333);
    let changed = place(ui, field.shrink2(egui::vec2(3.0, 2.0)), |ui| {
        ui.add(
            egui::TextEdit::singleline(&mut password)
                .password(!edit.show_password)
                .desired_width(f32::INFINITY)
                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2))),
        )
        .changed()
    });
    if changed {
        // 按**方案名**记草稿，不按下标：删/复制一个方案之后下标会整体错位，
        // 之前的 `(usize, String)` 会把密码写到隔壁方案去。
        win.onekeys_password_draft = Some((key.name.clone(), password));
    }
    if eye_icon(ui, o + egui::vec2(FIELD_W - 14.0, Y_PASS_FIELD + FIELD_HH / 2.0), edit.show_password) {
        edit.show_password = !edit.show_password;
    }

    label_at(ui, o + egui::vec2(0.0, Y_KEY_LABEL), "Public Key:");
    let key_tbl = egui::Rect::from_min_size(
        o + egui::vec2(0.0, Y_KEY_TABLE),
        egui::vec2(FIELD_W, Y_KEY_TABLE_H),
    );
    let rows = key.identity_files.len().min(SYSTEM_NAMES.len());
    let key_editing = edit.key_editing;
    let key_foot = table_frame(ui, key_tbl, rows, "System", "Identity File", TABLE_FOOT_H, |ui, row_rect, r| {
        if r >= rows {
            return;
        }
        os_glyph(ui.painter(), row_rect.min + egui::vec2(12.5, row_rect.height() / 2.0), r);
        place(
            ui,
            egui::Rect::from_min_size(row_rect.min + egui::vec2(26.0, 3.5), row_rect.size()),
            |ui| {
                ui.label(egui::RichText::new(SYSTEM_NAMES[r]).color(rgb(0xC8C8C8)));
            },
        );
        let cell = egui::Rect::from_min_size(
            row_rect.min + egui::vec2(FIELD_W / 2.0, 1.0),
            egui::vec2(FIELD_W / 2.0 - 4.0, row_rect.height() - 2.0),
        );
        if key_editing {
            dark_cell(ui, cell, &mut key.identity_files[r]);
        } else {
            readonly_cell(ui, cell, &key.identity_files[r]);
        }
    });
    // `Modify` 必须落在表格自己的脚行里（右内缩 10.5pt 含半点栅格补偿、垂直居中），
    // 不是表格下方 +3pt。脚行矩形由 `table_frame` 返回。
    if let Some(f) = key_foot {
        let link = egui::Rect::from_min_max(
            egui::pos2(f.right() - 55.5, f.top()),
            egui::pos2(f.right() - 10.5, f.bottom()),
        );
        if modify_link(ui, link, "Modify", edit.selected.is_some()) {
            edit.key_editing = !edit.key_editing;
        }
    }

    // `Keyboard Interactive:` 标签 + 行增删。Challenge 列是可公开的提示（落
    // prefs），Response 列是凭据：**只从 vault 读、只往 vault 写**，明文既不
    // 进 `OneKey` 也不进 `onekeys_ki_draft` 之外的任何落盘结构。
    label_at(ui, o + egui::vec2(0.0, Y_KI_LABEL), "Keyboard Interactive:");
    // 视觉基线 KI 表内脚行**始终**有 `+ -`（无选中方案时压暗且不可点），
    // 不再把按钮挂在 `Keyboard Interactive:` 标签旁、只在编辑态冒出来。
    let ki_tbl = egui::Rect::from_min_size(
        o + egui::vec2(0.0, Y_KI_TABLE),
        egui::vec2(FIELD_W, Y_KI_TABLE_H),
    );
    let can_edit = edit.selected.is_some();
    let foot_center_y = ki_tbl.bottom() - TABLE_FOOT_H / 2.0 - 1.25;
    let glyph_rect = |dx: f32| {
        egui::Rect::from_center_size(
            egui::pos2(ki_tbl.left() + dx, foot_center_y),
            egui::vec2(16.0, TABLE_FOOT_H),
        )
    };
    let add = plain_glyph_button(ui, glyph_rect(8.5), "+", can_edit);
    let del = plain_glyph_button(ui, glyph_rect(27.5), "-", can_edit);
    // 应答**只从 vault 取**。窗口的 `onekeys_ki_draft`（方案名 → 答案数组）是
    // 本页的跨帧编辑缓冲：正在编辑这一方案时复用它，其余时候从 vault 读回。
    // 这样 `TextEdit` 的缓冲跨帧稳定，而 prefs 侧没有任何能装答案的字段。
    let mut answers = match win.onekeys_ki_draft.as_ref() {
        Some((name, cached)) if name == &key.name => cached.clone(),
        _ => win.onekey_ki_answers(&key.name),
    };
    if add {
        key.keyboard_interactive.push(ChallengeHint::default());
        answers.push(String::new());
    } else if del {
        key.keyboard_interactive.pop();
        answers.pop();
    }
    // 提示表是行结构的正本：答案不足补空串（连接时按第一个空串截断，语义安全），
    // 多出来的答案保留在数组里——不静默丢用户的凭据。
    let ki_n = key.keyboard_interactive.len();
    if answers.len() < ki_n {
        answers.resize(ki_n, String::new());
    }

    let ki_editing = edit.ki_editing;
    let scheme_name = key.name.clone();
    let ki_foot = table_frame(ui, ki_tbl, ki_n, "Challenge", "Response", TABLE_FOOT_H, |ui, row_rect, r| {
        if r >= ki_n {
            return;
        }
        let half = FIELD_W / 2.0 - 2.0;
        let l = egui::Rect::from_min_size(row_rect.min, egui::vec2(half, row_rect.height()));
        if ki_editing {
            dark_cell(ui, l, &mut key.keyboard_interactive[r].challenge);
        } else {
            readonly_cell(ui, l, &key.keyboard_interactive[r].challenge);
        }
        let rr = egui::Rect::from_min_size(
            row_rect.min + egui::vec2(FIELD_W / 2.0, 0.0),
            egui::vec2(half, row_rect.height()),
        );
        if ki_editing {
            dark_cell(ui, rr, &mut answers[r]);
        } else {
            readonly_cell(ui, rr, &answers[r]);
        }
    });
    if edit.ki_editing {
        // 应答是凭据：草稿只在内存里，保存时由 `save_onekeys` 写进 vault。
        // 这一赋值绝不写进 `key`（draft of OneKey），因此落不到 prefs.json。
        win.onekeys_ki_draft = Some((scheme_name, answers));
    }
    if let Some(f) = ki_foot {
        let link = egui::Rect::from_min_max(
            egui::pos2(f.right() - 55.5, f.top()),
            egui::pos2(f.right() - 10.5, f.bottom()),
        );
        if modify_link(ui, link, "Modify", false) {
            edit.ki_editing = !edit.ki_editing;
        }
    }
}
