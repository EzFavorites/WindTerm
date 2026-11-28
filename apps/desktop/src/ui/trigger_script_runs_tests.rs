//! 触发器后台脚本的句柄回收：从真实 `drain` 起跑，逐帧收尸，直到名额归还。

use super::*;
use crate::script_run::ScriptRun;
use crate::ui::terminal::trigger_dispatch::ScriptIntent;
use eframe::egui;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use term_core::automation::{Priority, Release, Ticks};
use term_core::session_runtime::SessionId;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture {
    win: crate::ui::TerminalWindow,
    session: SessionId,
    pool: Arc<term_session::SessionPool>,
    dir: std::path::PathBuf,
    path: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.pool.close(self.session);
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

fn fixture(source: &str) -> Fixture {
    let ctx = egui::Context::default();
    let pool = Arc::new(term_session::SessionPool::new());
    let session = pool.open_exec("cat", 80, 24).expect("起会话");
    let dir = std::env::temp_dir().join(format!(
        "desk-trigger-script-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let file = dir.join("rule.rhai");
    std::fs::write(&file, source).expect("写脚本");
    let tab = crate::ui::terminal::setup::tab_from(
        &pool,
        term_core::session::SessionConfig::new_local_shell("tester"),
        Some(session),
        egui::Id::new("trigger-script-tab"),
        &ctx,
    );
    let win = crate::ui::lifecycle_test_support::window_with(Arc::clone(&pool), &ctx, vec![tab]);
    Fixture {
        win,
        session,
        pool,
        dir,
        path: file.to_string_lossy().into_owned(),
    }
}

/// 走帧末派发的真实路径起一次 `RunScript`，返回这一帧攒下的提示。
fn fire(f: &mut Fixture) -> Option<String> {
    f.win.tabs[0].pending_intents.push(FrameIntent {
        ctx: DispatchCtx {
            session: f.session,
            source: "rule-script".into(),
            priority: Priority::P3Rule,
            owner: None,
            grant: None,
        },
        kind: IntentKind::Script(ScriptIntent {
            path: f.path.clone(),
            args: Vec::new(),
        }),
        release: Release::Immediate,
        since: Ticks::ZERO,
    });
    let mut note = None;
    crate::ui::trigger_intents::drain(&mut f.win, &mut Vec::new(), &mut note);
    note
}

/// 重复收尸直到句柄清空；把途中任一条提示带回来（状态栏是单槽）。
fn reap_until_empty(f: &mut Fixture) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = None;
    while !f.win.trigger_script_runs.is_empty() {
        let mut note = None;
        f.win.poll_trigger_script_runs(&mut note);
        if note.is_some() {
            seen = note;
        }
        assert!(Instant::now() < deadline, "触发器脚本 10 秒还没收尸");
        std::thread::sleep(Duration::from_millis(10));
    }
    seen
}

#[test]
fn a_trigger_script_takes_no_foreground_slot_and_the_user_can_still_run_one() {
    let mut f = fixture("sleep(3000); 1");
    fire(&mut f);
    assert_eq!(f.win.trigger_script_runs.len(), 1, "句柄要留在窗口里收尸");
    assert_eq!(
        f.win.script_runs.holder(f.session),
        None,
        "后台触发器不许占会话的前台名额"
    );
    assert_eq!(f.win.script_runs.busy_count(), 0);
    assert_eq!(f.win.script_runs.background_count(), 1, "后台有自己的名额");

    // 同会话里用户自己的前台脚本照常放行：这正是 P1 漏掉 with_background
    // 时会被顶掉的那条路。
    let mut fg = ScriptRun::start(
        Arc::clone(&f.pool),
        f.session,
        "sleep(3000); 2".into(),
        f.win.script_run_options("fg.rhai"),
    )
    .expect("同会话的前台脚本不该被触发器挡住");
    assert_eq!(
        f.win.script_runs.holder(f.session).as_deref(),
        Some("fg.rhai")
    );
    assert_eq!(f.win.script_runs.busy_count(), 1);

    fg.cancel();
    let deadline = Instant::now() + Duration::from_secs(10);
    while fg.try_outcome().is_none() {
        assert!(Instant::now() < deadline, "前台脚本没被取消");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(fg);
    f.win.cancel_all_script_runs();
}

#[test]
fn a_finished_trigger_script_is_reaped_and_its_notes_reach_the_status_bar() {
    let mut f = fixture("notify(\"trigger-ok\"); 1");
    let mut seen = fire(&mut f);
    if let Some(note) = reap_until_empty(&mut f) {
        seen = Some(note);
    }
    assert!(
        seen.as_deref().is_some_and(|n| n.contains("trigger-ok")),
        "notify 要送到状态栏：{seen:?}"
    );
    assert_eq!(
        f.win.script_runs.background_count(),
        0,
        "句柄 drop 之后后台名额要还回来"
    );
    assert!(f.win.trigger_script_runs.is_empty());
}

#[test]
fn stop_script_cancels_trigger_runs_and_releases_the_background_lease() {
    let mut f = fixture("sleep(5000); 1");
    fire(&mut f);
    assert_eq!(f.win.trigger_script_runs.len(), 1);
    f.win.cancel_all_script_runs();
    assert!(
        f.win.trigger_script_runs[0].1.is_cancelled(),
        "Stop 要点到触发器这一路"
    );
    let note = reap_until_empty(&mut f);
    assert!(
        note.as_deref().is_some_and(|n| n.contains("取消")),
        "取消要留痕：{note:?}"
    );
    assert_eq!(f.win.script_runs.background_count(), 0);
}

#[test]
fn a_trigger_run_for_a_session_no_longer_in_the_window_is_dropped() {
    let mut f = fixture("sleep(5000); 1");
    fire(&mut f);
    assert_eq!(f.win.trigger_script_runs.len(), 1);
    // 标签被关掉：这条运行既没人收结果，也不该继续占后台名额。
    f.win.tabs.clear();
    let mut note = None;
    crate::ui::trigger_intents::drain(&mut f.win, &mut Vec::new(), &mut note);
    assert!(
        f.win.trigger_script_runs.is_empty(),
        "已不属于任何会话的残留句柄要剪掉"
    );
    assert_eq!(f.win.script_runs.background_count(), 0);
}
