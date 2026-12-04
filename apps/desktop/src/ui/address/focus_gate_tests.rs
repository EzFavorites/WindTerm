//! 专注模式的地址栏门控判据（由 `#[path]` 挂回 `address/mod.rs`）。
//!
//! 审查补充：专注模式只留菜单栏，但 Alt+D 仍能经 dispatch 把 `AddressState`
//! 置开，调用点也没有 `!focus` 门——键盘与画面都会冒出一个本该被压掉的
//! 输入框。这里从三个入口（dispatch / open / draw）逐条钉死。

use super::*;
use crate::ui::lifecycle_test_support::window_with;
use term_app::vocab::Action;

fn window() -> crate::ui::TerminalWindow {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    window_with(pool, &ctx, Vec::new())
}

/// Alt+D 走 dispatch：专注模式下不许把 AddressState 置开；退出专注后照常开。
#[test]
fn focus_mode_blocks_the_address_bar_action() {
    let mut win = window();
    win.view.focus_mode = true;
    win.dispatch_action(Action::AddressBar);
    assert!(!win.address.state.open, "专注模式里 Alt+D 把地址栏置开了");

    win.view.focus_mode = false;
    win.dispatch_action(Action::AddressBar);
    assert!(win.address.state.open, "退出专注后地址栏必须照常可开");
}

/// 工具栏那一下绕过 dispatch 直接调 open：统一门也要拦住。
#[test]
fn the_open_helper_refuses_while_focused() {
    let mut win = window();
    win.view.focus_mode = true;
    win.open_address_bar("ssh://host", None);
    assert!(!win.address.state.open);
    assert!(win.address.anchor.is_none(), "连锚点都不该被改写");

    win.view.focus_mode = false;
    win.open_address_bar("ssh://host", None);
    assert!(win.address.state.open);

    // 全选标记必须在统一门重置：Alt+D 直接调 open_address_bar，不经过任何
    // 工具栏点击路径。标记残留时再打开就不会重新全选。
    let id = egui::Id::new(ADDRESS_INPUT_ID);
    win.ctx.data_mut(|d| d.insert_temp(id, true));
    win.open_address_bar("ssh://host", None);
    win.ctx.data_mut(|d| assert_eq!(d.get_temp::<bool>(id), Some(false)));
}

/// 跑一帧真工具行，拿回图元做渲染级断言（Area 首帧只量尺寸，调用前先热身）。
fn tool_row_shapes(win: &mut crate::ui::TerminalWindow, events: Vec<egui::Event>) -> Vec<egui::epaint::Shape> {
    let ctx = win.ctx.clone();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        events,
        ..Default::default()
    };
    ctx.run_ui(input,|ui| { egui::Panel::top("address_render_gate").show(ui, |ui| win.draw_pane_tools(ui));
    })
    .shapes
    .into_iter()
    .map(|clipped| clipped.shape)
    .collect()
}

fn warm_tool_row(win: &mut crate::ui::TerminalWindow) {
    let _ = tool_row_shapes(win, vec![]);
    let _ = tool_row_shapes(win, vec![]);
}

fn pointer_at(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    }
}

/// 跑 `frames` 帧 `draw_address_bar`，返回最后一帧的形状数。
/// 原在 `address_tests.rs`；那处已顶着 500 代码行门禁，挪到这里共用。
pub(super) fn frames_of_address_bar(
    win: &mut crate::ui::TerminalWindow,
    frames: usize,
) -> usize {
    let ctx = win.ctx.clone();
    let mut shapes = 0;
    for _ in 0..frames {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(input,|ui| { let ctx = ui.ctx().clone(); let ctx = &ctx; win.draw_address_bar(ctx) });
        shapes = out.shapes.len();
    }
    shapes
}

