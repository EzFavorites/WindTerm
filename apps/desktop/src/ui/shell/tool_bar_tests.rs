use super::*;

#[test]
fn a_panel_dropped_back_in_the_row_redocks() {
    // 顶边与停靠位差不到半个行高 → 回位。
    assert!(should_redock(62.0, 62.0));
    assert!(should_redock(62.0 + ROW_H / 2.0 - 0.1, 62.0));
    assert!(should_redock(62.0 - ROW_H / 2.0 + 0.1, 62.0));
}

#[test]
fn a_panel_dragged_away_stays_floating() {
    // 拖到终端里就不该自己弹回去——否则「拖出去」这件事根本没发生。
    assert!(!should_redock(62.0 + ROW_H, 62.0));
    assert!(!should_redock(400.0, 62.0));
}

#[test]
fn the_floating_panel_keeps_a_handle_on_screen() {
    let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0));
    // 往右拖出屏幕：左边至少留 60 点可抓，右缘可以溢出。
    let far = clamp_to(screen, egui::pos2(5000.0, 100.0));
    assert_eq!(far.x, 1280.0 - 60.0);
    assert!(far.x + FLOAT_W > screen.right());
    // 往上/下超界：夹在屏幕内，整条始终完整可见。
    assert_eq!(clamp_to(screen, egui::pos2(100.0, -50.0)).y, 0.0);
    assert_eq!(
        clamp_to(screen, egui::pos2(100.0, 5000.0)).y,
        800.0 - ROW_H
    );
}

#[test]
fn the_whole_row_travels_as_one_piece() {
    // 抓手与面板段在同一个矩形里，宽度差就是按钮段——这条守着「别再把它拆开」。
    // 两个都是布局常量之间的不变式，用 `const {}` 块让它在编译期就炸，不必等
    // 测试跑到这里；clippy 的 `assertions_on_constants` 也是这么要求的。
    const { assert!(FLOAT_W == PANEL_DX + PANEL_FLOAT_W) };
    const { assert!(FLOAT_W > PANEL_DX) };
    // ── 放大图逐点量出的四控件几何（6 zoom px = 1 逻辑点）──
    const { assert!(NEW_DX == 14.0 && NEW_W == 21.0) };              // + 框 14..35
    const { assert!(COMBO_GAP == 2.5) };                             // + / ▾ 空隙
    const { assert!(CARET_DX == NEW_DX + NEW_W + COMBO_GAP) };        // ▾ 框 37.5..48
    const { assert!(CARET_W == 10.5) };
    const { assert!(CLOSE_DX == 54.0 && CLOSE_W == 16.0) };          // × 区 54..70
    const { assert!(OPEN_DX == 83.0 && OPEN_W == 15.0) };            // ○ 区 83..98
    const { assert!(PANEL_DX == 106.0) };                            // 地址框起点
    // 间距：▾→× 6 点；×→○ 13 点；○→地址框 8 点。四控件都不越过面板分界。
    const { assert!(CLOSE_DX - (CARET_DX + CARET_W) == 6.0) };
    const { assert!(OPEN_DX - (CLOSE_DX + CLOSE_W) == 13.0) };
    const { assert!(PANEL_DX - (OPEN_DX + OPEN_W) == 8.0) };
    const { assert!(OPEN_DX + OPEN_W <= PANEL_DX) };

    // 图元坐标判据（对照 owner 原版 1:1）：符号几何中心落在矩形右上角
    // 交点（≤1 点）；轮廓上 / 右边各裁掉同样长，线尾与符号臂之间留空隙。
    let (dx, dy, notch) = super::super::tool_bar_icons::badge_geometry();
    let arm = super::super::tool_bar_icons::BADGE_ARM;
    assert!(
        dx.hypot(dy) <= 1.0,
        "符号几何中心必须落在矩形右上角交点：偏移 {dx:?} {dy:?}"
    );
    assert!(
        notch > arm,
        "裁线必须比臂长长，线尾才不碰符号：裁线 {notch} / 臂长 {arm}"
    );
    let icons = include_str!("tool_bar_icons.rs");
    assert!(
        icons.contains("rt - BADGE_NOTCH")
            && icons.contains("t + BADGE_NOTCH")
            && icons.contains("egui::pos2(r.right(), r.top())"),
        "上 / 右边必须用同一个常量对称收笔，符号圆心必须是矩形右上角交点"
    );
    // 三颗共用同一路径与同一组常量，不再各画各的。
    assert!(
        icons.matches("paint_window_badge(p, r, c, BadgeGlyph::").count() == 3,
        "+ / × / ○ 必须都走同一个绘制函数"
    );

    // `+` 与 `▾` 默认都是裸轮廓，hover 遮罩共用一份状态，任一悬停整组一起亮；
    // 两颗平面图标各自独立。
    let source = include_str!("tool_bar.rs");
    let combo_fn = source
        .split("fn paint_combo")
        .nth(1)
        .expect("+ / ▾ 组合的绘制函数")
        .split("/// 按菜单树的 label 找命令 ID")
        .next()
        .expect("组合绘制函数体");
    assert!(
        combo_fn.contains("plus.hovered()") && combo_fn.contains("caret.hovered()"),
        "+ 与 ▾ 的共用遮罩必须绑到两颗按钮的 hover，不能常显、也不能只亮一颗"
    );
    // 灰底只在 hover / 按下时出现：默认态两颗都是裸轮廓，hover 时两块一起亮。
    let (idle, hover) = combo_fn.split_once("if lit {").expect("bevel 必须受 lit 约束");
    assert!(
        !idle.contains("super::bevel"),
        "非 hover / 按下时不许画灰色 bevel 底"
    );
    let lit_body = hover.split_once('}').expect("lit 分支体").0;
    assert!(
        lit_body.contains("super::bevel(p, face)"),
        "hover / 按下时必须画 bevel"
    );
    assert!(combo_fn.contains("for slot in"), "+ / ▾ 两块底共用同一份状态");
    assert!(
        source.contains("Meta+N  (Meta+N)") && source.contains("Meta+Shift+W"),
        "+ 与 × 的 hover 文案必须带原版快捷键"
    );
    // × 派发的 id 解析后必须是 CloseActiveView（数据表里它唯一对应
    // Window.CloseActiveView），不是关窗口那条。字面量不写进 ui/（4e 判据）。
    let dispatched = term_app::shell::parse(close_view_command().expect("× 必须有接线命令"));
    assert_eq!(
        dispatched,
        Some(term_app::shell::ShellAction::CloseActiveView),
        "× 必须派发 Close View（真关标签），与 tooltip / Meta+Shift+W 三者同源"
    );
    // 地址栏四态：默认面包屑、激活原位输入框 + 蓝框、断开 ↻。
    let source = include_str!("../address/mod.rs");
    assert!(source.contains("config_crumbs"), "默认态必须从配置拆出面包屑");
    assert!(source.contains("CHROME_SCALE.focus"), "激活态焦点框必须用主题蓝");
    let source = include_str!("tool_bar.rs");
    assert!(source.contains("paint_reconnect"), "断开态右端必须画 ↻");
    // 真渲染点击（+ / ▾ / ×）折进 address_tests.rs 既有用例，避免本文件
    // 顶破 4j 的 500 代码行门禁；这里只留几何与源码判据。
}
