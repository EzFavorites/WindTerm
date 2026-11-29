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

    let order = std::sync::atomic::Ordering::Relaxed;
    let counter = &crate::ui::tab_thumbnail::PAINT_COUNT;
    counter.store(0, order);
    let mut painted = [0usize; 8];
    let mut menu_after = [false; 8];
    let mut claimed_in_frame = [false; 8];
    for (n, events) in frames.into_iter().enumerate() {
        let before = counter.load(order);
        let _ = ctx.run(
            RawInput { screen_rect: Some(screen), events, ..Default::default() },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    win.draw_tabs(ui);
                    claimed_in_frame[n] = super::super::popup_claims_tab(ui);
                });
            },
        );
        painted[n] = counter.load(order) - before;
        menu_after[n] = ctx.is_context_menu_open();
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
    // 帧 5：菜单已关，但 egui 命中测试还留着上一帧的菜单层、hover 尚未重新命中
    // → 不抢着画（不留残影、不闪一下）。帧 6：hover 真恢复，浮层才重新出现。
    assert!(!claimed_in_frame[5] && !claimed_in_frame[6]);
    assert_eq!(painted[5], 0, "菜单刚关、hover 未恢复时不许抢画");
    assert_eq!(painted[6], 1, "菜单关闭后 hover 恢复才重新画缩略图");
}
