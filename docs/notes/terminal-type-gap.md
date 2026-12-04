# 终端类型（Term:）兼容现状与差异清单

> 工作备忘，不是随仓库发布的设计文档；未纳入 `docs/README.md` 索引。
> 本篇只记录**当前代码事实**与**待实施工作的拆分**，本次不改代码。
>
> **2026-11-30 追注（阶段 4/5 之后，本篇部分事实已过期）**：自研 VT 内核
> `crates/term-core/src/vt.rs` 已整体删除，VT 状态机改为上游 `alacritty_terminal`
> （`crates/term-screen/src/lib.rs`，经 `term-io::kernel::UpstreamKernel` 接线）。
> 因此下文凡引用 `vt.rs:行号`、`Terminal` 字段（`application_cursor_keys` 等）、
> `apps/desktop/tests/golden/*.json` 与 `GOLDEN_UPDATE=1` 的地方都已失效：
> 金样本现在是 `golden-samples/cases/*.json`（16 份、期望值手算自规范、
> `SHA256SUMS` 冻结，改动需跑 `python3 golden-samples/validate.py --seal` 重签）；
> DA / DSR / CPR / DECRQM 的应答本来就在上游内核里，不再由本仓生成。
> 结论不变的部分（终端类型只是一串 `$TERM` 信号、按键层不按类型分档）仍然成立，
> 但要落到上游内核上做，接入点是 `alacritty_terminal::term::Config` 与
> `term-io/src/supervisor.rs` 的构造处。

## 1. 结论速览

- 本仓**有** `Term:` 下拉框，但**不是**参考版 WindTerm 的那份列表：本仓 12 项，参考版截图可见 `vt52 / vt100 / vt102 / vt220 / vt340 / vt420 / vt520 / xterm / xterm-256color / …`。本仓缺 `vt52 / vt340 / vt420 / vt520`，多 `vt320 / screen / screen-256color / linux / ansi / tty / dumb`。
- 本仓**有一套真实的终端仿真器**：`vte` 状态机 + 自研网格/回看/渲染，行为是固定的「xterm-256color / VT220+ 风格」。它**不按终端类型分档**。
- 选中的 `Term:` 值只作为**远端信号**：SSH `pty-req` 的终端类型参数、本地子进程的 `$TERM`。本地解析器、按键编码、颜色能力、DA 应答**都不读它**。
- 参考版在 2.2.x 为这些终端类型提供了各自的 Normal/Application 小键盘与功能键预定义值（上游 release notes / issue #171）；本仓没有这层。
- 因此「对齐列表」和「实现真实行为差异」是两件事。前者只改数据，后者要把终端类型接进内核与按键层。

## 2. 两边列表对照

| 项 | 参考版（截图 + 上游发布说明） | 本仓 |
|---|---|---|
| 列表来源 | 上游专有会话配置 | `crates/term-core/src/config.rs:203-216` 的 `TERM_TYPES` |
| 本仓实际 12 项 | — | `xterm, xterm-256color, screen, screen-256color, linux, vt100, vt102, vt220, vt320, ansi, tty, dumb` |
| VT 系列 | `vt52, vt100, vt102, vt220, vt340, vt420, vt520` | `vt100, vt102, vt220, vt320`（缺 `vt52 / vt340 / vt420 / vt520`） |
| xterm 系列 | `xterm, xterm-256color` | 同 |
| 其它 | 截图下方被截断，上游文档未列全 | 另有 `screen / screen-256color / linux / ansi / tty / dumb` |
| 默认值 | `xterm-256color`（截图高亮） | `xterm-256color`（`config.rs:21`、`term-ssh/src/options.rs:20`） |
| 按类型切换按键预设 | 有（release notes 明确列出各类型 keypad 预定义） | 无 |

