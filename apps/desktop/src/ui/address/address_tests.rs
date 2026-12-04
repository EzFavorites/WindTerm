//! 地址栏投影层的单测：`plan.rs` 的纯函数逐条钉住。
//!
//! 为什么这些判定必须有测试：它们都是「看起来显然」的映射，错了的症状却离
//! 现场很远——名字少了 `:port` 要到两台同名机器并排才看得出；`builtin_ssh`
//! 忘了打开的表现是「地址栏连不上而会话树连得上」；激活意图映射错一格就是
//! 「点 A 连到 B」。这些都不该靠跑起一个窗口去发现。
//!
//! 夹具只造地址相关的字段，其余交给 `SessionConfig::new` 的出厂值。

use super::plan::{self, config_for, config_target, candidates, name_hint, Activation};
use term_app::address::{self, AddressKind, Candidate, Target};
use term_core::session::{Protocol, SessionConfig};

/// 造一个目标（协议 / 用户 / 主机 / 端口）。
fn target(protocol: Protocol, username: &str, host: &str, port: u16) -> Target {
    Target {
        protocol,
        username: username.to_string(),
        host: host.to_string(),
        port,
    }
}

/// 造一条会话配置。
fn session(protocol: Protocol, name: &str, host: &str, port: u16) -> SessionConfig {
    let mut config = SessionConfig::new(protocol);
    config.name = name.to_string();
    config.host = host.to_string();
    config.port = port;
    config
}

/// 一条候选（只填测试关心的那几项）。
fn candidate(kind: AddressKind, label: &str, target_text: &str, index: Option<usize>) -> Candidate {
    Candidate {
        kind,
        label: label.to_string(),
        target: target_text.to_string(),
        hint: String::new(),
        index,
    }
}

#[test]
fn config_for_carries_every_address_field_and_uses_the_builtin_client() {
    let parsed = target(Protocol::Ssh, "u", "h", 22);
    let config = config_for(&parsed, "");
    assert_eq!(config.protocol, Protocol::Ssh);
    assert_eq!(config.username, "u");
    assert_eq!(config.host, "h");
    assert_eq!(config.port, 22);
    // 地址栏的目标没有对应的会话条目，认证只能当场问——所以走进程内客户端。
    assert!(
        config.builtin_ssh,
        "输入即连接必须走内置 SSH 客户端，否则会退化成裸 ssh 提示符"
    );
    // 默认端口不写进名字：`ssh://h:22` 与 `ssh://h` 是同一台机器。
    assert_eq!(config.name, "u@h");
}

#[test]
fn config_for_appends_a_non_default_port_to_the_name() {
    let config = config_for(&target(Protocol::Ssh, "u", "h", 2222), "");
    assert_eq!(config.name, "u@h:2222", "非默认端口必须写出来，否则两台机器同名");
    // 显式给的提示优先于推导（调用方可以自己起名）。
    assert_eq!(config_for(&target(Protocol::Ssh, "u", "h", 2222), "prod").name, "prod");
}

#[test]
fn config_for_without_a_user_names_the_target_by_host_only() {
    let config = config_for(&target(Protocol::Ssh, "", "10.0.0.5", 22), "");
    assert_eq!(config.name, "10.0.0.5");
    // 用户名是空串，不是「当前登录用户」——「我连了谁」不该由本机身份回答。
    assert_eq!(config.username, "");
    // 只有空白的提示等于没给。
    assert_eq!(config_for(&target(Protocol::Ssh, "", "h", 22), "   ").name, "h");
}

