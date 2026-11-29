//! 菜单树本体：10 棵顶级菜单的数据表。
//!
//! 从 `menu.rs` 搬出来的最大一段（约 860 行），只有 `menus()` 一个函数。
//! 18 个空子菜单由 `menu_submenus.rs::fill` 在出口前补齐结构（W2），
//! 所以这里写的 `vec![]` / `vec![Item::Separator]` 是**结构占位标记**，不是空菜单。

use super::submenus;
use super::{CheckState, Item, Menu};

/// 10 棵顶级菜单。
///
/// W2：数据表里 18 个子菜单仍写作 `vec![]` / `vec![Item::Separator]`
/// 作为「结构占位」标记，出口前统一由 `submenus::fill` 换成真条目。
/// 这样父级位次与子项明细各在一处，逐张比对时不用在 1000 行表里找子项。
pub fn menus() -> Vec<Menu> {
    let mut tree = vec![
        Menu {
            label: "Session",
            items: vec![
                Item::Action {
                    label: "New Session",
                    id: "Terminal.NewSession",
                },
                Item::Action {
                    label: "New Window",
                    id: "Application.NewWindow",
                },
                Item::Separator,
                Item::Action {
                    label: "Disconnect Session",
                    id: "Terminal.DisconnectSession",
                },
                Item::Action {
                    label: "Reconnect Session",
                    id: "Terminal.ReconnectSession",
                },
                // 视觉基线 `01-session-menu.png`：Disconnect / Reconnect /
                // Open Session / Open Recent 是同一组，中间不插分隔线（标签按
                // 官方翻译表去掉省略号，2026-11-25）。
                Item::Action {
                    label: "Open Session",
                    id: "Terminal.OpenSession",
                },
                Item::Submenu {
                    label: "Open Recent",
                    items: vec![],
                },
                Item::Separator,
                Item::Action {
                    label: "Save Session",
                    id: "Terminal.Save",
                },
                Item::Action {
                    label: "Save Selection As",
                    id: "Terminal.SaveSelectionAs",
                },
                Item::Separator,
                Item::Submenu {
                    // 2026-11-08 视觉基线：四组 [Start] [Stop/Pause/Resume]
                    // [Open Log File/Folder] [Settings]，命令 ID 一律不动；标签按
                    // 翻译表去掉省略号。
                    label: "Log",
                    items: vec![
                        Item::Action {
                            label: "Start",
                            id: "Terminal.StartLogger",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Stop",
                            id: "Terminal.StopLogger",
                        },
                        Item::Action {
                            label: "Pause",
                            id: "Terminal.PauseLogger",
                        },
                        Item::Action {
                            label: "Resume",
                            id: "Terminal.ResumeLogger",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Open Log File",
                            id: "Terminal.OpenLogFile",
                        },
                        Item::Action {
                            label: "Open Log Folder",
                            id: "Terminal.OpenLogFolder",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Settings",
                            id: "Terminal.OpenLogSettings",
                        },
                    ],
                },
                Item::Separator,
                Item::Submenu {
                    label: "Preferences",
                    items: vec![
                        Item::Action {
                            label: "Settings",
                            id: "Window.OpenSettings",
                        },
                        Item::Action {
                            label: "Session Settings",
                            id: "Terminal.OpenSessionSettings",
                        },
                        Item::Action {
                            label: "Default Session Settings",
                            id: "Terminal.OpenDefaultSessionSettings",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Profiles Directory",
                            id: "Application.OpenProfileDialog",
                        },
                    ],
                },
                Item::Separator,
                Item::Action {
                    label: "Close View",
                    id: "Window.CloseActiveView",
                },
                Item::Action {
                    label: "Close All Views",
                    id: "Window.CloseAllViews",
                },
                Item::Action {
                    label: "Close Window",
                    id: "Window.Close",
                },
                Item::Separator,
                Item::Action {
                    label: "Exit",
                    id: "Application.Exit",
                },
            ],
        },
        Menu {
            label: "Edit",
            items: vec![
                Item::Action {
                    label: "Copy",
                    id: "Text.Copy",
                },
                Item::Action {
                    label: "Paste",
                    id: "Text.Paste",
                },
                Item::Action {
                    label: "Paste Selected Text",
                    id: "Terminal.PasteSelectedText",
                },
                Item::Separator,
                Item::Action {
                    label: "Copy Session Name",
                    id: "Terminal.CopySessionName",
                },
                Item::Action {
                    label: "Copy Session Url",
                    id: "Terminal.CopySessionUrl",
                },
                Item::Separator,
                Item::Submenu {
                    label: "IntelliSense",
                    items: vec![Item::Action {
                        label: "Complete History",
                        id: "Terminal.CompleteHistory",
                    }],
                },
            ],
        },
        Menu {
            label: "Search",
            items: vec![
                // 视觉基线 `01-search-menu.png` 上这两条曾带省略号，但真源头
                // `windterm_en_zh.tsv`（1430 条官方英中对照）两侧都没有；
                // 省略号是照英文截图抄进菜单时加上的，2026-11-25 按翻译表统一
                // 去掉（这里已是 `Find` / `Search Online`，无省略号）。
                Item::Action {
                    label: "Find",
                    id: "Text.Find",
                },
                // 行过滤与 Find 同级、同模式：`Search ▸ Filter` / `Text.Filter`
                // 经 `Action::parse` 落到 `FilterAction::Open`。关闭态不再占细带，
                // 入口只在这里与终端右键（与 Find 同一位置）出现。
                Item::Action {
                    label: "Filter",
                    id: super::context_ids::FILTER,
                },
                // 参考这一层是六个搜索引擎（菜单配置里写一条 `Text.SearchOnline`，
                // 运行期由设置里的引擎表展开成六行）。本版六条各带自己的引擎名，
                // 经 `ShellAction::SearchOnlineWith` → `Effect::SearchOnlineWith`
                // 落到投影层：选区（无选区退回输入缓冲）按引擎表拼 URL，用系统
                // 默认浏览器打开；不拿一条什么都不做的共享 ID 冒充六个引擎。
                Item::Submenu {
                    label: "Search Online",
                    items: vec![
                        Item::Action {
                            label: "Google",
                            id: "Text.SearchOnlineGoogle",
                        },
                        Item::Action {
                            label: "Bing",
                            id: "Text.SearchOnlineBing",
                        },
                        Item::Action {
                            label: "Github",
                            id: "Text.SearchOnlineGithub",
                        },
                        Item::Action {
                            label: "Stackoverflow",
                            id: "Text.SearchOnlineStackoverflow",
                        },
                        Item::Action {
                            label: "Wikipedia",
                            id: "Text.SearchOnlineWikipedia",
                        },
                        Item::Action {
                            label: "DuckDuckGo",
                            id: "Text.SearchOnlineDuckDuckGo",
                        },
                    ],
                },
                Item::Separator,
                Item::Action {
                    label: "Find Next",
                    id: "Text.FindNext",
                },
                Item::Action {
                    label: "Find Previous",
                    id: "Text.FindPrevious",
                },
                Item::Action {
                    label: "Find Next Selection",
                    id: "Text.FindNextSelection",
                },
                Item::Action {
                    label: "Find Previous Selection",
                    id: "Text.FindPreviousSelection",
                },
                Item::Separator,
                Item::Action {
                    label: "Highlight Text",
                    id: "Text.HighlightText",
                },
            ],
        },
        Menu {
            label: "Selection",
            items: vec![
                // 参考 `menu.config` 的 Select 子菜单是
                // All | Word/Line/Paragraph | Pair/SelectCommand/Fold/Scope/Indentation
                // 两组（共 9 行命令 + 2 条分隔线）。后补的五条没有选区实现，
                // 按 ADR-0015 置灰；已有的 Select All/Word/Line/Select Command
                // 继续读同一份选区能力，不换 ID。
                Item::Submenu {
                    label: "Select",
                    items: vec![
                        Item::Action {
                            label: "Select All",
                            id: "Text.SelectAll",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Select Word",
                            id: "Text.SelectWord",
                        },
                        Item::Action {
                            label: "Select Line",
                            id: "Text.SelectLine",
                        },
                        Item::Action {
                            label: "Select Paragraph",
                            id: "Text.SelectParagraph",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Select Pair",
                            id: "Text.SelectPair",
                        },
                        Item::Action {
                            label: "Select Command",
                            id: "Text.SelectCommand",
                        },
                        Item::Action {
                            label: "Select Fold",
                            id: "Text.SelectFold",
                        },
                        Item::Action {
                            label: "Select Scope",
                            id: "Text.SelectScope",
                        },
                        Item::Action {
                            label: "Select Indentation",
                            id: "Text.SelectIndentation",
                        },
                    ],
                },
                // 参考 `menu.config` 的 Select To 是 12 组 Previous/Next +
                // 六条尾项（Pair Start/End、Line Home/End、Document Start/End），
                // 三组分隔线。2026-11-27 全部接通：Char/Word/Line/Page 那批复用
                // 既有 `Op`，Word Part / 半页 / 段落 / Scope / 缩进 / Pair 也复用
                // Goto 那 26 条已有的边界规则，Fold 两条走折叠输入行表。
                Item::Submenu {
                    label: "Select To",
                    items: vec![
                        Item::Action {
                            label: "Select To Previous Char",
                            id: "Text.SelectToPreviousChar",
                        },
                        Item::Action {
                            label: "Select To Previous Word Start",
                            id: "Text.SelectToPreviousWordStart",
                        },
                        Item::Action {
                            label: "Select To Previous Word End",
                            id: "Text.SelectToPreviousWordEnd",
                        },
                        Item::Action {
                            label: "Select To Previous Word Part",
                            id: "Text.SelectToPreviousWordPart",
                        },
                        Item::Action {
                            label: "Select To Previous Line",
                            id: "Text.SelectToPreviousLine",
                        },
                        Item::Action {
                            label: "Select To Previous Page",
                            id: "Text.SelectToPreviousPage",
                        },
                        Item::Action {
                            label: "Select To Previous Pair",
                            id: "Text.SelectToPreviousPair",
                        },
                        Item::Action {
                            label: "Select To Previous Paragraph",
                            id: "Text.SelectToPreviousParagraph",
                        },
                        Item::Action {
                            label: "Select To Previous Fold",
                            id: "Text.SelectToPreviousFold",
                        },
                        Item::Action {
                            label: "Select To Previous Scope",
                            id: "Text.SelectToPreviousScope",
                        },
                        // 原图 03-selection-select-to-submenu.png 与 config 第二处
                        // （493 行）都把它放在 Scope 之后、Indentation 之前；
                        // config 488 行那一条是重复项，C2 曾照抄到 Page 之后。
                        Item::Action {
                            label: "Select To Previous Stuttered Page",
                            id: "Text.SelectToPreviousStutteredPage",
                        },
                        Item::Action {
                            label: "Select To Previous Indentation",
                            id: "Text.SelectToPreviousIndentation",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Select To Next Char",
                            id: "Text.SelectToNextChar",
                        },
                        Item::Action {
                            label: "Select To Next Word Start",
                            id: "Text.SelectToNextWordStart",
                        },
                        Item::Action {
                            label: "Select To Next Word End",
                            id: "Text.SelectToNextWordEnd",
                        },
                        Item::Action {
                            label: "Select To Next Word Part",
                            id: "Text.SelectToNextWordPart",
                        },
                        Item::Action {
                            label: "Select To Next Line",
                            id: "Text.SelectToNextLine",
                        },
                        Item::Action {
                            label: "Select To Next Page",
                            id: "Text.SelectToNextPage",
                        },
                        Item::Action {
                            label: "Select To Next Pair",
                            id: "Text.SelectToNextPair",
                        },
                        Item::Action {
                            label: "Select To Next Paragraph",
                            id: "Text.SelectToNextParagraph",
                        },
                        Item::Action {
                            label: "Select To Next Fold",
                            id: "Text.SelectToNextFold",
                        },
                        Item::Action {
                            label: "Select To Next Scope",
                            id: "Text.SelectToNextScope",
                        },
                        // 同上：按 03 图与 config 第二处（507 行）放在 Scope 后。
                        Item::Action {
                            label: "Select To Next Stuttered Page",
                            id: "Text.SelectToNextStutteredPage",
                        },
                        Item::Action {
                            label: "Select To Next Indentation",
                            id: "Text.SelectToNextIndentation",
                        },
                        Item::Separator,
                        // 原图逐字是 `Start Of Pair`（画面底边），C2 写成
                        // `Select To Pair Start`；2026-11-27 按图改回。
                        Item::Action {
                            label: "Start Of Pair",
                            id: "Text.SelectToPairStart",
                        },
                        Item::Action {
                            label: "Select To Line Home",
                            id: "Text.SelectToLineHome",
                        },
                        Item::Action {
                            label: "Select To Document Start",
                            id: "Text.SelectToDocumentStart",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Select To Pair End",
                            id: "Text.SelectToPairEnd",
                        },
                        Item::Action {
                            label: "Select To Line End",
                            id: "Text.SelectToLineEnd",
                        },
                        Item::Action {
                            label: "Select To Document End",
                            id: "Text.SelectToDocumentEnd",
                        },
                    ],
                },
                Item::Submenu {
                    label: "Select Column To",
                    items: vec![Item::Separator],
                },
                // 视觉基线 `01-selection-menu.png`：三个子菜单之后是九条平铺项，
                // 分四组（激活 / 锁·丢·取消 / 拆分·反转 / 流与列互换·交换）。
                // W2 起这九条**已接线**（不再是灰显占位）：集合模型在
                // `selection.rs` 的 `Selections`，落地在 `apply_cmd`。
                // 语义按终端侧定，不照抄上游 WindTerm 的文本编辑器模型——见
                // `docs/design/03-selection-find-scrollback.md` 的选区语义定义。
                Item::Separator,
                Item::Action {
                    label: "Activate Next Selection",
                    id: "Text.ActivateNextSelection",
                },
                Item::Action {
                    label: "Activate Previous Selection",
                    id: "Text.ActivatePreviousSelection",
                },
                Item::Separator,
                Item::Action {
                    label: "Lock Selection",
                    id: "Text.LockSelection",
                },
                Item::Action {
                    label: "Drop Selection",
                    id: "Text.DropSelection",
                },
                Item::Action {
                    label: "Cancel Selection",
                    id: "Text.CancelSelection",
                },
                Item::Separator,
                Item::Action {
                    label: "Split Selection",
                    id: "Text.SplitSelection",
                },
                Item::Action {
                    label: "Invert Selection",
                    id: "Text.InvertSelection",
                },
                Item::Separator,
                Item::Action {
                    label: "Switch Stream And Column",
                    id: "Text.SwitchStreamAndColumn",
                },
                Item::Action {
                    label: "Exchange Caret And Anchor",
                    id: "Text.ExchangeCaretAndAnchor",
                },
            ],
        },
        Menu {
            label: "Goto",
            items: vec![
                // D3：两件事此前共用一条命令 ID。`Goto Address Bar` 现在真的是
                // 地址栏（连接目标输入框），`Command Line` 才是那个「把一行字
                // 当 shell 命令发出去」的工作台页——两行并排，名字各自说清自己。
                Item::Action {
                    label: "Goto Address Bar",
                    id: "Window.GotoAddressBar",
                },
                Item::Action {
                    label: "Command Line",
                    id: "Window.GotoCommandLine",
                },
                Item::Separator,
                Item::Action {
                    label: "Goto Session",
                    id: "Window.GotoSession",
                },
                Item::Action {
                    label: "Goto Position",
                    id: "Window.GotoLine",
                },
                Item::Action {
                    label: "Goto Symbol",
                    id: "Window.GotoSymbol",
                },
                Item::Separator,
                // 视觉基线：Goto Symbol 之后是四条光标移动（Char Left/Right、
                // Line Up/Down），再进入 Word… 子菜单组。
                Item::Action {
                    label: "Char Left",
                    id: "Text.CharLeft",
                },
                Item::Action {
                    label: "Char Right",
                    id: "Text.CharRight",
                },
                Item::Action {
                    label: "Line Up",
                    id: "Text.LineUp",
                },
                Item::Action {
                    label: "Line Down",
                    id: "Text.LineDown",
                },
                Item::Separator,
                Item::Submenu {
                    label: "Word",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Page",
                    items: vec![Item::Separator],
                },
                // 视觉基线 `01-goto-menu.png`：Word / Page / Paragraph / Command /
                // Fold / Scope / Indentation 是连续七个子菜单，然后才是 Pair。
                // 子项命令尚未接线，先补出父级结构与分组，避免「少了一半入口」。
                Item::Submenu {
                    label: "Paragraph",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Command",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Fold",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Scope",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Indentation",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Pair",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Line",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Document",
                    items: vec![Item::Separator],
                },
            ],
        },
        Menu {
            label: "View",
            items: vec![
                Item::Action {
                    label: "Anything Palette",
                    id: "Window.ShowPaletteAnything",
                },
                Item::Action {
                    label: "Command Palette",
                    id: "Window.ShowPaletteCommand",
                },
                Item::Separator,
                // 视觉基线 `01-view-menu.png`：三个 Hex 子菜单（Base / Columns /
                // Group Chars）在 palette 之后、Bars 之前。子项命令未接线，
                // 先补父级结构，避免「少了一半入口」。
                Item::Submenu {
                    label: "Hex Base",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Hex Columns",
                    items: vec![Item::Separator],
                },
                Item::Submenu {
                    label: "Hex Group Chars",
                    items: vec![Item::Separator],
                },
                Item::Separator,
                Item::Submenu {
                    label: "Bars",
                    items: vec![
                        Item::Check {
                            label: "Menu Bar",
                            id: "Window.ToggleMenuBar",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Status Bar",
                            id: "Window.ToggleStatusBar",
                            checked: CheckState::Live,
                        },
                        // 参考展开只有两行且都是灰的：没有自定义工具栏条目时
                        // 显示 `[Toolbar list is empty]`，`Customize…` 也灰着。
                        // 本版没有工具栏条目模型，按 ADR-0015 用未接线 ID
                        // 置灰，不摆点了没反应的假按钮。
                        Item::Submenu {
                            label: "Toolbar",
                            items: vec![
                                Item::Action {
                                    label: "[Toolbar list is empty]",
                                    id: "Window.ToolbarListEmpty",
                                },
                                Item::Action {
                                    label: "Customize…",
                                    id: "Window.ToolbarCustomizePlaceholder",
                                },
                            ],
                        },
                        Item::Separator,
                        Item::Check {
                            label: "Quick Bar",
                            id: "Window.ToggleQuickBar",
                            checked: CheckState::Live,
                        },
                    ],
                },
                Item::Submenu {
                    label: "Panes",
                    items: vec![
                        // 官网 `01-view-menu.png` 的 Panes 子菜单只有七行：各面板的
                        // 真勾选框 + 快捷键。整带 / 隧道开关在布局按钮下拉里，
                        // 不在这里重复，免得菜单比参考图多出一串 Toggle 字样。
                        Item::Check {
                            label: "Explorer",
                            id: "Window.TogglePaneExplorer",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Filer",
                            id: "Window.TogglePaneFiler",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Outline",
                            id: "Window.TogglePaneOutline",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Sender",
                            id: "Window.TogglePaneSender",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Session",
                            id: "Window.TogglePaneSession",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Shell",
                            id: "Window.TogglePaneShell",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Script",
                            id: "Window.TogglePaneScript",
                            checked: CheckState::Live,
                        },
                        Item::Check {
                            label: "Transfer",
                            id: "Window.TogglePaneTransfer",
                            checked: CheckState::Live,
                        },
                    ],
                },
                Item::Separator,
                // 2026-11-23 参考图 `01-view-menu.png`：Panes 与 Syntax Schemes
                // 之间有一条分隔线（旧图判成连排，已纠正）。
                // 参考这一层由已安装的语法配色运行期展开成七档（菜单配置里
                // 只有一条 `Terminal.SchemeList`）。本版七条各带方案名，
                // 经 `ShellAction::SetScheme` → `Effect::SetScheme` 落到投影层：
                // 用 `term_core::theme::builtin_scheme` 换运行中调色板，并
                // load-modify-save 写回 `Prefs.scheme_name`，重启仍生效。
                Item::Submenu {
                    label: "Syntax Schemes",
                    items: vec![
                        Item::Action {
                            label: "cmd",
                            id: "Terminal.SchemeCmd",
                        },
                        Item::Action {
                            label: "dumb",
                            id: "Terminal.SchemeDumb",
                        },
                        Item::Action {
                            label: "linux",
                            id: "Terminal.SchemeLinux",
                        },
                        Item::Action {
                            label: "macos",
                            id: "Terminal.SchemeMacos",
                        },
                        Item::Action {
                            label: "none",
                            id: "Terminal.SchemeNone",
                        },
                        Item::Action {
                            label: "powershell",
                            id: "Terminal.SchemePowershell",
                        },
                        Item::Action {
                            label: "routeros",
                            id: "Terminal.SchemeRouteros",
                        },
                    ],
                },
                Item::Separator,
                // 视觉基线 `01-view-menu.png`：这一条带框且**独占一行**，
                // 是全菜单唯一的勾选项。
                //
                // 2026-11-13：它不再是灰的。`Text.HighlightCaretLine` 现在是真的
                // 开关（`ShellAction::Marks(MarksKnob::CaretLine)` → 翻活动标签的
                // `Tab.marks.caret_line`，像素在 `ui/terminal/view.rs` 铺在字形
                // 之下）。所以勾改成 `Live`：勾不勾读当前标签，而**不是**抄截图
                // 里那一刻的状态——抄常量就变成「永远空框」（之前那版）或
                // 「永远打勾」，两种都是假反馈。
                Item::Check {
                    label: "Highlight Caret Line",
                    id: "Text.HighlightCaretLine",
                    checked: CheckState::Live,
                },
                Item::Separator,
                // 2026-11-07：margin 边栏。之前把「边距」当成编辑器语义删掉过，
                // 现在它有真实实现（行号 / 符号 / 时间戳三列都从内核快照算），
                // 所以按那个判据重新加回来：**菜单项跟着能力走**。
                //
                // 2026-11-18：`Fold` 这一项不再是缺口——
                // · `Margin Fold`（`Text.MarginFold`）折的是光标所在的块（折叠族第 9 条）；
                // · `Margin Fold Column`（`Text.MarginFoldColumn`）才是「画不画折叠
                //   标记列」，画的是折叠头，行号取绝对历史行（与 `folded_view` 同源）。
                // 两个 ID 只差一个词，所以各自一行、各自解释，不做合并。
                Item::Submenu {
                    label: "Margins",
                    items: vec![
                        Item::Action {
                            label: "Margin Blank",
                            id: "Text.MarginBlank",
                        },
                        Item::Action {
                            label: "Margin Number",
                            id: "Text.MarginNumber",
                        },
                        Item::Action {
                            label: "Margin Fold",
                            id: "Text.MarginFold",
                        },
                        Item::Action {
                            label: "Margin Fold Column",
                            id: "Text.MarginFoldColumn",
                        },
                        Item::Action {
                            label: "Margin Symbol",
                            id: "Text.MarginSymbol",
                        },
                        Item::Action {
                            label: "Margin Timestamp",
                            id: "Text.MarginTimestamp",
                        },
                    ],
                },
                Item::Submenu {
                    label: "Symbols",
                    items: vec![Item::Separator],
                },
                // 视觉基线：Margins / Symbols / White Spaces / Folds / Zoom /
                // Window Opacity 连续排布，中间不插线。
                Item::Submenu {
                    label: "White Spaces",
                    items: vec![Item::Separator],
                },
                Item::Separator,
                Item::Submenu {
                    label: "Folds",
                    items: vec![Item::Separator],
                },
                Item::Separator,
                Item::Submenu {
                    label: "Zoom",
                    items: vec![
                        Item::Action {
                            label: "Zoom In",
                            id: "Text.ZoomIn",
                        },
                        Item::Action {
                            label: "Zoom Out",
                            id: "Text.ZoomOut",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Reset Zoom",
                            id: "Text.ResetZoom",
                        },
                    ],
                },
                Item::Submenu {
                    label: "Window Opacity",
                    items: vec![
                        Item::Action {
                            label: "Transparent",
                            id: "Application.SetWindowTransparent",
                        },
                        Item::Action {
                            label: "Translucent",
                            id: "Application.SetWindowTranslucent",
                        },
                        Item::Action {
                            label: "Opaque",
                            id: "Application.SetWindowOpaque",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Window Opacity",
                            id: "Application.SetWindowOpacity",
                        },
                    ],
                },
            ],
        },
        Menu {
            label: "Mode",
            // 2026-11-08 按 `01-menu-bar/mode/01-mode-menu.png` 逐字重排：
            // 文案去掉了旧版的 `Set` / `Toggle` 前缀（视觉基线里没有这些动词），
            // `Remote Mode` / `Word Wrap` / `Virtual Space` / `Multiple Caret`
            // 四条是**可勾选**行——见 `Item::Check` 的口径表。
            //
            // 前两条已接线：`Remote Mode` / `Word Wrap` 的 `checked` 都是
            // `CheckState::Live`，勾由投影层现读（分别看 `Tab.local_mode` /
            // `Tab.word_wrap`），点得到、勾会跟着变。只剩 `Virtual Space` /
            // `Multiple Caret` 是尚未实现的终端行编辑行为（待办），`checked` 仍是 `CheckState::Fixed`：
            // 空框 / 勾照视觉基线画死，动作没接线、点不动。
            // 判据在 `crates/term-app/src/menu_check_tests.rs` 的
            // `a_wired_command_must_read_live_state`：双向断言
            // `Fixed ⇒ !capability::is_implemented(id)` 与
            // `Live ⇒ capability::is_implemented(id)`。要改这里的 `Fixed`，得先
            // 让那条命令真的接线，否则测试会红。
            items: vec![
                Item::Check {
                    label: "Remote Mode",
                    id: "Window.SetRemoteMode",
                    checked: CheckState::Live,
                },
                Item::Action {
                    label: "Local Mode",
                    id: "Window.SetLocalMode",
                },
                Item::Action {
                    label: "Hex Edit",
                    id: "Text.ToggleHexEdit",
                },
                Item::Check {
                    label: "Word Wrap",
                    id: "Text.ToggleWordWrap",
                    checked: CheckState::Live,
                },
                Item::Check {
                    label: "Virtual Space",
                    id: "Text.ToggleVirtualSpace",
                    checked: CheckState::Fixed(false),
                },
                Item::Check {
                    label: "Multiple Caret",
                    id: "Text.ToggleMultipleCaret",
                    checked: CheckState::Fixed(true),
                },
                Item::Action {
                    label: "Focus Mode",
                    id: "Window.ToggleFocusMode",
                },
                Item::Action {
                    label: "Focus Mode Settings",
                    id: "Window.OpenFocusModeSettings",
                },
                Item::Action {
                    label: "Full Screen",
                    id: "Window.ToggleFullScreen",
                },
                Item::Action {
                    label: "Always On Top",
                    id: "Window.ToggleAlwaysOnTop",
                },
                Item::Action {
                    label: "Lock Screen",
                    id: "Window.LockScreen",
                },
                Item::Action {
                    label: "Debug Mode",
                    id: "Window.ToggleDebugMode",
                },
            ],
        },
        Menu {
            label: "Tool",
            items: vec![
                // 视觉基线 `01-tool-menu.png`：前四项无分隔线；旧图里的省略号
                // 已于 2026-11-25 按官方翻译表去掉，标签以这里为准。
                // `Tunnel Settings` 是本实现多出的一行（隧道配置编辑器入口），
                // 保留它是因为 `Terminal.ManageTunnels` 面板没有别的菜单入口。
                Item::Action {
                    label: "Sync Input",
                    id: "Terminal.SyncInput",
                },
                Item::Action {
                    label: "OneKeys",
                    id: "Terminal.ManageOneKeys",
                },
                Item::Action {
                    label: "Triggers",
                    id: "Terminal.ManageTriggers",
                },
                // 脚本工作入口（写 / 跑 / 管）收在 Tool 下，与面板显隐分开：
                // 后者是 `Window ▸ Panes ▸ Script`，由窗口层管，不在这里重复。
                Item::Submenu {
                    label: "Script",
                    items: vec![
                        Item::Action {
                            label: "Run Script",
                            id: "Terminal.RunScript",
                        },
                        Item::Action {
                            label: "Stop Script",
                            id: "Terminal.StopScript",
                        },
                        Item::Separator,
                        // 勾读 `Recorder` 当前状态：菜单与面板的 Record 按钮是
                        // 同一个开关，不存在第二份「正在录吗」的状态。
                        Item::Check {
                            label: "Record Script",
                            id: "Terminal.RecordScript",
                            checked: CheckState::Live,
                        },
                        Item::Action {
                            label: "New Script",
                            id: "Terminal.NewScript",
                        },
                        Item::Action {
                            label: "Manage Scripts",
                            id: "Terminal.ManageScripts",
                        },
                    ],
                },
                Item::Action {
                    label: "Tunnels",
                    id: "Terminal.ManageTunnels",
                },
                Item::Action {
                    label: "Tunnel Settings",
                    id: "Terminal.TunnelSettings",
                },
                Item::Submenu {
                    label: "Transfer Binary",
                    items: vec![
                        Item::Action {
                            label: "Send XModem",
                            id: "Terminal.SendXModem",
                        },
                        Item::Action {
                            label: "Send YModem",
                            id: "Terminal.SendYModem",
                        },
                        Item::Action {
                            label: "Send ZModem",
                            id: "Terminal.SendZModem",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Receive XModem",
                            id: "Terminal.ReceiveXModem",
                        },
                        Item::Action {
                            label: "Receive YModem",
                            id: "Terminal.ReceiveYModem",
                        },
                        Item::Action {
                            label: "Receive ZModem",
                            id: "Terminal.ReceiveZModem",
                        },
                        Item::Separator,
                        Item::Action {
                            label: "Cancel",
                            id: "Terminal.CancelModem",
                        },
                    ],
                },
            ],
        },
        Menu {
            label: "Window",
            items: vec![
                Item::Action {
                    label: "Split View Horizontally",
                    id: "Window.SplitViewHorizontally",
                },
                Item::Action {
                    label: "Split View Vertically",
                    id: "Window.SplitViewVertically",
                },
                Item::Action {
                    label: "Split Group Horizontally",
                    id: "Window.SplitGroupHorizontally",
                },
                Item::Action {
                    label: "Split Group Vertically",
                    id: "Window.SplitGroupVertically",
                },
                Item::Submenu {
                    label: "Merge To Group",
                    items: vec![Item::Action {
                        label: "Move Group To Group",
                        id: "Window.MoveGroupToGroup",
                    }],
                },
                Item::Action {
                    label: "Close Group",
                    id: "Window.CloseActiveGroup",
                },
                Item::Separator,
                Item::Action {
                    label: "Activate Next View",
                    id: "Window.ActivateNextView",
                },
                Item::Action {
                    label: "Activate Previous View",
                    id: "Window.ActivatePreviousView",
                },
                Item::Separator,
                Item::Action {
                    label: "Windows Manager",
                    id: "Window.WindowManager",
                },
                Item::Separator,
                Item::Action {
                    label: "Window List",
                    id: "Window.WindowList",
                },
                Item::Separator,
                // 把浮动 / 移位过的面板全部收回默认停靠位。拖丢之后的确定性出口。
                Item::Action {
                    label: "Reset Layout",
                    id: "Window.ResetLayout",
                },
            ],
        },
        Menu {
            label: "Help",
            items: vec![
                Item::Action {
                    label: "Help",
                    id: "Help.Help",
                },
                Item::Action {
                    label: "About",
                    id: "Help.About",
                },
            ],
        },
    ];
    submenus::fill(&mut tree);
    tree
}
