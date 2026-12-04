//! ask 模态框的纯键盘操作（P1-2）。
//!
//! 单独成文件：ask.rs 本体已接近 4j 的 500 代码行上限，而这些用例要把
//! 「↑↓ 导航 / Enter 默认按钮 / 首帧焦点」三件事逐帧喂给真 egui Context。

use super::*;
use crate::script_human::{AskReply, PendingPick};
use term_script::{CancelToken, MessageButton, MessageIcon, PickFile};

fn raw() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        ..Default::default()
    }
}

fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}

fn frame(
    ctx: &egui::Context,
    m: &mut AskModal,
    events: Vec<egui::Event>,
) -> Option<AskOutcome> {
    let mut input = raw();
    input.events = events;
    let mut result = None;
    let _ = ctx.run_ui(input,|ui| { let ctx = ui.ctx().clone(); let ctx = &ctx; result = draw(ctx, m, Lang::En) });
    result
}

fn ask(request: Ask) -> AskModal {
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    AskModal::new(Pending::Ask(AskRequest {
        cancel: CancelToken::new(),
        request,
        reply: AskReply::new(tx),
    }))
}

fn choose() -> AskModal {
    ask(Ask::Choose {
        title: "选一个".into(),
        prompt: "项目".into(),
        options: vec!["a".into(), "b".into(), "c".into()],
    })
}

fn confirm() -> AskModal {
    ask(Ask::Confirm {
        title: "确认".into(),
        text: "继续？".into(),
    })
}

fn text_modal() -> AskModal {
    ask(Ask::Text {
        title: String::new(),
        prompt: "名字？".into(),
        default: String::new(),
    })
}

fn pick_modal() -> AskModal {
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    AskModal::new(Pending::Pick(PendingPick {
        seq: 1,
        cancel: CancelToken::new(),
        request: PickFile::Open {
            title: String::new(),
            filter: String::new(),
            default: String::new(),
        },
        reply: tx,
    }.into()))
}

/// 立窗一帧（请求首帧焦点），再送 Enter。
fn enter(m: &mut AskModal) -> AskOutcome {
    let ctx = egui::Context::default();
    let _ = frame(&ctx, m, vec![]);
    frame(&ctx, m, vec![key_event(egui::Key::Enter)]).expect("Enter 必须提交默认按钮")
}

/// Choose：↑↓ 循环移动高亮，Enter 把当前项作为 `Answer::Choice` 送回。
#[test]
fn choose_arrow_keys_move_selection_and_enter_submits_it() {
    let ctx = egui::Context::default();
    let mut m = choose();
    assert!(frame(&ctx, &mut m, vec![]).is_none(), "首帧只立窗");
    assert_eq!(m.selected, 0);

    assert!(frame(&ctx, &mut m, vec![key_event(egui::Key::ArrowUp)]).is_none());
    assert_eq!(m.selected, 2, "↑ 从第 0 项回绕到最后一项");
    assert!(frame(&ctx, &mut m, vec![key_event(egui::Key::ArrowDown)]).is_none());
    assert_eq!(m.selected, 0, "↓ 回绕到第一项");
    assert!(frame(&ctx, &mut m, vec![key_event(egui::Key::ArrowDown)]).is_none());
    assert_eq!(m.selected, 1);

    let outcome = frame(&ctx, &mut m, vec![key_event(egui::Key::Enter)])
        .expect("Enter 必须提交选中的项");
    assert!(
        matches!(&outcome, AskOutcome::Answer(Answer::Choice(1))),
        "高亮第 1 项，答案必须是 Choice(1)：{outcome:?}"
    );
    assert!(matches!(
        resolve(&m, outcome),
        Resolved::Answer(Answer::Choice(1))
    ));
}

/// 所有形态的 Enter 都走默认按钮；Confirm 仍是 Yes → `Bool(true)`，
/// 与点 Yes / 既有 `Answer` 类型一致，No 只有真点它才出现。
#[test]
fn enter_submits_the_default_button_for_every_shape() {
    assert!(matches!(
        enter(&mut confirm()),
        AskOutcome::Answer(Answer::Bool(true))
    ));

    assert!(matches!(
        enter(&mut ask(Ask::Alert {
            title: String::new(),
            text: "注意".into(),
        })),
        AskOutcome::Answer(Answer::Ack)
    ));

    let mut text = text_modal();
    text.text = "Ada".into();
    let outcome = enter(&mut text);
    assert!(matches!(&outcome, AskOutcome::Answer(Answer::Ack)));
    assert!(matches!(
        resolve(&text, outcome),
        Resolved::Answer(Answer::Text(ref s)) if s == "Ada"
    ));

    let mut secret = ask(Ask::Secret {
        title: String::new(),
        prompt: "密码？".into(),
    });
    secret.text = "s3cret".into();
    let outcome = enter(&mut secret);
    assert!(matches!(
        resolve(&secret, outcome),
        Resolved::Answer(Answer::Text(ref s)) if s == "s3cret"
    ));

    let mut message = ask(Ask::Message {
        title: String::new(),
        text: "写文件？".into(),
        icon: MessageIcon::None,
        buttons: MessageButton::YesNoCancel,
        default_button: Some("no".into()),
    });
    let outcome = enter(&mut message);
    assert!(
        matches!(&outcome, AskOutcome::Answer(Answer::Text(label)) if label == "no"),
        "Enter 走脚本指定的默认按钮：{outcome:?}"
    );

    let mut pick = pick_modal();
    pick.text = "/tmp/a.rhai".into();
    let outcome = enter(&mut pick);
    assert!(matches!(&outcome, AskOutcome::Answer(Answer::Ack)));
    assert!(matches!(
        resolve(&pick, outcome),
        Resolved::Picked(Some(path)) if path == std::path::Path::new("/tmp/a.rhai")
    ));
}

/// 首帧就把焦点交给默认控件：文本框形态是 TextEdit，其余形态是默认按钮
///（不能只把焦点给窗口本体——那样 Enter/↑↓ 没有确定的落点）。
#[test]
fn first_frame_focuses_the_default_control() {
    let ctx = egui::Context::default();
    let mut text = text_modal();
    let _ = frame(&ctx, &mut text, vec![]);
    let _ = frame(&ctx, &mut text, vec![]);
    assert_eq!(
        ctx.memory(|mem| mem.focused()),
        Some(egui::Id::new("script_ask_text")),
        "文本问题首帧焦点应在输入框"
    );

    let mut confirm = confirm();
    let _ = frame(&ctx, &mut confirm, vec![]);
    let _ = frame(&ctx, &mut confirm, vec![]);
    let focused = ctx.memory(|mem| mem.focused());
    assert!(
        focused.is_some() && focused != Some(egui::Id::new("script_ask_modal")),
        "Confirm 首帧焦点应在默认按钮而不是窗口本体：{focused:?}"
    );
}