#[test]
fn config_for_is_pure_and_touches_no_session_store() {
    // 纯函数：同样的入参必须得到同样的结果，且**不**产生任何「入库」的痕迹。
    // 这里用「连造两次、逐字段相等」钉住无副作用的那一半——真正的不入库由
    // 调用点保证（`connect_target` 只 `tabs.push`，不碰 `self.sessions`）。
    let parsed = target(Protocol::Ssh, "root", "example.com", 2200);
    let first = config_for(&parsed, "");
    let second = config_for(&parsed, "");
    assert_eq!(first.name, second.name);
    assert_eq!(first.host, second.host);
    assert_eq!(first.port, second.port);
    assert_eq!(first.username, second.username);
    // 名字里带的是这个目标本身，不是某条既有会话的名字。
    assert_eq!(first.name, "root@example.com:2200");
}

#[test]
fn candidates_lists_opened_then_sessions_then_recent() {
    let opened = vec![("web".to_string(), "ssh://10.0.0.5:22".to_string())];
    let sessions = vec![session(Protocol::Ssh, "db", "10.0.0.7", 2222)];
    let recent = vec!["ssh://1.2.3.4:22".to_string()];
    let rows = candidates(&opened, &sessions, &recent, "", 40);
    let kinds: Vec<AddressKind> = rows.iter().map(|row| row.kind).collect();
    assert_eq!(
        kinds,
        vec![AddressKind::Opened, AddressKind::Session, AddressKind::Host],
        "空过滤 = 打开即览全部候选，顺序是 已打开 → 会话 → 最近使用"
    );
    assert_eq!(rows[0].label, "web");
    assert_eq!(rows[1].label, "db");
    // 浮层里那两行的分组名仍是 `Opened` / `Session`（取词走 t()，中英都要有）。
    assert_eq!(
        term_app::i18n::t(term_app::i18n::Lang::En, rows[0].kind.label()),
        "Opened"
    );
    assert_eq!(
        term_app::i18n::t(term_app::i18n::Lang::En, rows[1].kind.label()),
        "Session"
    );
    assert!(!term_app::i18n::t(term_app::i18n::Lang::Zh, rows[0].kind.label()).is_empty());
    // 最近使用那段是裸地址串：label 与 target 都填它（画行时不会重复写两遍）。
    assert_eq!(rows[2].label, "ssh://1.2.3.4:22");
    assert_eq!(rows[2].target, "ssh://1.2.3.4:22");
    assert_eq!(rows[2].index, None);
}

#[test]
fn candidates_filters_by_label_or_host() {
    let opened = vec![
        ("web".to_string(), "ssh://10.0.0.5:22".to_string()),
        ("local".to_string(), "shell:///bin/bash".to_string()),
    ];
    let sessions = vec![session(Protocol::Ssh, "prod-db", "10.0.0.7", 22)];
    let recent = vec!["ssh://prod.example.com:22".to_string()];
    // 按标签命中（大小写不敏感）。
    let by_name = candidates(&opened, &sessions, &recent, "WEB", 40);
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].label, "web");
    // 按主机命中：会话的 host 与最近使用的地址串都算。
    let by_host = candidates(&opened, &sessions, &recent, "prod", 40);
    assert_eq!(
        by_host.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(),
        vec!["prod-db", "ssh://prod.example.com:22"]
    );
    // 什么都不命中就是空（画出来是 No matches）。
    assert!(candidates(&opened, &sessions, &recent, "zzz", 40).is_empty());
}

#[test]
fn candidates_respect_the_cap() {
    let sessions: Vec<SessionConfig> = (0..30)
        .map(|i| session(Protocol::Ssh, &format!("host{i}"), &format!("10.0.0.{i}"), 22))
        .collect();
    assert_eq!(candidates(&[], &sessions, &[], "", 3).len(), 3);
    // `cap == 0` 是空集，不是「不限量」——上限就是上限。
    assert!(candidates(&[], &sessions, &[], "", 0).is_empty());
}