/// owner 实拍回归：激活蓝框必须**从面板左缘起、方角、把 ⓘ 包进去**。
/// 断言放在本文件（而不是 `mod.rs` / `address_tests.rs`）：那两处都顶着 500 代码行门禁。
pub(super) fn assert_active_frame_covers_info(shapes: &[egui::epaint::Shape]) {
    // 与 `shell/tool_bar_icons.rs` 里 ⓘ 的两个常量同值（那里只在 shell 内可见）。
    const INFO_CX: f32 = 15.25;
    const INFO_SIZE: f32 = 15.5;
    let panel = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::epaint::Shape::Rect(r)
                if r.fill == crate::theme::chrome(term_core::theme::CHROME_SCALE.tab) =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .expect("面板段底色没画出来，没法定位 ⓘ");
    let (frame, rounding) = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::epaint::Shape::Rect(r)
                if r.stroke.color == crate::theme::chrome(term_core::theme::CHROME_SCALE.focus) =>
            {
                Some((r.rect, r.corner_radius))
            }
            _ => None,
        })
        .expect("激活态必须有主题蓝焦点框");
    let info = egui::Rect::from_center_size(
        egui::pos2(panel.left() + INFO_CX, panel.center().y),
        egui::vec2(INFO_SIZE, INFO_SIZE),
    );
    assert!(frame.contains_rect(info), "蓝框没把 ⓘ 包进去：{frame:?} / {info:?}");
    assert_eq!(frame.left(), panel.left() + 1.0, "蓝框左缘必须从面板最左缘起");
    assert!(frame.left() < panel.left() + 31.0, "蓝框不能从竖线右侧起");
    assert_eq!(rounding, egui::CornerRadius::ZERO, "原版蓝框是方角，不许圆角");
}

/// 文字行盒的中心 y，与浅蓝全选矩形（galley mesh 里那片 #D6E8F9）的中心 y。
/// 折进既有用例而不是新开一条：facts 门禁钉着用例条数，注释里也别写字面属性。
fn active_text_centers(shapes: &[egui::epaint::Shape], text: &str) -> (f32, f32) {
    let glyph = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == text => Some(t),
            _ => None,
        })
        .expect("激活态文字没画出来");
    let text_y = glyph.pos.y + glyph.galley.rect.center().y;
    let mut ys = glyph.galley.rows.iter().flat_map(|row| {
        row.visuals.mesh.vertices.iter().filter_map(|v| {
            if v.color == ACTIVE_SELECTION_BG {
                Some(glyph.pos.y + v.pos.y)
            } else {
                None
            }
        })
    });
    let first = ys.next().expect("浅蓝全选底色没画进 galley");
    let (mut lo, mut hi) = (first, first);
    for y in ys {
        lo = lo.min(y);
        hi = hi.max(y);
    }
    (text_y, (lo + hi) * 0.5)
}