README `README.md:275-286` 中「vt100/220/340/420/520、vttest 除 Tektronix 4014 全通过」是**引用上游 2020 年自述数据**，原文已注明「不是本项目的实测或承诺」。全仓 `vttest` 仅此一处，没有测试装置。`docs/design/14-scope-and-requirements.md:77` 把 Tektronix 4014 等极冷门终端列为「明确不做」。

## 3. 本仓当前实现事实

### 3.1 下拉框与数据流

| 环节 | 位置 | 事实 |
|---|---|---|
| 候选表 | `crates/term-core/src/config.rs:203-216` | `TERM_TYPES` 常量，12 项，纯字符串 |
| 控件 | `apps/desktop/src/ui/dialogs/session_form_body.rs:272-289` | `combo_term`，存的是**下标** `usize` |
| 画在表单上 | `session_form_body.rs:511-512` | `form_row(ui, "Term:")` + `combo_term`；所有协议共用，无 SSH 专属列表 |
| 下标 → 字符串 | `apps/desktop/src/ui/dialogs/session_form.rs:341-345` | 越界值退回原配置，不丢下标 |
| 字符串 → 下标 | `session_form.rs:204-213` | 不在表里的值退回 `DEFAULT_TERM` |
| 配置字段 | `crates/term-core/src/session.rs:261-262` | `pub term: String`，默认 `session.rs:601` |
| SSH 入口 | `apps/desktop/src/ui/dialogs/ssh_ask.rs:261-263`、`apps/desktop/src/session_open.rs:406-408` | 拷进 `SshOptions.term` |
| SSH 上线 | `crates/term-ssh/src/channel.rs:400-403` | `channel.request_pty(true, &opts.term, cols, rows, 0, 0, &[])` |
| 本地 shell | `crates/term-io/src/pty.rs:110-111` | `TERM=<config.term>`，`COLORTERM=truecolor` 写死 |
| 脚本 API | `crates/term-script/src/engine.rs:1344,1378` | 暴露为可读/可写字符串 |
| 显示 | `apps/desktop/src/ui/overlays/center_pages.rs:281,293-301` | 状态页显示 `TERM：…` 与默认 TERM |
| Telnet / 串口 | — | 无读取方，字符串不发送 |

全仓 `.term` / `term:` 的读者中没有 `vt.rs`、`keys.rs`、`mouse_report.rs` 或 UI 终端渲染层。`pane_chrome.rs` 的 `term: egui::Rect` 是终端区域矩形，`calculator.rs` 的 `self.term()` 是计算器项，均无关。

### 3.2 真正实现的能力（一套，固定）

`crates/term-core/src/vt.rs`（2261 行）是真实仿真器：

- `Terminal::new(cols, rows, max_scrollback)`（`vt.rs:233`）**没有终端类型参数**；`Terminal` 结构体（`vt.rs:93-189`）没有 `term` / `flavor` / `capability` 字段。
- `vte::ansi::Handler for Terminal`（`vt.rs:863` 起）实现了光标寻址、滚动区、擦除、SGR 256 色/真彩、交替屏幕、宽字符、OSC 标题/52 剪贴板/133 标记、DEC 模式、鼠标档位与编码、查询应答。
- 固定应答，与所选类型无关：`identify_terminal` 的 `_intermediate` 被忽略，永远回 `\x1b[?62;1;2;6;9;15;18;21;22c`（`vt.rs:1263-1266`）；DSR/CPR 见 `vt.rs:1246-1258`；`CSI 18 t` 见 `vt.rs:1269-1272`。单测 `vt.rs:1568-1571` 无条件断言这些值。
- 唯一生产构造点 `term-io/src/supervisor.rs:910-911`，`apply_initial_modes`（`:855-858`）只注入 `initial_auto_wrap` 与 `initial_cursor_keys_application`，注释 `:853-854` 明说「只有内核真有的状态才接受配置」。
- 按键编码 `term-core/src/keys.rs`：`key_bytes(name, application_cursor_keys)` 只按键名 + DECCKM 状态选择 CSI / SS3，Backspace / Delete 由会话配置字段决定（`pane.rs:538,565-566`）。
- 颜色：`Colour::Indexed` 固定为 xterm-256 色表，`Rgb` 为 24 位（`docs/design/02-terminal-core.md:28`）；`COLORTERM=truecolor` 无条件写死。