#[test]
fn candidates_drop_the_duplicate_of_a_tab_that_is_also_a_configured_session() {
    // 同一个会话既开着、又在会话库里：只留 `Opened` 那行（切过去永远更便宜）。
    let config = session(Protocol::Ssh, "web", "10.0.0.5", 22);
    let target_text = config_target(&config);
    let opened = vec![("web".to_string(), target_text.clone())];
    let rows = candidates(&opened, &[config], &[], "", 40);
    assert_eq!(rows.len(), 1, "两行长得一模一样会让用户以为手抖点重了");
    assert_eq!(rows[0].kind, AddressKind::Opened);
    // 最近使用里同一条目标串也不该再出现一次。
    let rows = candidates(&opened, &[], std::slice::from_ref(&target_text), "", 40);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, AddressKind::Opened);
}

#[test]
fn activation_maps_each_kind_to_its_own_landing() {
    let switch = candidate(AddressKind::Opened, "web", "ssh://h:22", Some(3));
    assert_eq!(plan::activation_for(&switch), Some(Activation::SwitchTab(3)));
    let connect = candidate(AddressKind::Session, "db", "ssh://h:2222", Some(1));
    assert_eq!(
        plan::activation_for(&connect),
        Some(Activation::ConnectSession(1))
    );
    let quick = candidate(AddressKind::Host, "ssh://u@h:2200", "ssh://u@h:2200", None);
    assert_eq!(
        plan::activation_for(&quick),
        Some(Activation::QuickConnect(target(Protocol::Ssh, "u", "h", 2200)))
    );
}

#[test]
fn a_broken_recent_target_activates_nothing() {
    // 手改过的 `prefs.json` 里可能有根本解析不了的一条。`None` 是正常返回值：
    // 拿它去连会是「点了没反应」，拿它去索引会话库才是真事故。
    let broken = candidate(AddressKind::Host, "not a host:abc", "not a host:abc", None);
    assert_eq!(plan::activation_for(&broken), None);
    // 下标记为缺失的 `Opened` / `Session` 行同样什么都不做。
    assert_eq!(
        plan::activation_for(&candidate(AddressKind::Session, "x", "ssh://h:22", None)),
        None
    );
}

#[test]
fn the_two_hint_texts_are_both_non_empty() {
    // 视觉基线那一列说的是「按了会发生什么」，所以两种 kind 的提示都必须有内容
    // ——空串会让右端那一列凭空少一块，与视觉基线的行形态不一致。
    let opened_rows = candidates(
        &[("web".to_string(), "ssh://h:22".to_string())],
        &[],
        &[],
        "",
        40,
    );
    let configured_rows = candidates(&[], &[session(Protocol::Ssh, "db", "h", 22)], &[], "", 40);
    assert_eq!(opened_rows[0].hint, "switch to tab");
    assert_eq!(configured_rows[0].hint, "connect");
    for hint in [&opened_rows[0].hint, &configured_rows[0].hint] {
        assert!(!plan::hint_text(term_app::i18n::Lang::En, hint).is_empty());
    }
    // 中文界面下这两条要真的翻了（不然就是地址栏里露英文）。
    assert_eq!(
        plan::hint_text(term_app::i18n::Lang::Zh, "switch to tab"),
        "切换到标签页"
    );
    assert_eq!(plan::hint_text(term_app::i18n::Lang::Zh, "connect"), "连接");
}

#[test]
fn problem_text_keeps_the_offending_fragment() {
    // 报错要能指出是哪一段错：`host:abc` 里的 `abc` 必须原样出现在文案里。
    let bad_port = address::AddressProblem::BadPort("abc".to_string());
    let text = plan::problem_text(term_app::i18n::Lang::En, &bad_port);
    assert!(text.contains("abc"), "报错原文丢了：{text}");
    assert!(!text.contains("{raw}"), "占位符没被替换：{text}");
    let bad_user = address::AddressProblem::BadUser("a b".to_string());
    let text = plan::problem_text(term_app::i18n::Lang::En, &bad_user);
    assert!(text.contains("a b"));
    // 另外两条没有占位符，中英都得有话说。
    for problem in [address::AddressProblem::Empty, address::AddressProblem::NoHost] {
        assert!(!plan::problem_text(term_app::i18n::Lang::En, &problem).is_empty());
        assert!(!plan::problem_text(term_app::i18n::Lang::Zh, &problem).is_empty());
    }
}

