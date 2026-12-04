//! 标签 hover 缩略图与右键菜单互斥的真实 egui 帧回归。
//!
//! 由 `tab_bar.rs` 的既有用例 `a_disabled_double_click_never_renames_or_closes`
//! 调用；单独成文件只为守住 4j 的单文件行数上限，不新增独立用例（facts 门禁）。

use crate::ui::lifecycle_test_support::{fake_tab, window_with, CloseCount};
use egui::{Event, Key, PointerButton, Pos2, RawInput, Rect, Vec2};
use term_session::SessionPool;

/// 真实帧 + 真指针事件：右键菜单 > 悬停浮层 / hover 激活，且关菜单后不残留。
pub(super) fn check_popup_mutex_with_real_frames() {
    let pool = std::sync::Arc::new(SessionPool::new());
    let ctx = egui::Context::default();
    let closes = CloseCount::default();
    let tabs = vec![fake_tab(&pool, &ctx, 0, &closes), fake_tab(&pool, &ctx, 1, &closes)];
    let mut win = window_with(pool, &ctx, tabs);
    win.tab_thumbnail_pct = 40;
    win.tab_hover_activate = true;
    win.tab_hover_delay_ms = 0;
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    // CentralPanel 内边距 8：x=40 落在第 0 条标签内，y=20 落在整条标签带里。
    let at = Pos2::new(40.0, 20.0);
    let secondary = |at, pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };
    let escape = |pressed| Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    // egui 命中测试用上一帧的 widget rect，先跑一帧预热再投递指针事件。
    let frames: Vec<Vec<Event>> = vec![
        vec![],
        vec![Event::PointerMoved(at)],
        vec![Event::PointerMoved(at), secondary(at, true), secondary(at, false)],
        vec![Event::PointerMoved(at)],
        vec![escape(true), escape(false)],
        vec![Event::PointerMoved(at)],
        vec![Event::PointerMoved(at)],
        vec![Event::PointerMoved(at)],
    ];

    let counter = &crate::ui::tab_thumbnail::PAINT_COUNT;
    counter.with(|c| c.set(0));
    let mut painted = [0usize; 8];
    let mut menu_after = [false; 8];
    let mut claimed_in_frame = [false; 8];
    for (n, events) in frames.into_iter().enumerate() {
        let before = counter.with(|c| c.get());
        let _ = ctx.run_ui(
            RawInput { screen_rect: Some(screen), events, ..Default::default() },|ui| { egui::CentralPanel::default().show(ui, |ui| {
                    win.draw_tabs(ui);
                    claimed_in_frame[n] = super::super::popup_claims_tab(ui);
                });
            },
        );
        painted[n] = counter.with(|c| c.get()) - before;
        menu_after[n] = egui::Popup::is_any_open(&ctx);
    }

    // 帧 1：纯 hover → 缩略图出现，菜单没开。
    assert!(!menu_after[1] && !claimed_in_frame[1]);
    assert_eq!(painted[1], 1, "hover 当帧要画缩略图");
    // 帧 2：右键当帧立刻收起浮层、弹出菜单——不等下一帧。
    assert!(menu_after[2], "右键必须弹出菜单");
    assert_eq!(painted[2], 0, "右键当帧不许画缩略图，否则盖在菜单上");
    // 帧 3：菜单还开着、指针仍停在标签上 → 不画、不留 hover 计时起点。
    assert!(menu_after[3] && claimed_in_frame[3]);
    assert_eq!(painted[3], 0, "菜单开着绝不画缩略图");
    assert!(win.tab_hover.is_none(), "菜单开着不该留下 hover 计时起点");
    // 帧 4：Escape 关菜单；关菜单那一帧也不残留浮层。
    assert!(!menu_after[4], "Escape 必须关掉菜单");
    assert_eq!(painted[4], 0, "关菜单当帧不许残留浮层");
    // 帧 5：菜单已关、hover 已经恢复 → 浮层允许重新出现。
    //
    // 0.29 的 `Area` 关掉之后，命中测试要晚一帧才追上（上一帧的弹层还压在上面），
    // 所以那时帧 5 必须「什么都不画」。egui 0.35 把弹层换成 `Popup`：关掉的当帧
    // 该层就从 `visible_layer_ids` 里消失，帧 5 的 hover 是真的恢复了，再压一帧
    // 反而会闪。要钉的是**顺序**：菜单真关掉之后才准画。
    assert!(!menu_after[5], "帧 5 菜单必须已经关掉（否则下一句就不是 hover 恢复）");
    assert_eq!(painted[5], 1, "菜单关掉、hover 恢复后缩略图要回来");
    assert_eq!(painted[6], 1, "hover 保持时持续画");
}

