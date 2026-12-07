use super::*;

fn op_new(dir: &str) -> FilerOp {
    FilerOp::NewFolder {
        dir: dir.to_string(),
        name: String::new(),
    }
}

#[test]
fn a_name_with_a_slash_is_refused_before_anything_is_sent() {
    assert!(validate_name("logs").is_ok());
    assert!(validate_name("my logs 2026").is_ok());
    for bad in ["", "   ", ".", "..", "a/b"] {
        assert!(validate_name(bad).is_err(), "{bad:?} 应当被拒");
    }
    // 中文与空格是合法名字——不要顺手把宽字符也拦了。
    assert!(validate_name("日志 备份").is_ok());
}

#[test]
fn the_mode_parser_takes_three_and_four_digits_and_nothing_else() {
    assert_eq!(parse_mode("755"), Ok(0o755));
    assert_eq!(parse_mode("0755"), Ok(0o755));
    assert_eq!(parse_mode(" 644 "), Ok(0o644));
    assert_eq!(parse_mode("0o750"), Ok(0o750));
    for bad in ["", "8", "abc", "7555x", "77777", "0x1f"] {
        assert!(parse_mode(bad).is_err(), "{bad:?} 应当被拒");
    }
}

#[test]
fn joining_keeps_a_single_slash_even_at_the_root() {
    assert_eq!(join_path("/home/deploy", "logs"), "/home/deploy/logs");
    assert_eq!(join_path("/", "logs"), "/logs");
    assert_eq!(join_path("/home/deploy/", "logs"), "/home/deploy/logs");
}

#[test]
fn planning_a_new_folder_turns_the_typed_name_into_one_absolute_path() {
    let op = op_new("/srv/www");
    assert_eq!(
        plan(&op, " logs ").expect("合法名字"),
        OpRequest::Mkdir {
            path: "/srv/www/logs".to_string()
        }
    );
    // 坏名字**不产生请求**——这样调用方就没机会先发出去再报错。
    assert!(plan(&op, "a/b").is_err());
}

#[test]
fn renaming_stays_inside_the_same_directory() {
    let op = FilerOp::Rename {
        from: "/srv/www/old.conf".to_string(),
        name: String::new(),
    };
    assert_eq!(
        plan(&op, "new.conf").expect("合法名字"),
        OpRequest::Rename {
            from: "/srv/www/old.conf".to_string(),
            to: "/srv/www/new.conf".to_string(),
        }
    );
}

#[test]
fn deleting_a_folder_asks_for_remove_dir_and_a_file_for_remove_file() {
    let dir = FilerOp::Delete {
        path: "/srv/emptydir".to_string(),
        is_dir: true,
    };
    let file = FilerOp::Delete {
        path: "/srv/a.txt".to_string(),
        is_dir: false,
    };
    assert_eq!(
        plan(&dir, "").expect("删除不需要输入"),
        OpRequest::RemoveDir {
            path: "/srv/emptydir".to_string()
        }
    );
    assert_eq!(
        plan(&file, "").expect("删除不需要输入"),
        OpRequest::RemoveFile {
            path: "/srv/a.txt".to_string()
        }
    );
    // 两个按钮文案必须不同：「Delete」对文件和空目录做的事不一样，
    // 用户点之前该看得出来（非空目录会被服务端拒，这是有意的）。
    assert!(dir.body().contains("empty folder"));
    assert!(file.body().contains("file"));
}

#[test]
fn every_operation_refreshes_the_directory_it_touched() {
    assert_eq!(
        refresh_dir(&FilerOp::NewFolder {
            dir: "/srv/www".to_string(),
            name: String::new()
        }),
        "/srv/www"
    );
    assert_eq!(
        refresh_dir(&FilerOp::Delete {
            path: "/srv/www/a.txt".to_string(),
            is_dir: false
        }),
        "/srv/www"
    );
    assert_eq!(
        refresh_dir(&FilerOp::DeleteTree {
            path: "/srv/www/tree".to_string()
        }),
        "/srv/www"
    );
}