### 3.3 明确不具备

- 按终端类型的行为档位（无 `enum TerminalType`，无 `match config.term`）。
- VT52 语法形态（`ESC A/B/C/D` 那一套独立光标控制），ReGIS / Sixel / VT340 图形，Tektronix 4014。
- 按类型的功能键 / 小键盘预设，按类型的 DA / DA2 / XTGETTCAP 应答，按类型的色深与能力门控。
- vttest 或等价的兼容性测试装置。

## 4. 差异根因与影响

1. 本仓是 clean-room 重建，`TERM_TYPES` 是按「会话默认值常量」自行列的一组常用名，不是从上游专有配置复制；上游那批 VT 型号因此缺失。
2. `term: String` 被设计成**传给对端的字符串**，不是内核开关。远端程序会按 `$TERM` 查 terminfo 改变输出，本地仿真器对 12 个值的解释完全一致。
3. 后果举例：选 `vt100` 时远端可能关闭颜色/交替屏幕，但若真发出来本地仍按 xterm 处理；选 `dumb` 不会让本地变哑；选 `vt340` 不会得到 Sixel。
4. `docs/design/01-sessions-and-connection.md:28` 把 `term` 列进「影响会话侧的终端行为」，措辞偏强：实际影响的是**远端行为**。

## 5. 要做到「真实行为差异」的工作拆分

按依赖顺序，后一步都以前一步为前提。

### P0 · 列表对齐（纯数据，低风险）

- 改 `TERM_TYPES`，补 `vt52 / vt340 / vt420 / vt520`，顺序按参考版（`vt100, vt102, vt220, vt340, vt420, vt52, vt520, xterm-256color, xterm`），其余项是否保留需拍板。
- 检查 `session_form.rs` 的双向映射与 `center.rs` / `center_pages.rs` 的下标使用；默认值保持 `xterm-256color`。
- 验收：下拉项与参考版一致；旧会话里不在新表里的 `$TERM` 能安全回退；不改任何本地行为；现有测试不回归。

### P1 · 终端类型进入内核（P2/P3 的前置）

- 在 `term-core` 新增纯数据类型（建议 `TerminalType`：`from_term(&str)` / `as_str()` / `Default = Xterm256`），不引入 IO/UI 依赖。
- `Terminal` 增加字段与 setter；默认仍是 `Xterm256`，保证现有金样本/单测不变。
- `term-io/src/supervisor.rs` 在构造后用 `config.term` 设置类型。
- `identify_terminal` 按类型回主 DA；`CSI > c`（二级 DA）按类型回 `>0;…;0c` 或不回。`vte 0.15` 在 `csi_dispatch` 里把中间字符传给 `identify_terminal(intermediates.first())`（`~/.cargo/registry/src/.../vte-0.15/src/ansi.rs:1573`），所以现在被忽略的 `_intermediate` 正是二级 DA 的接入点。
- 验收：逐类型主/二级 DA 字节级断言；默认类型行为与今天逐字节一致——金样本 `apps/desktop/tests/golden/device_queries.json:65` 已钉住现有应答串 `\x1b[1;1R\x1b[?62;1;2;6;9;15;18;21;22c\x1b[8;10;40t\x1b[0n`，默认类型下不能变。

### P2 · 按键与小键盘预设（用户明确要的「真实差异」）

