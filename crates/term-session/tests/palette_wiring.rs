//! U7：宿主主题 → 内核调色板的接线（端到端）。
//!
//! 内核默认拿内置 xterm 那套色应答 `OSC 4 / 10 / 11`。回退本身是安全的
//! （报一套标准色，总比把 `0,0,0` 报出去让 `vim` 黑底黑字强），但**答错色**
//! 会让远端的配色探测按错的色渲染：`vim --clean` 的 `termguicolors`、
//! `tmux` 的状态栏探色都走这条查询，而屏幕本身不会报错——典型的静默降级。
//!
//! 这条测试走完整条链：`SessionPool::set_palette` → `Command::Palette` →
//! 监管线程 `vt.set_palette` → 应答字节写回通道。只测内核（`Screen::set_palette`）
//! 是不够的：那只能证明「设了会生效」，证明不了「宿主真的发了」。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use term_core::channel::TermChannel;
use term_core::pixel::CellPixels;
use term_core::session::SessionConfig;
use term_core::theme::Palette;

/// 一个「能收能发」的假通道：`rx` 是对端发来的字节，`tx` 是终端写回的字节。
#[derive(Clone, Default)]
struct Pipe {
    rx: Arc<Mutex<VecDeque<u8>>>,
    tx: Arc<Mutex<Vec<u8>>>,
}

impl Pipe {
    fn feed(&self, bytes: &[u8]) {
        self.rx.lock().unwrap().extend(bytes);
    }

    fn written(&self) -> String {
        String::from_utf8_lossy(&self.tx.lock().unwrap()).to_string()
    }
}

impl TermChannel for Pipe {
    fn drain(&mut self) -> Vec<u8> {
        self.rx.lock().unwrap().drain(..).collect()
    }

    fn write(&mut self, bytes: &[u8]) {
        self.tx.lock().unwrap().extend_from_slice(bytes);
    }

    fn resize(&mut self, _cols: usize, _rows: usize) {}

    fn resize_pixels(&mut self, _cols: usize, _rows: usize, _cell: CellPixels) {}

    fn poll(&mut self) -> Option<String> {
        None
    }

    fn finished(&self) -> bool {
        false
    }

    fn close(&mut self) {}

    fn description(&self) -> &str {
        "palette-wiring-test"
    }
}

/// 等到 `tx` 里出现 `needle`，最多 3 秒。
///
/// 监管线程是独立线程，`set_palette` 只是把命令投进邮箱；断言前必须等它真的
/// 处理完。用轮询而不是固定 `sleep`：慢机器上不会假红，快机器上不白等。
fn wait_for(pipe: &Pipe, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let out = pipe.written();
        if out.contains(needle) || Instant::now() > deadline {
            return out;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn config() -> SessionConfig {
    let mut c = SessionConfig::new(term_core::session::Protocol::Shell);
    c.name = "palette".to_string();
    c
}

#[test]
fn the_host_palette_reaches_the_kernel_answer() {
    let pipe = Pipe::default();
    let pool = term_session::SessionPool::new();
    let id = pool.open_with_channel(&config(), 80, 24, Box::new(pipe.clone()));

    // 可辨认的一份主题：背景 01/02/03，第 2 号 ANSI 色 09/08/07。
    let mut p = Palette::builtin("default");
    p.default_bg = term_core::grid::Rgb::new(1, 2, 3);
    p.ansi[2] = term_core::grid::Rgb::new(9, 8, 7);
    assert!(pool.set_palette(id, p), "会话在册时必须接受调色板");

    // 远端问背景色。应答要写回通道，不是留在内核里。
    pipe.feed(b"\x1b]11;?\x07");
    let out = wait_for(&pipe, "rgb:0101/0202/0303");
    assert!(
        out.contains("rgb:0101/0202/0303"),
        "背景色应答必须是宿主主题：{out:?}"
    );

    pipe.feed(b"\x1b]4;2;?\x07");
    let out = wait_for(&pipe, "rgb:0909/0808/0707");
    assert!(
        out.contains("rgb:0909/0808/0707"),
        "ANSI 2 的应答必须是宿主主题：{out:?}"
    );
}

/// 调色板可以**在会话活着的时候换**（切主题不该重开会话）。
///
/// 这条补上一条的时序盲点：上面只证明「开会话前/后设过一次就够」，
/// 这条证明「设第二次也会生效」——切主题正是第二次。
#[test]
fn switching_the_palette_mid_session_changes_the_answer() {
    let pipe = Pipe::default();
    let pool = term_session::SessionPool::new();
    let id = pool.open_with_channel(&config(), 80, 24, Box::new(pipe.clone()));

    let mut first = Palette::builtin("default");
    first.default_bg = term_core::grid::Rgb::new(0x11, 0x11, 0x11);
    pool.set_palette(id, first);

    pipe.feed(b"\x1b]11;?\x07");
    let out = wait_for(&pipe, "rgb:1111/1111/1111");
    assert!(out.contains("rgb:1111/1111/1111"), "第一份主题没生效：{out:?}");

    // 切到第二份：背景 22/22/22。
    let mut second = Palette::builtin("default");
    second.default_bg = term_core::grid::Rgb::new(0x22, 0x22, 0x22);
    pool.set_palette(id, second);

    pipe.feed(b"\x1b]11;?\x07");
    let out = wait_for(&pipe, "rgb:2222/2222/2222");
    assert!(
        out.contains("rgb:2222/2222/2222"),
        "切主题后的应答必须是新主题：{out:?}"
    );
}

/// 不在册的会话：返回 `false`，不 panic、不留下半份状态。
///
/// 宿主每帧都会比对一次并补发，所以这里**不需要**重试；但返回值必须能区分
/// 「发了」与「这条会话已经没了」，否则断连后的重发逻辑会一直以为自己在发。
#[test]
fn a_missing_session_reports_false() {
    let pool = term_session::SessionPool::new();
    // 池子空着：任何 id 都不在册。宿主每帧比对时会拿到 `false`，于是保持
    // 「还没送过」的状态，等会话建起来再补发——不需要任何重试逻辑。
    assert!(!pool.set_palette(9_999_999, Palette::builtin("default")));
}