#[test]
fn copying_a_path_refuses_without_a_session_on_a_read_only_tab_or_with_no_path() {
    assert_eq!(path_to_terminal_blocker("/srv/www", true, false), None);
    assert_eq!(
        path_to_terminal_blocker("/srv/www", false, false),
        Some(PathToTerminalBlock::NoSession)
    );
    assert_eq!(
        path_to_terminal_blocker("/srv/www", true, true),
        Some(PathToTerminalBlock::ReadOnly)
    );
    assert_eq!(
        path_to_terminal_blocker("", true, false),
        Some(PathToTerminalBlock::EmptyPath)
    );
    // 按钮可用态跟「当前会话 + 面板实际数据源」走，不是一律灰、也不是只认 SFTP。
    let base = FilerFooterTargets {
        terminal_writable: true,
        path_nonempty: true,
        local_root: true,
        remote_root: false,
        sync_idle: true,
    };
    assert!(base.copy_enabled(), "本地 shell 的可写 PTY 也能收 F7 路径");
    assert!(!base.sync_enabled(), "本地目录没有远端根，F8 不该亮");
    assert!(FilerFooterTargets { remote_root: true, ..base }.sync_enabled());
    assert!(!FilerFooterTargets { terminal_writable: false, ..base }.copy_enabled());
    assert!(!FilerFooterTargets { path_nonempty: false, ..base }.copy_enabled());
    assert!(!FilerFooterTargets { sync_idle: false, remote_root: true, ..base }.sync_enabled());
    assert!(!FilerFooterTargets { local_root: false, remote_root: true, ..base }.sync_enabled());
}

#[test]
fn the_path_sent_to_the_terminal_is_the_whole_path_without_an_enter() {
    assert_eq!(path_to_terminal_text("/srv/www with space/"), "/srv/www with space/");
    for text in ["/srv/www", "中文目录", "/Users/unique/"] {
        let sent = path_to_terminal_text(text);
        assert!(!sent.contains('\r'), "F7 不替用户按回车：{text:?}");
        assert!(!sent.contains('\n'), "F7 不吐进命令历史：{text:?}");
    }
}