/// 证伪 hover 激活那条：菜单开着时把指针移到**另一条**标签，活动标签不许被切走。
///
/// 这里让第 1 条处于活动态、右键它弹菜单，再把指针移到第 0 条；并预置一个「已停够
/// 延时」的计时起点，这样去掉 `tab_hover.rs` 的 `popup_open` 判据后，下一帧会真的
/// 切活动标签——断言因此是可证伪的，而不是恒真。
pub(super) fn check_hover_activation_suppressed_while_menu_open() {
    let pool = std::sync::Arc::new(SessionPool::new());
    let ctx = egui::Context::default();
    let closes = CloseCount::default();
    let tabs = vec![fake_tab(&pool, &ctx, 0, &closes), fake_tab(&pool, &ctx, 1, &closes)];
    let hovered_session = tabs[0].identity;
    let mut win = window_with(pool, &ctx, tabs);
    win.tab_thumbnail_pct = 0; // 本用例只看激活，不画浮层。
    win.tab_hover_activate = true;
    win.tab_hover_delay_ms = 0;
    win.set_active_slot(1);

    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    // 字体要等第一次 run 之后才可用：先跑一帧空帧。
    let _ = ctx.run_ui(
        RawInput { screen_rect: Some(screen), ..Default::default() },
        |_ui| {},
    );
    // 用与生产同一套常量 + 同一字体量出第 0 条宽度，才能把指针稳稳放进第 1 条。
    let font = egui::TextStyle::Button.resolve(&ctx.style_of(egui::Theme::Dark));
    let text_w = ctx
        .fonts_mut(|f| f.layout_no_wrap("Local Shell".to_string(), font, egui::Color32::WHITE))
        .size()
        .x;
    let tab_w = super::super::TAB_PAD * 2.0
        + super::super::ICON_W
        + super::super::ICON_GAP
        + text_w
        + super::super::CLOSE_GAP
        + super::super::CLOSE_W;
    let tab0 = Pos2::new(40.0, 12.0);
    let tab1 = Pos2::new(8.0 + tab_w * 1.5, 12.0);
    let secondary = |at, pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };

    let frames: Vec<Vec<Event>> = vec![
        vec![Event::PointerMoved(tab1)],
        vec![Event::PointerMoved(tab1), secondary(tab1, true), secondary(tab1, false)],
        vec![Event::PointerMoved(tab0)],
    ];
    let mut menu_after = [false; 3];
    for (n, events) in frames.into_iter().enumerate() {
        // 右键那帧之后预置一个早已停够的计时起点：去掉判据就会立刻切标签。
        if n == 2 {
            win.tab_hover = Some((hovered_session, -5.0));
        }
        let _ = ctx.run_ui(
            RawInput { screen_rect: Some(screen), events, ..Default::default() },|ui| { egui::CentralPanel::default().show(ui, |ui| win.draw_tabs(ui));
            },
        );
        menu_after[n] = egui::Popup::is_any_open(&ctx);
    }

    assert!(menu_after[1], "前提：第 1 条标签上右键必须弹出菜单");
    assert!(menu_after[2], "前提：指针移到第 0 条时菜单仍开着");
    assert_eq!(
        win.active_slot(),
        1,
        "菜单开着时 hover 另一标签不许改变活动标签"
    );
}