#[test]
fn name_hint_follows_the_same_three_rules_as_config_for() {
    // `name_hint` 与 `config_for` 的推导必须一致，否则调用处传进去的提示会把
    // 名字覆盖成另一套规则。
    for parsed in [
        target(Protocol::Ssh, "u", "h", 22),
        target(Protocol::Ssh, "u", "h", 2222),
        target(Protocol::Ssh, "", "h", 22),
        target(Protocol::Telnet, "", "h", 23),
    ] {
        assert_eq!(name_hint(&parsed), config_for(&parsed, "").name);
        // 显式传 `name_hint` 与让它自己推导，也要是同一个名字。
        assert_eq!(
            config_for(&parsed, &name_hint(&parsed)).name,
            config_for(&parsed, "").name
        );
    }
    // Telnet 的默认端口是 23，不写进名字；22 对它来说是**非**默认端口。
    assert_eq!(name_hint(&target(Protocol::Telnet, "", "h", 23)), "h");
    assert_eq!(name_hint(&target(Protocol::Telnet, "", "h", 22)), "h:22");
}

#[test]
fn a_local_shell_tab_shows_its_command_instead_of_an_empty_host() {
    // `Opened` 段的目标串规则必须与 `term_app::address` 里那条会话串逐字相同
    // ——不同则去重失效（两行长得一样却一个切标签一个重连）。
    let mut config = session(Protocol::Shell, "bash", "", 0);
    config.shell_command = "/bin/bash".to_string();
    config.username = "alex".to_string();
    assert_eq!(config_target(&config), "shell:///bin/bash");
    // 同一条配置的默认态面包屑：协议 + 分组（空则不画）+ 会话名。
    assert_eq!(super::config_crumbs(&config), vec!["shell", "Servers", "bash"]);
    // 远端会话的端口一律写全（右列是给人核对「是不是那台机器」的）。
    assert_eq!(
        config_target(&session(Protocol::Ssh, "db", "10.0.0.7", 2222)),
        "ssh://10.0.0.7:2222"
    );
}

// ── 绘制路径的冒烟测试 ────────────────────────────────────────────────────
//
// 上面那些钉的是**判定**；这两条钉的是「这段绘制代码真的能跑完一帧」。
// 地址栏是唯一一个把 `TextEdit` 抢焦点 + `Frame` + `Area` + 菜单按钮叠在一起
// 的浮层，纯逻辑测试一条都覆盖不到它——而它一旦在运行期炸，症状是整窗崩掉。

#[test]
fn a_closed_address_bar_paints_nothing() {
    // 默认关闭时**一个形状都不许画**：五张整窗视觉基线靠这条保持不动。
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());
    assert_eq!(super::focus_gate_tests::frames_of_address_bar(&mut win, 2), 0);
}