- 参考序列（macOS 自带 curses `infocmp -1` 实测，仅作参考，不照抄专有配置）：
  - `vt52`：↑`ESC A` ↓`ESC B` →`ESC C` ←`ESC D`
  - `vt100` / `vt102` / `vt340`：terminfo `kcuu1=\EOA` 等（Application Cursor 开），`smkx=\E[?1h\E=`；Normal 模式为 CSI 序列
  - `vt220` / `vt420` / `vt520`：terminfo `kcuu1=\E[A`（application 模式仍为 CSI）
  - F1–F4：上述各型与 xterm 均为 `ESC O P/Q/R/S`；`ansi` 为 CSI 11~–14~
  - `xterm-256color`：`colors#256`；`ansi`：8 色；`dumb`：无特殊键
- 在 `keys.rs` 加一层按类型的键映射（保留 `key_bytes` 旧签名走默认类型，避免破坏现有调用与测试）；`pane.rs` 把 `Tab.config.term` 透传进去。
- Normal / Application 小键盘两套预设按类型选；DECCKM 仍作为叠加开关。
- **当前按键路径的事实**（决定改动面）：
  - UI 键盘漏斗只有一处：`apps/desktop/src/ui/terminal/pane.rs:514-582`，只硬编码 Enter/Tab/Esc、Backspace/Delete（`keys::backspace_bytes` / `delete_bytes`）、四个方向键（`vt.rs:793-815` 的 `arrow_bytes_for`）；F1–F12、Home/End、PgUp/PgDn、Insert **在 UI 路径中根本没有接线**，只存在于 `keys.rs` 给脚本/API 用。
  - `keys.rs:211-243` 的 `fixed()` 是一张纯 xterm 表：F1–F4 = `ESC O P/Q/R/S`，F5–F12 = CSI 序列，Home/End = `ESC [ H/F`，Delete = `ESC [ 3~`；`key_bytes(name, application_cursor_keys)`（`keys.rs:174-182`）只对方向键分派，且**没有任何 keypad 键名**（无 `kp0` / `numpad+` / `kp_enter`）。
  - 另有两条按键入口也走 `keys::key_bytes`，只传 DECCKM 布尔、不知道终端类型：桥 `bridge/surface_helpers.rs:60-81`（经 `surface.rs:179-185,400-423`）与 `crates/term-script/src/session.rs:486-520`；测试替身在 `term-bridge/tests/support/mod.rs:154-194`。这四处都要一起改，否则「界面一套、脚本另一套」。
  - **没有应用小键盘状态**：`Terminal`（`vt.rs:162-179`）与 `GridSnapshot`（`grid.rs:168-193`）都只有 `application_cursor_keys`，无 DECNKM；会话页那一行 `Numeric keypad mode (DECNKM)` 是灰显只读（`session_terminal_pages.rs:342-349`），`supervisor.rs:853` 也注明内核没有对应字段。要支持应用小键盘，需要新增 `Terminal` 模式位 + 解析分支、`GridSnapshot` 字段与 `snapshot()` 拷贝，再让上面的编码器按（键名, 类型, 模式）出字节。
  - `keys::key_bytes("backspace"/"delete")` 用固定 xterm 默认值，忽略 `SessionConfig.backspace_sends` / `delete_sends`（`session.rs:342-349`，默认 `:620-625`，UI 在 `session_terminal_pages.rs:73-106`）；脚本/API 路径与 UI 路径因此已经不一致，按类型预设时要顺手统一。
- 验收：逐类型、逐键（含小键盘 Normal/Application）的字节级测试；已有 Backspace / Delete / Alt / Meta 配置优先级不回归；四条入口（UI、桥、脚本、测试替身）结果一致。
- 现有测试基线：`keys.rs:300-430` 的 12 项单测里，`arrows_follow_decset_1`（:364）、`only_arrows_care_about_the_mode`（:371）、`known_names_mention_the_families...`（:415）明确钉住「只有方向键看模式」的旧契约，需要按新语义扩展；脚本侧 `term-script/src/session.rs:1157`、桥侧 `surface_contract_tests.rs:204,222` 与 `term-bridge/tests/e2e.rs:100` 断言了现有字节；金样本里只有 `device_queries.json:65` 有固定应答字节，没有任何键盘字节断言。

