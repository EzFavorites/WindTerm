use super::*;
use crate::ui::lifecycle_test_support::{fake_tab, window_with, CloseCount};
use crate::ui::dialogs::triggers::model::{Rule, UiAction, Channel};

/// 真实的每帧调用形态：`log_note` 长期非空（旧值一直在），但传给 poll 的
/// 是本帧新建的空缓冲，帧末再交回窗口。若照旧把 `&mut self.log_note`
/// 当局部缓冲传进去，`note.is_none()` 恒 false，转义错误就永远丢失。
#[test]
fn an_escape_error_is_reported_with_a_nonempty_window_note_in_the_real_frame_shape() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let closes = CloseCount::default();
    let tab = fake_tab(&pool, &ctx, 0, &closes);
    let mut win = window_with(pool, &ctx, vec![tab]);
    win.log_note = Some("上一帧：配置已保存".into());

    let mut rule = Rule::default();
    rule.id = "bad-escape".into();
    rule.enabled = true;
    rule.on = Channel::BeforeConnect;
    rule.actions = vec![UiAction::SendText(r"\x0".into())];
    win.triggers = vec![rule];
    // 与真实帧一样先把窗口规则装进标签的求值器：draw 里由
    // `Tab::poll_with_policy` 每帧 reload，生命周期事件才看得到新规则。
    let core: Vec<_> = win
        .triggers
        .iter()
        .map(|r| {
            crate::ui::dialogs::triggers::model::ViewRule::to_core(r)
                .expect("测试规则的模式有效")
        })
        .collect();
    win.tabs[0].triggers.reload(&core);
    win.lifecycle_events
        .lock()
        .expect("事件队列")
        .push(term_core::automation::Lifecycle::BeforeConnect);

    // 与 `mod.rs::draw` 同一形态：poll 只排队意图，帧末还要 drain 才落地。
    let mut note = None;
    let mut cmds = Vec::new();
    crate::ui::lifecycle_events::poll(&mut win, 100, &mut cmds, &mut note);
    crate::ui::trigger_intents::drain(&mut win, &mut cmds, &mut note);
    win.commit_note(note.take());

    let reported = win.log_note.as_deref().expect("错误不能被旧提示吃掉");
    assert!(reported.contains("转义写错"), "note={reported:?}");
    assert!(reported.contains("\\x 需要两位十六进制"), "note={reported:?}");
    assert!(
        win.error_notice_text().is_some_and(|t| t.contains("转义写错")),
        "错误类还要走前景通道"
    );
}

/// 错误类提示用前景 Notice 独立存活：普通提示写进单槽 `log_note` 不会
/// 把它冲掉（「请重做」被复制 / 模式切换吃掉的那一路）。
#[test]
fn an_error_notice_outlives_ordinary_notes_in_the_single_slot() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let closes = CloseCount::default();
    let mut win = window_with(pool.clone(), &ctx, vec![fake_tab(&pool, &ctx, 0, &closes)]);

    win.commit_note(Some("请重新打开设置页再试一次".into()));
    // 普通提示同一帧后到，只覆盖状态栏那条单槽。
    win.log_note = Some("已复制".into());
    assert_eq!(win.log_note.as_deref(), Some("已复制"));
    assert_eq!(
        win.error_notice_text(),
        Some("请重新打开设置页再试一次"),
        "前景错误提示不能被普通提示冲掉"
    );
    // 同一句不重复抬：点 × 之后下一帧不该自己长回来。
    win.raise_error_notice("请重新打开设置页再试一次");
    win.notice = None;
    win.commit_note(None);
    assert!(win.notice.is_none());
}