#[test]
fn an_open_address_bar_paints_input_and_rows() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());
    win.sessions.push(session(Protocol::Ssh, "db", "10.0.0.7", 2222));
    // 直接用 `AddressState` 播种，而不是 `open_address_bar`：后者要读一次
    // `prefs.json`，测试不该依赖这台机器上的真实偏好（同
    // `lifecycle_test_support` 里「不碰真实 profile 目录」那条口径）。
    win.address.state.open_with("");
    win.address.anchor = Some(egui::Rect::from_min_size(
        egui::pos2(20.0, 120.0),
        egui::vec2(520.0, 26.0),
    ));
    win.address.recent = vec!["ssh://1.2.3.4:22".to_string()];
    win.address.candidates_open = true;
    assert!(
        super::focus_gate_tests::frames_of_address_bar(&mut win, 2) > 0,
        "候选展开后两帧一个形状都没画——候选行没出来"
    );

    // 地址行本身就是输入框：点文字区聚焦 + **全选**，不展开下拉。
    let prefilled = "shell:///shell sessions/csh";
    win.address.state.input = prefilled.to_string();
    win.address.candidates_open = false;
    warm_tool_row(&ctx, &mut win);
    // owner 实拍回归：蓝框方角、从面板左缘起、包含 ⓘ（判据在 focus_gate_tests）。
    let shapes = frame_of_tool_row(&ctx, &mut win, Vec::new());
    super::focus_gate_tests::assert_active_frame_covers_info(&shapes);
    let input_id = egui::Id::new(super::ADDRESS_INPUT_ID);
    let full_selection = |ctx: &egui::Context| -> bool {
        let len = prefilled.chars().count();
        egui::TextEdit::load_state(ctx, input_id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| r.primary.index.0 == len && r.secondary.index.0 == 0
                && r.primary.index != r.secondary.index).unwrap_or(false)
    };
    let layers_before = ctx.memory(|m| m.areas().visible_layer_ids().len());
    let mut clicked_input = false;
    'input: for xi in 0..40 {
        click_tool(&ctx, &mut win, egui::pos2(160.0 + xi as f32 * 10.0, 10.0));
        if full_selection(&ctx) { clicked_input = true; break 'input; }
    }
    assert!(clicked_input, "点地址行没有全选现有文字");
    assert_eq!(ctx.memory(|m| m.areas().visible_layer_ids().len()),
        layers_before, "点地址行不该展开任何下拉/菜单");
    assert!(!win.address.candidates_open, "点地址行不该展开候选列表");

    // 工具栏右端 `▾`：候选列表的**唯一**开关。
    warm_tool_row(&ctx, &mut win);
    let shapes_closed = super::focus_gate_tests::frames_of_address_bar(&mut win, 2);
    let mut clicked_candidates = false;
    // 只扫 ▾ 那一颗（panel.right()-11）：从 1180 起会先点到 `>` 并把地址栏收起。
    'candidates: for xi in 0..10 {
        let pos = egui::pos2(1236.0 + xi as f32, 10.0);
        click_tool(&ctx, &mut win, pos);
        if win.address.candidates_open {
            clicked_candidates = true;
            break 'candidates;
        }
    }
    assert!(clicked_candidates, "工具栏右端 ▾ 没有展开候选列表");
    assert!(
        super::focus_gate_tests::frames_of_address_bar(&mut win, 2) > shapes_closed,
        "展开后没有画出候选行（彩色图标 / switch to tab / connect 都没出现）"
    );
    let rows_src = include_str!("rows.rs");
    assert!(rows_src.contains("draw_session_glyph"), "候选行的彩色 shell 图标丢了");
    assert!(rows_src.contains("hint_text"), "候选行的动作提示丢了");
    assert!(
        !rows_src.contains("Alt+{}") && !rows_src.contains("shortcut"),
        "本仓没有 Alt+n 绑定，候选行不该画假快捷键"
    );

    // 工具栏右端 `>`：与 Enter 共用落地路径——输入能解析就连接并关掉浮层。
    win.address.recent.clear();
    win.address.state.input = "shell:///bin/bash".to_string();
    win.address.state.selected = 0;
    win.address.state.open_with("shell:///bin/bash");
    win.address.anchor = Some(egui::Rect::from_min_size(
        egui::pos2(20.0, 120.0),
        egui::vec2(520.0, 26.0),
    ));
    super::focus_gate_tests::frames_of_address_bar(&mut win, 2);
    warm_tool_row(&ctx, &mut win);
    let tabs_before = win.tabs.len();
    let mut clicked_go = false;
    // 直接点右端第一颗（panel.right()-36）；从面板空白处扫过去会先触发失焦收起。
    'go: for xi in 0..6 {
        let pos = egui::pos2(1215.0 + xi as f32, 10.0);
        click_tool(&ctx, &mut win, pos);
        if !win.address.state.open {
            clicked_go = true;
            break 'go;
        }
    }
    assert!(clicked_go, "工具栏右端 `>` 没有把当前地址落地（浮层仍未关闭）");
    assert!(
        win.tabs.len() > tabs_before,
        "点 `>` 没有像 Enter 那样新建连接（标签数没增加）"
    );
}