### P3 · 能力门控（范围大，需单独拍板）

- 色深与真彩是否随类型降级；`dumb` 是否不处理 SGR / 交替屏幕 / OSC；鼠标报告是否按类型拒绝；VT52 是否需要独立语法分支；Sixel 是否实现。
- `docs/design/14` §6 已把 Tektronix 4014 列为「明确不做」，Sixel / VT52 语法属于新增范围，不能顺手混进 P0–P2。
- 验收：需要一个等价 vttest 的字节流→网格快照测试集；现在没有。

### P4 · 文档与门禁同步

- `docs/design/02-terminal-core.md`（终端类型如何进入内核）、`docs/design/01-sessions-and-connection.md:28`（措辞）、`README.md:286`（引用口径）、本篇状态更新。
- 新增 `#[test]` 会改变 `docs/facts.txt` 的对应键：哪个 crate 的测试变了就改哪个（`tests_core` / `tests_desk` / `tests_screen` …），`tests_total` 是求和，跟着变；用 `scripts/check-docs.sh --print` 取实测值后手工改台账。口径是**数 `#[test]` / `#[tokio::test]` 属性**，不含 doctest（现有 3 条），也不数宏展开——所以它和 `cargo test --workspace` 打印的条数不是同一个数，两者不要拿来互相校验。`scripts/verify.sh` 第 11 项调 `check-docs.sh` 做双向对账（还检查「实测值没有登记」）。
- 代码行预算：`scripts/verify.sh` 第 4j 项规定单文件代码行（非注释/非空）上限 500，`crates/term-core/src/vt.rs` 与 `apps/desktop/src/ui/dialogs/session_form_body.rs` 都在债务表里；新增类型/测试优先放**新文件**，否则既会触发「新增超限」也会触发「债务文件未清」。`new_session.rs` 已贴着预算（约 497 行），测试走 `#[path = "..._tests.rs"]` 外挂。
- 金样本：`apps/desktop/tests/golden/*.json` 来自固定字节流→网格快照；**不要把终端类型字段塞进 `snapshot()`**，否则 15 份 JSON 全变，需要 `GOLDEN_UPDATE=1 cargo test -p term-desk golden -- --nocapture` 重生成。
- 截图基线：下拉项变化会影响 `apps/desktop/tests/baseline/screenshot-dialog.png` 与 `components/dialog_new_session_session.png`；用 `scripts/screenshot-baseline.sh --update`（整窗）与 `--update --components`（组件）重拍，`--all` 校验；`baselines=` 也要与张数一致。
- 其它容易踩的门禁：`term-core` 禁止 UI / 副作用依赖与 `Result<_, String>`；新增生产代码里的 `unwrap` / `expect` 受 panic 基线约束；`apps/desktop/src` 里写 `tokio::test` 会踩 tokio 笼子；新测试不要写 8 位以上十六进制字面量（地址字面量门禁）。
- 完整验证：`SKIP_GIT_CHECK=1 bash scripts/verify.sh`（未提交时跳过第 9 项 clean worktree）；可选 `VERIFY_CLIPPY=1` / `VERIFY_SCREENSHOT=1`。

## 6. 风险与边界

- **只做 P0 会制造错觉**：列表看起来兼容，本地行为仍全等。P0/P1/P2 应作为同一批交付，或明确标注「列表仅为 `$TERM` 字符串」。
- **远端 terminfo 不匹配**：某些系统没有 vt340/vt420/vt520 条目时，远端应用可能拒绝启动或退化；这属于上线前的兼容性验证项。
- **clean-room 边界**：终端型号名称和公开 terminfo 序列是事实，可以用；上游专有 `.term` 配置、图标、翻译资产不可复用（`README.md:270-273`）。
- **本轮不动代码**：上一轮的 ScrollArea ID 冲突修复（`new_session.rs` / `new_session_id_tests.rs`）已提交为 `e450e29`，与本篇无关；本篇落地时工作区只有这份文档。
