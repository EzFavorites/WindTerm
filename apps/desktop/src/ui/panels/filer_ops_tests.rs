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

/// F7/F8/F9 没有绑进 `shortcut_map`，底栏 hover 不能写出「(F7)」这类假键名。
/// 这里直接钉生产源码的文案数据：三个键名一个字面量都不许再留在绘制文件里。
#[test]
fn filer_footer_hover_never_advertises_unbound_function_keys() {
    let src = include_str!("filer_ops.rs");
    for key in ["F7", "F8", "F9"] {
        assert!(
            !src.contains(&format!("\"{key}\"")),
            "底栏 hover 不许再写 ({key})：这三个键没接进 shortcut_map"
        );
    }
    assert!(
        !src.contains("{label} ({key})"),
        "hover 文案不许再往标签后面拼键名"
    );

    // 同一条底栏的三颗图标已迁到注册中心：每颗都有生成折线，paint 不会拿到空集合。
    let boxed = egui::Rect::from_center_size(
        egui::Pos2::ZERO,
        egui::Vec2::splat(icons::ICON_12),
    );
    for icon in [Icon::FolderArrow, Icon::MapPin, Icon::User] {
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

/// 真跑一帧，把某颗底栏图标留下的图元交回断言（`marks_tests::drawn` 同型）。
fn footer_icon_shapes(kind: usize) -> Vec<egui::Shape> {
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(120.0, 80.0),
        )),
        ..Default::default()
    };
    let out = ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                let r = egui::Rect::from_center_size(
                    egui::pos2(60.0, 40.0),
                    egui::vec2(FOOT_BTN_W, FOOT_BTN_W),
                );
                paint_footer_icon(ui.painter(), r, kind, egui::Color32::WHITE);
            });
    });
    out.shapes
        .into_iter()
        .map(|c| c.shape)
        // 容器自己的透明背景 rect 不算图标图元。
        .filter(|s| {
            matches!(
                s,
                egui::Shape::Circle(_) | egui::Shape::LineSegment { .. } | egui::Shape::Path(_)
            )
        })
        .collect()
}

fn shape_stroke(s: &egui::Shape) -> (f32, egui::Color32) {
    fn solid(c: &epaint::ColorMode) -> egui::Color32 {
        match c {
            epaint::ColorMode::Solid(col) => *col,
            _ => panic!("底栏图标不用 UV 渐变"),
        }
    }
    match s {
        egui::Shape::Circle(c) => (c.stroke.width, c.stroke.color),
        egui::Shape::LineSegment { stroke, .. } => (stroke.width, solid(&stroke.color)),
        egui::Shape::Path(p) => (p.stroke.width, solid(&p.stroke.color)),
        _ => panic!("底栏图标不该出现这种图元：{s:?}"),
    }
}

/// 三颗图标都按参考图重画：① 文件夹轮廓 + 内部朝右箭头；② 水滴钉 + 孔；
/// ③ 头圆 + 肩部轮廓。三颗共用 1px stroke 与同一个视觉中心，风格必须统一。
#[test]
fn filer_footer_icons_match_the_reference_shapes() {
    let folder = footer_icon_shapes(0);
    assert!(matches!(
        folder.iter().filter(|s| matches!(s, egui::Shape::Path(_))).count(),
        1
    ), "① 要有一条文件夹轮廓折线");
    let segs: Vec<_> = folder
        .iter()
        .filter_map(|s| match s {
            egui::Shape::LineSegment { points, .. } => Some(*points),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(segs.len(), 3, "① 箭头 = 杆 + 两笔箭羽");
    let tip = egui::pos2(63.0, 41.0); // 中心右侧、文件夹内部
    for pts in &segs {
        assert!(
            pts.iter().any(|p| (*p - tip).length() < 0.001),
            "箭头三笔要收敛到同一个右端点"
        );
    }
    assert!(segs.iter().any(|pts| pts[0].x < tip.x), "箭头得有朝右的杆");
    assert!(
        !folder.iter().any(|s| matches!(s, egui::Shape::Circle(_))),
        "① 不该是方块 + 斜向外的箭头"
    );

    let pin = footer_icon_shapes(1);
    let rings: Vec<_> = pin
        .iter()
        .filter_map(|s| match s {
            egui::Shape::Circle(c) => Some((c.center, c.radius)),
            _ => None,
        })
        .collect();
    assert_eq!(rings.len(), 2, "② 水滴外轮廓 + 中间的孔");
    assert!(rings.iter().any(|(_, r)| *r > 3.0), "② 要有水滴上圆");
    assert!(rings.iter().any(|(_, r)| *r < 1.5), "② 要有中间的孔");
    assert!(
        rings.iter().all(|(p, _)| (*p - egui::pos2(60.0, 38.0)).length() < 0.001),
        "② 外圆与孔必须同心"
    );
    let sides: Vec<_> = pin
        .iter()
        .filter_map(|s| match s {
            egui::Shape::LineSegment { points, .. } => Some(*points),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(sides.len(), 2, "② 两条斜线收拢到水滴尖端");
    for pts in &sides {
        assert!(
            (pts[0].x - pts[1].x).abs() > 1.0,
            "② 不能退回棒棒糖的竖线"
        );
    }

    let person = footer_icon_shapes(2);
    assert_eq!(
        person.iter().filter(|s| matches!(s, egui::Shape::Circle(_))).count(),
        1,
        "③ 头圆"
    );
    assert_eq!(
        person.iter().filter(|s| matches!(s, egui::Shape::LineSegment { .. })).count(),
        0,
        "③ 不该有靶心那根竖线"
    );
    let shoulders: Vec<_> = person
        .iter()
        .filter_map(|s| match s {
            egui::Shape::Path(p) => Some(&p.points),
            _ => None,
        })
        .collect();
    assert_eq!(shoulders.len(), 1, "③ 肩部轮廓是一条弧");
    let arc = shoulders[0];
    assert!(arc.len() >= 5);
    assert!((arc[0].y - arc[arc.len() - 1].y).abs() < 0.001);
    assert!(arc[arc.len() / 2].y < arc[0].y - 3.0, "肩部弧要向上隆起");

    for shapes in [&folder, &pin, &person] {
        for s in shapes {
            let (width, color) = shape_stroke(s);
            assert!((width - 1.0).abs() < 0.001, "三颗图标统一 1px stroke");
            assert_eq!(color, egui::Color32::WHITE, "颜色由调用方统一传入");
        }
    }
}