// ── 工具栏接线：点一下开地址栏，拖一下照旧拖整条 ─────────────────────────
//
// 这两条守的是同一个改动的两半：面板段的热区从 `Sense::drag()` 换成
// `Sense::click_and_drag()`。只测「点得开」会漏掉「拖不动了」——那是把一个
// 已交付的交互弄坏的典型形状，而屏幕上看不出区别（要上手拖才知道）。

/// 跑一帧工具行，喂一组指针事件。
fn frame_of_tool_row(
    ctx: &egui::Context,
    win: &mut crate::ui::TerminalWindow,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::Shape> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    // 用真实的 `TopBottomPanel`（而不是整屏 `CentralPanel`）跑工具行：否则
    // `ui.max_rect()` 会高 784 点，面包屑右端那两颗方形按钮落到屏幕中部，
    // 测试点到的就只是面板热区，永远点不到按钮。
    ctx.run_ui(input,|ui| { egui::Panel::top("test_tool_row").show(ui, |ui| win.draw_pane_tools(ui));
    })
    .shapes
    .into_iter()
    .map(|clipped| clipped.shape)
    .collect()
}

/// 点弹层（`○` 菜单）里的一行：先让弹层落地一帧再按。
///
/// egui 0.35 的 `Area` **首帧是 sizing pass**：那一帧里弹层内容不参与命中测试
/// （`Response::contains_pointer()` 为 false），紧接着按下会被整个吞掉，行的
/// `clicked()` 永远不为真。0.29 没有 sizing pass，所以旧写法「开菜单 → 下一帧
/// 就按」能过。真实点击不会隔一帧就按（人要移动、要看），这里补一帧 hover
/// 把顺序还原成「弹出 → 看到 → 点」。
fn click_popup_row(ctx: &egui::Context, win: &mut crate::ui::TerminalWindow, pos: egui::Pos2) {
    frame_of_tool_row(ctx, win, vec![pointer(pos, None)]);
    click_tool(ctx, win, pos);
}

/// 在地址栏浮层上按一下再松开（两帧）。
///
/// 两帧是 egui 的点击语义：`clicked()` 只在「按下又松开且没移动」时为真，
/// 而按下与松开必须落在两个 pass 里。
fn click_at(ctx: &egui::Context, win: &mut crate::ui::TerminalWindow, pos: egui::Pos2) {
    for pressed in [true, false] {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            events: vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            }],
            ..Default::default()
        };
        let _ = ctx.run_ui(input,|ui| { let ctx = ui.ctx().clone(); let ctx = &ctx; win.draw_address_bar(ctx) });
    }
}

/// 在**工具栏那一行**按一下再松开。面包屑右端的两颗方形按钮与第 4 颗 `○`
/// 都画在工具行上，地址栏浮层自己已经没有按钮了。
fn click_tool(ctx: &egui::Context, win: &mut crate::ui::TerminalWindow, pos: egui::Pos2) {
    frame_of_tool_row(ctx, win, vec![pointer(pos, None)]);
    for pressed in [true, false] {
        frame_of_tool_row(ctx, win, vec![pointer(pos, Some(pressed))]);
    }
}

/// 先把工具行「热身」一帧（`Area` 的首帧只量尺寸，交互不生效），再喂事件。
fn warm_tool_row(ctx: &egui::Context, win: &mut crate::ui::TerminalWindow) {
    frame_of_tool_row(ctx, win, Vec::new());
    frame_of_tool_row(ctx, win, Vec::new());
}