/// 原版底栏 hover 是「功能名 (F7/F8/F9)」的实心 tooltip；2026-12-07 按参考图
/// 1:1 还原，推翻此前「不写键名」的口径。这里钉生产源码的文案与皮肤数据：
/// 三个键名必须按序出现，tooltip 必须是 #333333 实心矩形而不是描边胶囊。
#[test]
fn filer_footer_hover_matches_reference_tooltip() {
    let src = include_str!("filer_ops.rs");
    for key in ["F7", "F8", "F9"] {
        assert!(
            src.contains(&format!("\"{key}\"")),
            "底栏 hover 缺 ({key})：原版截图明确带这个键名"
        );
    }
    assert!(
        src.contains("format!(\"{} ({})\", rows[i].0"),
        "hover 文案必须按原版拼成「功能名 (Fn)」"
    );
    assert_eq!(FOOT_TIP_FILL, egui::Color32::from_rgb(0x33, 0x33, 0x33));
    assert_eq!(FOOT_TIP_ROUNDING, 2.0);
    assert!(
        src.contains("Popup::from_response"),
        "自定义实心 tooltip 必须用 Popup.frame 换皮，不能退回描边胶囊"
    );

    // 原版语义：状态行只有 `N items  <size>`，排序文案不在这条线上。
    let status = filer_footer_status(19, 491, "items");
    assert_eq!(status, "19 items  491 Bytes");
    assert!(!status.to_lowercase().contains("by name"), "状态行多了 by Name");
    let view = include_str!("filer_view.rs");
    assert!(!view.contains("by_word"), "绘制侧不许再把 by 拼进状态行");
    // 这条钉的是「调用纯函数、参数就这三个」，不是 `&` 的字面形态：
    // clippy 的 needless_borrow 会把 `&items_word`（items_word 已是 &str）改成
    // `items_word`，语义不变。两种形态都认，免得下次机械修复又误伤文本断言。
    assert!(
        view.contains("filer_footer_status(count, total, items_word)")
            || view.contains("filer_footer_status(count, total, &items_word)"),
        "状态行必须走原版口径的纯函数"
    );

    // 渲染级几何：宽面板三颗全内联；窄面板收进 `»`，文字与按钮坐标不交叠。
    let text_w = 96.0;
    let (wide, over, limit) = filer_footer_layout(260.0, text_w);
    assert_eq!(wide, vec![0, 1, 2]);
    assert!(!over, "宽面板不该出现 »");
    assert!(limit >= text_w);
    assert!(2.0 + text_w <= 260.0 - FOOT_BTN_PITCH + FOOT_BTN_W / 2.0);
    let (narrow, over, limit) = filer_footer_layout(FOOT_MIN_W, text_w);
    assert_eq!(narrow, vec![0]);
    assert!(over, "窄面板必须有 » 折叠指示");
    assert!(limit >= text_w, "最小宽度仍要放得下整句状态文字");
    // 一颗内联按钮 + 右边一颗 »：按钮占倒数第二格。
    let first_btn_left = FOOT_MIN_W - 2.0 * FOOT_BTN_PITCH + FOOT_BTN_W / 2.0;
    assert!(2.0 + text_w <= first_btn_left, "文字与按钮重叠了");
    let (_, over, _) = filer_footer_layout(FOOT_MIN_W - 40.0, text_w);
    assert!(over, "比最小宽度还窄时也要折叠，不能硬挤");

    // 悬停灰底：宽 16、高底栏减 2pt、与图标同心，颜色/圆角按原版钉死。
    let foot = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(260.0, 20.0));
    let icon = egui::Rect::from_center_size(
        egui::pos2(foot.right() - 27.0, foot.center().y),
        egui::Vec2::splat(FOOT_BTN_W),
    );
    let bg = footer_hover_rect(icon.center(), foot.height());
    assert_eq!(bg.width(), FOOT_BTN_W);
    assert_eq!(bg.height(), foot.height() - 2.0);
    assert_eq!(bg.center(), icon.center());
    assert_eq!(FOOT_HOVER_BG, egui::Color32::from_rgb(0x44, 0x44, 0x44));
    assert_eq!(FOOT_HOVER_ROUNDING, 4.0);

    // 同一条底栏的三颗图标已迁到注册中心：每颗都有生成折线，paint 不会拿到空集合。
    let boxed = egui::Rect::from_center_size(
        egui::Pos2::ZERO,
        egui::Vec2::splat(icons::ICON_12),
    );
    for icon in [Icon::FolderArrow, Icon::MapPin, Icon::MapPinTriple] {
        let lines = icons::polylines(boxed, icon);
        assert!(!lines.is_empty(), "{icon:?} 没有 Lucide 折线");
        assert!(
            lines.iter().all(|line| line.len() >= 2),
            "{icon:?} 会画出空 shape"
        );
    }
}

#[test]
fn filer_chrome_keys_are_translated_with_the_tsv_wording() {
    use term_app::i18n::{t, Lang};
    for (key, zh) in [
        ("Download", "下载"),
        ("Upload To Current Folder", "上传到当前文件夹"),
        ("Sync Terminal Folder", "同步终端文件夹"),
        ("Copy Directory Path To Terminal", "将目录路径复制到终端"),
        ("Automatically Sync Terminal Folder", "自动同步终端文件夹"),
        ("No session", "无会话"),
        ("Not available", "不可用"),
    ] {
        assert_eq!(t(Lang::Zh, key), zh, "{key} 的中文没有按 TSV 登记");
        assert_eq!(t(Lang::En, key), key, "英文界面必须显示原文");
    }
}