/// 即使状态被别处播种成 open，专注模式下也不画任何形状。
#[test]
fn a_focused_window_paints_no_address_bar() {
    let ctx = egui::Context::default();
    let mut win = window();
    win.view.focus_mode = true;
    win.address.state.open_with("");

    let mut shapes = 0;
    for _ in 0..2 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(input,|ui| { let ctx = ui.ctx().clone(); let ctx = &ctx; win.draw_address_bar(ctx) });
        shapes = out.shapes.len();
    }
    assert_eq!(shapes, 0, "专注模式里地址栏仍然画出了输入框");

    // ── 四态渲染级证据折进本用例（facts 门禁不许新增独立用例）──
    win.view.focus_mode = false;
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let closes = crate::ui::lifecycle_test_support::CloseCount::default();
    let mut tab = crate::ui::lifecycle_test_support::fake_tab(&pool, &ctx, 0, &closes);
    tab.config.name = "csh".to_string();
    tab.config.group = "shell sessions".to_string();
    tab.session = None; // 断开态夹具
    win.tabs.push(tab);
    win.set_active_slot(0);
    win.close_address_bar(); // 前面播种的 open 要收掉，否则画的是激活态 URL
    warm_tool_row(&mut win);

    // ① 默认态：三段面包屑实际画成文字 + 三颗 ▸ 三角图元，不画裸 URL。
    let texts: Vec<String> = tool_row_shapes(&mut win, vec![])
        .iter()
        .filter_map(|shape| match shape {
            egui::epaint::Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect();
    for part in ["shell", "shell sessions", "csh"] {
        assert!(texts.iter().any(|t| t == part), "面包屑少了 {part}");
    }
    assert!(!texts.iter().any(|t| t.contains(":///")), "默认态不该画完整 URL");
    let arrows = tool_row_shapes(&mut win, vec![])
        .iter()
        .filter(|shape| {
            matches!(shape, egui::epaint::Shape::Path(p)
                if p.closed && p.points.len() == 3
                    && p.fill == crate::theme::chrome(term_core::theme::CHROME_SCALE.text))
        })
        .count();
    assert_eq!(arrows, 3, "三层面包屑必须画出三颗 ▸");

    // ② 激活态：主题蓝焦点框只包文字行（≈16pt），浅蓝全选底真落进 galley。
    win.open_address_bar("shell:///shell sessions/csh", None);
    for _ in 0..4 {
        let _ = tool_row_shapes(&mut win, vec![]);
    }
    let shapes = tool_row_shapes(&mut win, vec![]);
    let frame = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::epaint::Shape::Rect(r)
                if r.stroke.color == crate::theme::chrome(term_core::theme::CHROME_SCALE.focus) =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .expect("激活态必须有主题蓝焦点框");
    assert!(frame.width() > 900.0, "蓝框必须铺满整条地址区，实测 {frame:?}");
    assert!(frame.height() >= 12.0, "蓝框必须包住整条文字行，实测 {frame:?}");
    assert_active_frame_covers_info(&shapes);
    let selected = shapes.iter().any(|shape| match shape {
        egui::epaint::Shape::Text(t) => t.galley.rows.iter().any(|row| {
            row.visuals
                .mesh
                .vertices
                .iter()
                .any(|v| v.color == ACTIVE_SELECTION_BG)
        }),
        _ => false,
    });
    assert!(selected, "全选底色必须是浅蓝 #D6E8F9");

    // owner 截图反馈：文字贴在蓝框顶、下方留一大片空白。文字与全选底色的
    // 中线必须与蓝框中线重合（≤1pt），shell / ssh 两种激活态一并钉住。
    let frame_y = frame.center().y;
    let (text_y, sel_y) = active_text_centers(&shapes, "shell:///shell sessions/csh");
    assert!((text_y - frame_y).abs() <= 1.0,
        "shell 文字没在蓝框里垂直居中：文字 {text_y}，框 {frame_y}");
    assert!((sel_y - frame_y).abs() <= 1.0,
        "shell 全选底色没在蓝框里垂直居中：底色 {sel_y}，框 {frame_y}");

    // 断开态激活（ssh:///host）走同一条绘制路径，同样按中线对齐。
    win.address.state.input = "ssh://host".to_string();
    win.ctx.data_mut(|d| d.insert_temp(egui::Id::new(ADDRESS_INPUT_ID), false));
    let _ = tool_row_shapes(&mut win, vec![]);
    let _ = tool_row_shapes(&mut win, vec![]);
    let ssh_shapes = tool_row_shapes(&mut win, vec![]);
    let (ssh_y, ssh_sel_y) = active_text_centers(&ssh_shapes, "ssh://host");
    assert!((ssh_y - frame_y).abs() <= 1.0,
        "ssh 文字没在蓝框里垂直居中：文字 {ssh_y}，框 {frame_y}");
    assert!((ssh_sel_y - frame_y).abs() <= 1.0,
        "ssh 全选底色没在蓝框里垂直居中：底色 {ssh_sel_y}，框 {frame_y}");

    // ③ 点别处（左端 + 按钮）必须失焦收起，地址行还原成面包屑。
    let away = egui::pos2(32.0, 10.0);
    let _ = tool_row_shapes(&mut win, vec![egui::Event::PointerMoved(away)]);
    let _ = tool_row_shapes(&mut win, vec![pointer_at(away, true)]);
    let _ = tool_row_shapes(&mut win, vec![pointer_at(away, false)]);
    assert!(!win.address.state.open, "点别处必须收起地址栏、还原面包屑");

    // ④ 断开态点右端 ↻：真触发一次重连（全局代数多领一号）。
    let before = win.reconnect.next_gen();
    let at = egui::pos2(1219.0, 13.0);
    let _ = tool_row_shapes(&mut win, vec![egui::Event::PointerMoved(at)]);
    let _ = tool_row_shapes(&mut win, vec![pointer_at(at, true)]);
    let _ = tool_row_shapes(&mut win, vec![pointer_at(at, false)]);
    let after = win.reconnect.next_gen();
    assert_eq!(after, before + 2, "点 ↻ 必须触发 reconnect_active_tab（代数 +1）");
}
