//! S1 的单元测试：事件摘取、overlay 状态、零残留。
//!
//! 这些用例**不碰 egui 窗口**：`take_ime_events` 与 `ImeOverlay` 都是纯状态
//! 变换，用不到上下文。绘制与 `ViewportCommand` 那部分只能手工验收（见
//! `terminal-refactor-s1-ime.md` §6 的 1–4 条手测项）。

use super::*;

fn preedit(text: &str, active: Option<Range<usize>>) -> egui::Event {
    egui::Event::Ime(egui::ImeEvent::Preedit {
        text: text.to_string(),
        active_range_chars: active,
    })
}

fn commit(text: &str) -> egui::Event {
    egui::Event::Ime(egui::ImeEvent::Commit(text.to_string()))
}

/// 预编辑串只更新 overlay，**不产生任何要写 PTY 的字节**。
///
/// 这条是 S1 的核心承诺：拼音打字过程中远端一个字节都收不到，所以
/// `cat` 不会看到「ni hao」这些中间态。
#[test]
fn preedit_writes_nothing_to_the_pty() {
    let mut events = vec![preedit("ni hao", Some(0..2))];
    let batch = take_ime_events(&mut events);
    assert!(batch.commit.is_empty(), "预编辑阶段不许有提交文本");
    assert_eq!(batch.preedit, Some(("ni hao".to_string(), Some(0..2))));

    let mut overlay = ImeOverlay::new();
    let (text, active) = batch.preedit.clone().unwrap();
    overlay.set_preedit(text, active, (3, 7));
    assert!(overlay.is_active());
    assert_eq!(overlay.text(), "ni hao");
    assert_eq!(overlay.active_range(), Some(0..2), "转换段要保住，绘制层据此画下划线");
    assert_eq!(overlay.anchor(), (3, 7));
}

/// ESC 取消（`Preedit("")`）后 overlay 不激活，且没有提交。
#[test]
fn empty_preedit_cancels_without_leaving_anything() {
    let mut overlay = ImeOverlay::new();
    overlay.set_preedit("zhong".into(), Some(0..5), (0, 0));
    assert!(overlay.is_active());

    let mut events = vec![preedit("", None)];
    let batch = take_ime_events(&mut events);
    assert!(batch.cleared, "空预编辑要报 cleared");
    assert!(batch.commit.is_empty(), "取消不是提交");
    overlay.clear();
    assert!(!overlay.is_active());
    assert_eq!(overlay.text(), "", "取消后不许留残字");
    assert_eq!(overlay.active_range(), None);
}

/// Commit 交出最终 UTF-8；overlay 由调用方清空。
#[test]
fn commit_hands_over_the_final_text_once() {
    let mut events = vec![preedit("ni hao", None), commit("你好")];
    let batch = take_ime_events(&mut events);
    assert_eq!(batch.commit, "你好");
    assert!(batch.cleared, "提交后预编辑串结束");
    assert_eq!(batch.preedit, None, "提交会把未落地的预编辑串作废");

    let mut overlay = ImeOverlay::new();
    overlay.set_preedit("ni hao".into(), None, (0, 0));
    // 调用方的顺序：先取 commit 写 PTY，再清 overlay。
    overlay.clear();
    assert!(!overlay.is_active());
}

/// 同一帧两次 `Commit` 必须拼接，不能后一条覆盖前一条。
///
/// 丢字的典型形态：用户连着打两个词，输入法在同一帧提交两次。
#[test]
fn two_commits_in_one_frame_are_joined() {
    let mut events = vec![commit("你"), commit("好")];
    let batch = take_ime_events(&mut events);
    assert_eq!(batch.commit, "你好");
}

/// IME 事件被**摘走**，非 IME 事件（键盘、文本）原样留在队列里。
///
/// 这条挡的是「为了实现 IME 而把整条输入通道吞掉」——表现是打 ASCII 没反应。
#[test]
fn non_ime_events_pass_through_in_order() {
    let mut events = vec![
        egui::Event::Text("a".into()),
        preedit("ni", None),
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
        commit("你"),
    ];
    let batch = take_ime_events(&mut events);
    assert_eq!(batch.commit, "你");
    assert_eq!(events.len(), 2, "只应摘走两条 IME 事件：{events:?}");
    assert!(matches!(events[0], egui::Event::Text(_)));
    assert!(matches!(events[1], egui::Event::Key { .. }));
}

/// 一帧内多条 `Preedit` 只认最后一条（中间态没人看得见，也不需要画）。
#[test]
fn only_the_last_preedit_of_a_frame_survives() {
    let mut events = vec![preedit("n", None), preedit("ni", Some(0..2)), preedit("nih", Some(1..3))];
    let batch = take_ime_events(&mut events);
    assert_eq!(batch.preedit, Some(("nih".to_string(), Some(1..3))));
}

/// 越界的 `active_range` 被夹进文本长度，绘制层不会切片越界。
///
/// 反向区间在这里要**故意**写出来（有些 IME 会报 `end < start`），
/// 所以对 `clippy::reversed_empty_ranges` 单独放行：它是 deny 级 lint，
/// 全仓 `cargo clippy` 会因此直接失败，夹带在这条测试里会让门禁永远红。
#[test]
#[allow(clippy::reversed_empty_ranges)]
fn out_of_range_active_range_is_clamped() {
    let mut overlay = ImeOverlay::new();
    // 文本 2 个字符，却报了 0..99（某些输入法按字节报）
    overlay.set_preedit("你好".into(), Some(0..99), (0, 0));
    assert_eq!(overlay.active_range(), Some(0..2), "越界要夹进字符数");
    // 反过来的区间（end < start）直接丢掉，不画下划线。
    overlay.set_preedit("你好".into(), Some(2..1), (0, 0));
    assert_eq!(overlay.active_range(), None);
}

/// 空队列不产生 batch，也不 panic。
#[test]
fn empty_queue_yields_an_empty_batch() {
    let mut events: Vec<egui::Event> = Vec::new();
    let batch = take_ime_events(&mut events);
    assert!(batch.is_empty());
    assert!(events.is_empty());
}