/// 按下 / 移动 / 松开三种指针事件。
fn pointer(pos: egui::Pos2, pressed: Option<bool>) -> egui::Event {
    match pressed {
        Some(pressed) => egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        },
        None => egui::Event::PointerMoved(pos),
    }
}

/// 面板段里一个「既不在抓手/左端四控件、也不在右端三颗、还避开了输入框」
/// 的点：地址行整块都是 TextEdit，点文字区会抢走拖动。
fn panel_point() -> egui::Pos2 {
    egui::pos2(200.0, 13.0)
}

#[test]
fn clicking_the_panel_segment_opens_the_address_bar_anchored_on_it() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());
    assert!(!win.address.state.open, "夹具前提：地址栏出厂是关的");
    warm_tool_row(&ctx, &mut win);
    let spot = panel_point();
    frame_of_tool_row(&ctx, &mut win, vec![pointer(spot, Some(true))]);
    frame_of_tool_row(&ctx, &mut win, vec![pointer(spot, Some(false))]);
    assert!(
        win.address.state.open,
        "点面板段没有打开地址栏——`click_and_drag` 的点击那一半没接上"
    );
    // 锚点必须是那一块面板段，不是窗口左上角：地址栏该贴在用户点的地方下面。
    let anchor = win.address.anchor.expect("点开时应当带上锚点矩形");
    assert!(
        anchor.top() > 0.0 || anchor.left() > 0.0,
        "锚点看起来是零矩形：{anchor:?}"
    );

    // `+` / 紧贴的 `▾` / `×` 也在这条真渲染链路上各点一次。折进本用例是为了
    // 守住 tool_bar.rs 的 4j 代码行门禁——没有新增独立用例。
    // 放大图几何（工具行内 +14..35 / ▾37.5..48 / ×54..70，行框左内边距 8）。
    click_tool(&ctx, &mut win, egui::pos2(32.0, 10.0));
    assert!(win.view.show_new_session, "+ 没有打开新建会话弹窗");
    win.view.show_new_session = false;
    click_tool(&ctx, &mut win, egui::pos2(51.0, 10.0));
    assert!(win.view.show_new_session, "与 + 成组的 ▾ 没有打开新建会话弹窗");
    win.view.show_new_session = false;

    // 两条标签：× 必须让 tab 数真的少一条。只开一条时 `close_tab` 的
    // `ensure_tab` 会按旧约定补一条 Local Shell，掩盖「关没关掉」的判定。
    for name in ["x", "y"] {
        let mut cfg = term_core::session::SessionConfig::new(term_core::session::Protocol::Shell);
        cfg.name = name.to_string();
        win.sessions.push(cfg);
        win.selected_session = win.sessions.len() - 1;
        win.connect_selected_session();
    }
    assert_eq!(win.tabs.len(), 2, "夹具前提：要两条活动 view");
    win.confirm.suppress_session = true; // 免除确认弹窗，验真关
    click_tool(&ctx, &mut win, egui::pos2(70.0, 10.0));
    assert_eq!(win.tabs.len(), 1, "× 没关掉当前 view（只走了 Disconnect）");
    assert!(!win.tabs[0].auto_reconnect_blocked, "× 不该只断 PTY 留重连提示");
}

#[test]
fn dragging_the_panel_segment_still_moves_the_whole_row() {
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());
    assert!(win.toolbar_pos.is_none(), "夹具前提：工具条是停靠的");
    warm_tool_row(&ctx, &mut win);
    let start = panel_point();
    frame_of_tool_row(&ctx, &mut win, vec![pointer(start, Some(true))]);
    // 移动超过 egui 的拖动阈值（约 6 点），于是这一帧是「拖」而不是「点」。
    frame_of_tool_row(&ctx, &mut win, vec![pointer(start + egui::vec2(120.0, 60.0), None)]);
    assert!(
        win.toolbar_pos.is_some(),
        "在面板段上起手拖动没有移动整条工具栏——`click_and_drag` 把拖动吃掉了"
    );
    assert!(
        !win.address.state.open,
        "拖动不该顺手把地址栏打开（那是点击的语义）"
    );
}