/// 两条错误先后落地（帧首 / 帧末）时合并文本，谁也别吃掉谁：单槽
/// `log_note` 与前景 Notice 两处都要能同时看到两条。
#[test]
fn two_error_notes_are_merged_instead_of_replacing_each_other() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let closes = CloseCount::default();
    let mut win = window_with(pool.clone(), &ctx, vec![fake_tab(&pool, &ctx, 0, &closes)]);

    win.commit_note(Some("帧首：偏好写盘冲突".into()));
    win.commit_note(Some("帧末：转义写错 \\x0".into()));

    let merged = win
        .error_notice_text()
        .expect("两条错误都要留在前景条")
        .to_string();
    assert!(merged.contains("帧首：偏好写盘冲突"), "帧首被吃掉：{merged:?}");
    assert!(merged.contains("帧末：转义写错"), "帧末被吃掉：{merged:?}");
    let log = win.log_note.as_deref().expect("单槽也要拼起来");
    assert!(log.contains("帧首") && log.contains("帧末"), "log_note={log:?}");
    // 同一句重复抬不叠加；点 × 之后也不该自己长回来。
    win.raise_error_notice("帧末：转义写错 \\x0");
    assert_eq!(
        win.error_notice_text().map(str::to_string),
        Some(merged.clone())
    );
}

/// 跨函数复核：帧首 `sync_prefs_rev` 的写盘错误与帧末 `poll` 的转义错误
/// 都经 `commit_note`，合并后前景条、状态栏、单槽三处都同时可见。
#[test]
fn a_frame_head_save_error_and_a_frame_end_poll_error_are_both_visible() {
    crate::ui::lifecycle_test_support::with_temp_profile(|| {
        let ctx = egui::Context::default();
        let pool = std::sync::Arc::new(term_session::SessionPool::new());
        let closes = CloseCount::default();
        let mut win = window_with(pool.clone(), &ctx, vec![fake_tab(&pool, &ctx, 0, &closes)]);
        let _ = crate::ui::dialogs::shortcuts::take_startup_migration_notice();

        // 帧首：真实写盘冲突，交给 sync_prefs_rev 抬到窗口。
        let mut prefs = term_profile::prefs::Prefs::default();
        prefs.language = "en".into();
        assert!(term_profile::prefs::save(&prefs));
        let path = term_paths::profile_dir()
            .expect("临时 profile 目录")
            .join(term_profile::prefs::PREFS_FILE);
        std::fs::write(&path, r#"{"language":"zh-CN"}"#).expect("伪造外部改动");
        prefs.font_size = 20.0;
        assert!(!term_profile::prefs::save(&prefs));
        win.sync_prefs_rev(&ctx);
        assert!(
            win.error_notice_text()
                .is_some_and(|t| t.contains("请重新打开设置页")),
            "帧首错误要先上屏"
        );

        // 帧末：lifecycle poll 的转义错误攒进本帧局部缓冲，再交回窗口。
        let mut rule = Rule::default();
        rule.id = "frame-end-escape".into();
        rule.enabled = true;
        rule.on = Channel::BeforeConnect;
        rule.actions = vec![UiAction::SendText(r"\x0".into())];
        win.triggers = vec![rule];
        let core: Vec<_> = win
            .triggers
            .iter()
            .map(|r| {
                crate::ui::dialogs::triggers::model::ViewRule::to_core(r)
                    .expect("测试规则的模式有效")
            })
            .collect();
        win.tabs[0].triggers.reload(&core);
        win.lifecycle_events
            .lock()
            .expect("事件队列")
            .push(term_core::automation::Lifecycle::BeforeConnect);
        let mut note = None;
        let mut cmds = Vec::new();
        crate::ui::lifecycle_events::poll(&mut win, 100, &mut cmds, &mut note);
        crate::ui::trigger_intents::drain(&mut win, &mut cmds, &mut note);
        win.commit_note(note.take());

        let merged = win
            .error_notice_text()
            .expect("两帧两条错误都要在前景条")
            .to_string();
        assert!(
            merged.contains("请重新打开设置页"),
            "帧首错误被帧末吃掉：{merged:?}"
        );
        assert!(merged.contains("转义写错"), "帧末错误被吃掉：{merged:?}");
        let rendered = win.status_text();
        assert!(
            rendered.contains("请重新打开设置页"),
            "状态栏也要念出帧首错误：{rendered:?}"
        );
        assert!(
            rendered.contains("转义写错"),
            "状态栏也要念出帧末错误：{rendered:?}"
        );
        let log = win.log_note.as_deref().expect("单槽也要拼起来");
        assert!(
            log.contains("请重新打开设置页") && log.contains("转义写错"),
            "log_note={log:?}"
        );
    });
}

/// 语义坑：**一帧画好了不等于没出过错**。错一次、之后全好是最常见的情形，
/// 也正是最容易变成「什么都没发生过」的情形——所以提示条只能由用户点 × 撤掉。
#[test]
fn a_panicking_frame_leaves_a_notice_that_outlives_good_frames() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());
    assert!(win.notice.is_none(), "出厂窗口不该有话说");

    win.note_ui_panic(&ctx, "boom");
    assert!(win.notice.is_some(), "崩了一帧就该有提示条");
    assert_eq!(win.frame_panics, 1);

    win.note_frame_ok();
    assert_eq!(win.frame_panics, 0, "连续计数要清零（重绘退避据此判断）");
    assert!(win.notice.is_some(), "好的一帧不能把出过错的痕迹抹掉");
}

