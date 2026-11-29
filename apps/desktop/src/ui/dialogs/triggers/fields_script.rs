//! Rhai 源码编辑框，从 `fields.rs` 拆出以满足单文件 500 行上限。
//!
//! 词法表与脚本编辑器（`overlays/script_editor.rs`）同源，所以这里写的片段和
//! 编辑器里打开的文件长得一样；`ScriptDoc` 只用来数行，文本真相仍是 `value`。

use super::{mono, place, rgb, FS};
use crate::ui::view::trigger_spec::color as c;
use crate::ui::*;

pub(in crate::ui::dialogs) fn script_multiline(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    value: &mut String,
    hint: &str,
    focused: bool,
) -> bool {
    let p = ui.painter().clone();
    p.rect_filled(rect, egui::Rounding::ZERO, rgb(c::BG));
    p.rect_stroke(
        rect,
        egui::Rounding::ZERO,
        egui::Stroke::new(0.75, rgb(if focused { c::BLUE_TRACK } else { c::FIELD_LINE })),
    );
    let font = mono(FS);
    let plain = rgb(c::TEXT);
    let (keyword, primitive, string, number, comment) = (
        rgb(0x569CD6),
        rgb(0xDCDCAA),
        rgb(0xCE9178),
        rgb(0xB5CEA8),
        rgb(0x6A9955),
    );
    let job_font = font.clone();
    let mut layouter = move |ui: &egui::Ui, source: &str, _wrap: f32| {
        let mut job = egui::text::LayoutJob::default();
        let mut cursor = 0usize;
        let append = |job: &mut egui::text::LayoutJob, text: &str, color: egui::Color32| {
            if !text.is_empty() {
                job.append(
                    text,
                    0.0,
                    egui::TextFormat {
                        font_id: job_font.clone(),
                        color,
                        ..Default::default()
                    },
                );
            }
        };
        for token in term_script::lex(source) {
            append(&mut job, &source[cursor..token.start], plain);
            let color = match token.kind {
                term_script::TokenKind::Keyword => keyword,
                term_script::TokenKind::Primitive => primitive,
                term_script::TokenKind::String => string,
                term_script::TokenKind::Number => number,
                term_script::TokenKind::Comment => comment,
            };
            append(&mut job, &source[token.start..token.end], color);
            cursor = token.end;
        }
        append(&mut job, &source[cursor..], plain);
        ui.fonts(|fonts| fonts.layout_job(job))
    };
    let rows = term_script::ScriptDoc::new(value.clone()).line_count().max(2);
    place(ui, rect.shrink2(egui::vec2(4.0, 3.0)), |ui| {
        ui.add(
            egui::TextEdit::multiline(value)
                .font(font)
                .desired_rows(rows)
                .hint_text(egui::RichText::new(hint).color(rgb(c::TEXT_4)))
                .desired_width(f32::INFINITY)
                .layouter(&mut layouter)
                .frame(false),
        )
        .changed()
    })
}