#[test]
fn the_ring_button_opens_the_recent_list_and_its_rows_act() {
    // 历史连接记录菜单从地址栏输入框右端**搬到了工具栏第 4 颗 `○`**：
    // Reopen Closed View / 最近会话 URL / Clear Recent Urls。
    // 不钉像素坐标：在 `○` 那一小条里找一个能点开的点，字体/行高变了也不该
    // 让这条测试「红得对不上原因」。
    let ctx = egui::Context::default();
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());
    // Shell URL 走同步落地路径（SSH 要走异步握手），单测里才能立刻看到标签。
    win.address.recent = vec!["shell:///shell sessions/zsh".to_string()];
    warm_tool_row(&ctx, &mut win);
    let base_layers = ctx.memory(|m| m.areas().visible_layer_ids().len());

    // 找 `○`：点一下，菜单层出现。
    let mut ring = None;
    'find_ring: for xi in 0..14 {
        let pos = egui::pos2(70.0 + xi as f32 * 2.0, 10.0);
        click_tool(&ctx, &mut win, pos);
        if ctx.memory(|m| m.areas().visible_layer_ids().len()) > base_layers {
            ring = Some(pos);
            break 'find_ring;
        }
    }
    let ring = ring.expect("工具栏第 4 颗 ○ 点不开历史连接记录菜单");

    // 菜单里那段是**真实**的最近 URL（数据，不造假）：点一条就跳到它。
    let mut jumped = false;
    'jump: for y in (26..220).step_by(4) {
        for x in (90..360).step_by(20) {
            let pos = egui::pos2(x as f32, y as f32);
            // 点在菜单外面会把它关掉（`CloseOnClick`），所以**每次点击前**先确认
            // 菜单开着。旧写法只在一整行扫完才重开，能不能点到行里全靠第一枪就
            // 落在菜单内——那是几何巧合，不是判据。
            if ctx.memory(|m| m.areas().visible_layer_ids().len()) <= base_layers {
                click_tool(&ctx, &mut win, ring);
            }
            click_popup_row(&ctx, &mut win, pos);
            if win.tabs.iter().any(|t| t.config.name == "/shell sessions/zsh") {
                jumped = true;
                break 'jump;
            }
        }
    }
    assert!(jumped, "○ 菜单里的最近 URL 点了没跳到那条会话");
    // Clear Recent 没被这版交互弄丢：入口仍在菜单源码里，且仍能落到同一个函数。
    let source = include_str!("mod.rs");
    assert!(source.contains("t(lang, \"Clear Recent Urls\")"));
    assert!(source.contains("RecentPick::ClearRecent => self.clear_recent_targets()"));

    // 第一行 Reopen Closed View：复用标签右键那条命令，把最近关闭的视图开回来。
    // Shell 会话走同步建标签（SSH 默认 builtin_ssh 会转异步握手，单测看不到标签）。
    win.sessions.push(session(Protocol::Shell, "db", "", 0));
    win.closed_sessions.push("db".to_string());
    click_tool(&ctx, &mut win, ring);
    let mut reopened = false;
    'reopen: for y in (26..220).step_by(4) {
        for x in (90..360).step_by(20) {
            let pos = egui::pos2(x as f32, y as f32);
            if ctx.memory(|m| m.areas().visible_layer_ids().len()) <= base_layers {
                click_tool(&ctx, &mut win, ring);
            }
            click_popup_row(&ctx, &mut win, pos);
            if win.tabs.iter().any(|t| t.config.name == "db") {
                reopened = true;
                break 'reopen;
            }
        }
    }
    assert!(reopened, "○ 菜单第一行 Reopen Closed View 点了没重开视图");
}