/// 两条提示的措辞各说各的事：恢复提示要给「多久以前」，错误提示要给「第几次」；
/// 超长的 panic 文本要截断，否则提示条会横穿整个窗口。
#[test]
fn the_two_notices_say_different_things_and_long_reasons_are_clipped() {
    let recovered = Notice::recovered(Some(1_000), 1_090);
    assert_eq!(recovered.kind, NoticeKind::Recovered);
    assert!(recovered.text.contains("90 秒"), "要说清多久以前：{}", recovered.text);
    assert!(recovered.text.contains("未正常退出"));

    let long = "x".repeat(500);
    let panicked = Notice::ui_panic(3, &long);
    assert_eq!(panicked.kind, NoticeKind::UiPanic);
    assert!(panicked.text.contains("第 3 次"));
    assert!(panicked.text.ends_with('…'), "超长原因必须截断：{}", panicked.text);
    assert!(panicked.text.chars().count() < 140);
    // 未超长的原因一个字都不该丢。
    assert!(Notice::ui_panic(1, "short").text.contains("short"));

    // 断开态顶部提示带是**另一种语义**：常驻、可点、文案明说回车重连。
    // 标题此时仍只是 `zsh`，所以「怎么重连」只能由这条带说出来。
    let banner = DisconnectBanner::new(Lang::Zh);
    assert_eq!(banner.line1, "远程主机已关闭连接");
    assert!(banner.line2.contains("回车重连"), "文案：{}", banner.line2);
    let en = DisconnectBanner::new(Lang::En);
    assert_eq!(en.line1, "The remote host closed the connection");
    assert!(
        en.line2.contains("press Enter to reconnect"),
        "英文原句要保留：{}",
        en.line2
    );
    // 回车只消费一次：重连按下后终端不能再收到同一个键。
    let ctx = egui::Context::default();
    ctx.input_mut(|i| {
        i.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
    });
    assert!(take_reconnect_key(&ctx));
    assert!(!take_reconnect_key(&ctx), "同一个 Enter 不能被吃两次");

    // 状态源只看活动标签：活着时没有带，断开后下一帧就有，连上自然消失。
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = window_with(pool.clone(), &ctx, vec![fake_tab(&pool, &ctx, 0, &CloseCount::default())]);
    assert!(!win.active_tab_disconnected());
    win.tabs[0].close();
    assert!(win.active_tab_disconnected(), "断开的活动标签要有顶部提示");

    // 明确单测（与真实帧同一个入口）：连接态按 Enter 不触发 reconnect，
    // 断开态按 Enter 才触发；连着的那一帧 Enter 必须完整留给 PTY。
    let mut win = window_with(pool.clone(), &ctx, vec![fake_tab(&pool, &ctx, 1, &CloseCount::default())]);
    let baseline = win.reconnect.next_gen();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 768.0));
    let enter = || egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    let frame = |ctx: &egui::Context, win: &mut TerminalWindow| { let _ = ctx.run_ui(
        egui::RawInput { screen_rect: Some(screen), events: vec![enter()], ..Default::default() },|ui| { win.draw_disconnect_banner(ui) }); };
    frame(&ctx, &mut win);
    assert!(take_reconnect_key(&ctx), "已连接时 Enter 必须原样送进 PTY（\\r）");
    assert!(!win.reconnect.stale(baseline), "已连接时按 Enter 绝不触发 reconnect");
    win.tabs[0].close();
    frame(&ctx, &mut win);
    assert!(!take_reconnect_key(&ctx), "断开态 Enter 才被重连入口消费");
    assert!(win.reconnect.stale(baseline), "只有断开态按 Enter 才触发 reconnect");

    // 1:1 版式钉在同一用例里（facts 门禁不许新增独立用例）：
    // 三区等距、垂直中线一致、右端关闭贴内容右沿。
    let content = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, DISCONNECT_BANNER_H));
    let (icon, text, close) = banner_zones(content);
    assert_eq!(icon.min.x, content.min.x, "左 icon 贴内容左沿");
    assert!((icon.max.x + BANNER_GAP - text.min.x).abs() < 0.01, "左 icon → 文字的间距");
    assert!((text.max.x + BANNER_GAP - close.min.x).abs() < 0.01, "文字 → 右关闭的间距");
    assert_eq!(close.max.x, content.max.x, "右端关闭必须贴内容右沿，不能跟在文字后");
    assert!((icon.center().y - text.center().y).abs() < 0.01, "三区垂直居中");
    assert!((close.center().y - text.center().y).abs() < 0.01, "三区垂直居中");

    // 渲染判据：背景=终端底色，外框=1px 灰细线，关闭 × 的图元落在最右区。
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
    let input = || egui::RawInput { screen_rect: Some(screen), ..Default::default() };
    let _ = ctx.run_ui(input(),|ui| { let _ = paint_disconnect_banner(ui, &en); });
    let out = ctx.run_ui(input(),|ui| { let _ = paint_disconnect_banner(ui, &en); });
    let frame = out
        .shapes
        .iter()
        .find_map(|c| match &c.shape {
            egui::Shape::Rect(r) if r.rect.width() >= screen.width() - 1.0 => Some(r),
            _ => None,
        })
        .expect("断开提示带应铺满窗口宽度");
    assert_eq!(frame.fill, crate::theme::chrome(CHROME_SCALE.dialog), "背景与终端底色一致");
    let border = out
        .shapes
        .iter()
        .find_map(|c| match &c.shape {
            egui::Shape::Rect(r) if r.stroke.color == crate::theme::chrome(CHROME_SCALE.border) => Some(r),
            _ => None,
        })
        .expect("断开提示带应有外框描边");
    assert_eq!(border.stroke.width, 1.0, "外框为 1px 细线");
    assert_eq!(border.rect, frame.rect.shrink(1.0), "外框贴提示带内沿一圈");
    let close_zone = banner_zones(egui::Rect::from_min_max(
        egui::pos2(frame.rect.min.x + BANNER_PAD_X, frame.rect.min.y),
        egui::pos2(frame.rect.max.x - BANNER_PAD_X, frame.rect.max.y),
    )).2;
    let close_x = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Path(path)
                if path.stroke.color
                    == egui::epaint::ColorMode::Solid(crate::theme::chrome(CHROME_SCALE.icon)) =>
            {
                Some(path.points.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max))
            }
            _ => None,
        })
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(close_x.is_finite(), "右端关闭 × 应画出灰色图元");
    assert!(
        (close_x - close_zone.center().x).abs() <= BANNER_CLOSE,
        "关闭 × 图元必须落在最右区：x={close_x}，区={close_zone:?}"
    );
    assert!(
        screen.max.x - close_x <= BANNER_PAD_X + BANNER_CLOSE,
        "关闭 × 必须靠右边缘：x={close_x}"
    );
}
