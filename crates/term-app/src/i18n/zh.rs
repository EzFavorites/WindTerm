//! 英中词表：`英文原文 → 简体中文` 的一张大 `match`。
//!
//! 从 `i18n.rs` 搬出来的一整段，只有读者是 `i18n::t` 的 `Lang::Zh` 分支。
//! 缺词退回英文这条兜底规则就在这里的 `_ => en` 一行——新词忘了登记不会让
//! 界面变成空串，只是照原样显示英文（口径见 `i18n.rs` 的模块文档）。
//!
//! # 省略号
//!
//! 本表与菜单树里的文案**一律不带 `...`**。判据不是截图而是
//! `reference/windterm-locales/windterm_en_zh.tsv`——1430 条官方
//! 英中对照，两侧一条省略号都没有。照英文截图对齐菜单时，把截图上的
//! `...` 抄进了菜单文案，又顺手抄进了这张表的 key；那一批省略号在
//! 全部去掉，`menu/tree.rs` 与 `ui/shell/*` 的标签一并对齐。以后再看到「视觉基线上
//! 带省略号」，先查这张 CSV，别照图改。

/// 英文原文 → 简体中文。命不中就返回原文。
///
/// 顺序跟着界面的阅读顺序走（菜单树 → 面板 → 状态栏 → 发送器 → 关于），
/// 不按字母排：将来对照 `menu.rs` 补词时不用两窗口来回翻。
pub(super) fn zh(en: &'static str) -> &'static str {
    match en {
        // ── 菜单：十个顶级 ──
        "Session" => "会话",
        "Edit" => "编辑",
        "Search" => "搜索",
        "Selection" => "选择",
        "Goto" => "跳转",
        "View" => "视图",
        "Mode" => "模式",
        "Tool" => "工具",
        "Window" => "窗口",
        "Help" => "帮助",
        // ── 会话 ──
        "New Session" => "新建会话",
        "New Window" => "新建窗口",
        "Disconnect Session" => "断开会话",
        "Reconnect Session" => "重新连接会话",
        // 断开态顶部两行提示带：沿用原版英文原句，中文说清回车重连。
        "The remote host closed the connection" => "远程主机已关闭连接",
        "The session is disconnected, press Enter to reconnect." => "会话已断开，按回车重连。",
        "Open Session" => "打开会话",
        "Open Recent" => "最近打开",
        "Save" => "保存",
        "Save Selection As" => "另存选区为",
        // 视觉基线：菜单文案改短（`Save` → `Save Session`）。
        // 省略号那一半已于 作废（见文件头）。
        // `Open Session` / `Save Selection As` 两条老 key 保留：命令中心
        // （`center.rs`）还在用同一原文取词。
        "Save Session" => "保存会话",
        "Default Session Settings" => "默认会话设置",
        "Profiles Directory" => "配置文件目录",
        "Close View" => "关闭视图",
        "Close Window" => "关闭窗口",
        "Log" => "日志",
        // 视觉基线：Log 子菜单改成短文案。`Stop` 复用下方既有词条，
        // `Settings` 复用上方 Preferences 子菜单的词条，不重复登记。
        "Start" => "开始",
        "Pause" => "暂停",
        "Resume" => "恢复",
        "Open Log File" => "打开日志文件",
        "Open Log Folder" => "打开日志目录",
        // ── Session Settings ▸ Logging 配置页（视觉基线）──
        "Session Settings" => "会话设置",
        "Logging" => "日志",
        "Keyboard" => "键盘",
        "Bell" => "响铃",
        "Process" => "进程",
        "X/Y/Z Modem" => "X/Y/Z 调制解调器",
        "SSH" => "SSH",
        "Telnet" => "Telnet",
        "Tcp" => "Tcp",
        "Serial" => "串口",
        // 换协议后左树第三个分组的子项（视觉基线只定格 Shell，其余是同构类推）。
        "Connection" => "连接",
        "Authentication" => "认证",
        "Serial Port" => "串口",
        "Log types:" => "日志类型：",
        "Log nothing" => "不记日志",
        "Log printable output" => "记录可打印输出",
        "Log all session output" => "记录全部会话输出",
        "Log options:" => "日志选项：",
        "Overwrite log file" => "覆盖日志文件",
        "Append log file" => "追加到日志文件",
        "Log file name:" => "日志文件名：",
        "Log maximum size:" => "日志最大尺寸：",
        "Log content pattern:" => "日志内容模板：",
        "Edit Default Settings" => "编辑默认设置",
        "Open Preferences" => "打开首选项",
        "Logging settings saved" => "日志设置已保存",
        "Could not save logging settings" => "日志设置保存失败",
        "Preferences" => "首选项",
        "Open Settings" => "打开设置",
        "Open Session Settings" => "打开会话设置",
        "Open Default Session Settings" => "打开默认会话设置",
        "Open Profile Dialog" => "打开配置文件",
        "Exit" => "退出",
        // ── 编辑 ──
        "Copy" => "复制",
        "Paste" => "粘贴",
        "Paste Selected Text" => "粘贴为所选文本",
        "IntelliSense" => "智能提示",
        "Complete History" => "补全历史",
        // ── Goto 子菜单（视觉基线 01-goto-menu.png 补全）──
        "Paragraph" => "段落",
        "Command" => "命令",
        "Fold" => "折叠",
        "Scope" => "作用域",
        "Indentation" => "缩进",
        "Document" => "文档",
        // ── View：Hex 子菜单（视觉基线 01-view-menu.png）──
        "Hex Base" => "十六进制基数",
        "Hex Columns" => "十六进制列数",
        "Hex Group Chars" => "十六进制分组字符",
        // ── 搜索 ──
        "Find" => "查找",
        "Script" => "脚本",
        "Goto Position" => "转到位置",
        "Transparent" => "透明",
        "Translucent" => "半透明",
        "Opaque" => "不透明",
        "Window Opacity" => "窗口不透明度",
        "Find..." => "查找…",
        "Find Next" => "查找下一个",
        "Find Previous" => "查找上一个",
        // ：状态栏联动那条 `18 of 30 Found` 的后半截。
        "Found" => "处匹配",
        "WindTerm Issues" => "问题反馈",
        "Find All" => "全部查找",
        "Match Case" => "区分大小写",
        "Match Whole Word" => "全词匹配",
        "Find Next Selection" => "在选区中查找下一个",
        "Find Previous Selection" => "在选区中查找上一个",
        "Search Online" => "在线搜索",
        // Search ▸ Search Online 的六个引擎（参考由引擎表展开）。
        "Google" => "谷歌",
        "Bing" => "必应",
        "Github" => "GitHub 搜索",
        "Stackoverflow" => "Stack Overflow 问答",
        "Wikipedia" => "维基百科",
        "DuckDuckGo" => "DuckDuckGo 搜索",
        // ── 选择 ──
        "Select" => "选择",
        "Select All" => "全选",
        "Select Line" => "选择行",
        "Select Word" => "选择词",
        "Word" => "词",
        "Select To" => "选择到",
        "Select Column To" => "选择列到",
        "Select Command" => "选择命令",
        "Select Paragraph" => "选择段落",
        "Select Pair" => "选择配对",
        "Select Fold" => "选择折叠",
        "Select Scope" => "选择作用域",
        "Select Indentation" => "选择缩进",
        "Select To Previous Word Part" => "选择到上一词段",
        "Select To Previous Stuttered Page" => "选择到上半页",
        "Select To Previous Pair" => "选择到上一配对",
        "Select To Previous Paragraph" => "选择到上一段落",
        "Select To Previous Fold" => "选择到上一折叠",
        "Select To Previous Scope" => "选择到上一作用域",
        "Select To Previous Indentation" => "选择到上一缩进",
        "Select To Next Word Part" => "选择到下一词段",
        "Select To Next Stuttered Page" => "选择到下半页",
        "Select To Next Pair" => "选择到下一配对",
        "Select To Next Paragraph" => "选择到下一段落",
        "Select To Next Fold" => "选择到下一折叠",
        "Select To Next Scope" => "选择到下一作用域",
        "Select To Next Indentation" => "选择到下一缩进",
        "Select To Pair Start" => "选择到配对开头",
        "Select To Pair End" => "选择到配对末尾",
        "Select To Document Start" => "选择到文档开头",
        "Select To Document End" => "选择到文档末尾",
        "Select To Line Home" => "选择到行首",
        "Select To Line End" => "选择到行尾",
        "Select To Next Char" => "选择到下一字符",
        "Select To Previous Char" => "选择到上一字符",
        "Select To Next Line" => "选择到下一行",
        "Select To Previous Line" => "选择到上一行",
        "Select To Next Page" => "选择到下一页",
        "Select To Previous Page" => "选择到上一页",
        "Select To Next Word Start" => "选择到下一词首",
        "Select To Next Word End" => "选择到下一词尾",
        "Select To Previous Word Start" => "选择到上一词首",
        "Select To Previous Word End" => "选择到上一词尾",
        // ── 跳转 ──
        "Goto Line" => "跳到行",
        "Goto Position..." => "跳到位置…",
        "Goto Session" => "跳到会话",
        "Goto Session..." => "跳到会话…",
        "Goto Symbol" => "跳到符号",
        "Goto Symbol..." => "跳到符号…",
        "Goto Address Bar" => "跳到地址栏",
        // 这一行此前也叫「地址栏」，与上一行是同一个名字下的两件事。
        // 它做的是「把一行字当 shell 命令发出去」，所以叫命令行。
        "Command Line" => "命令行",
        // ── 视图 ──
        "Zoom" => "缩放",
        "Zoom In" => "放大",
        "Zoom Out" => "缩小",
        "Reset Zoom" => "重置缩放",
        "Margin" => "边距",
        "Margins" => "边距",
        "Margin Timestamp" => "边距：时间戳",
        "Margin Number" => "边距：行号",
        "Margin Fold" => "边距：折叠",
        "Margin Fold Column" => "边距：折叠标记",
        "Margin Symbol" => "边距：符号",
        "Margin Blank" => "边距：空白",
        "Syntax Schemes" => "语法配色",
        "Scheme List" => "配色列表",
        // View ▸ Syntax Schemes 的七个 scheme（参考按已安装配色展开）。
        "cmd" => "cmd 命令行",
        "dumb" => "dumb 哑终端",
        "linux" => "linux Linux 控制台",
        "macos" => "macos 苹果终端",
        "none" => "none 无配色",
        "powershell" => "powershell 脚本",
        "routeros" => "routeros 路由终端",
        "Page" => "分页",
        "Toolbar" => "工具栏",
        "Toolbar List" => "工具栏列表",
        "Toolbar Customize" => "自定义工具栏",
        "[Toolbar list is empty]" => "[工具栏列表为空]",
        "Customize…" => "自定义…",
        "Menu Bar" => "菜单栏",
        "Status Bar" => "状态栏",
        "Quick Bar" => "快捷栏",
        "Explorer" => "资源管理器",
        // `Filer` / `Outline` / `Sender` 的规范译法见下方「面板标题」一组
        // （文件 / 大纲 / 发送器）：键是英文原文，同一 key 重复登记时先出现的
        // 赢，这里若再写一遍「文件管理器 / 历史命令 / 发送」会让面板标题
        // 按哪条先出现而变，三组译文互相打架。
        "Toggle Menu Bar" => "显示菜单栏",
        "Toggle Status Bar" => "显示状态栏",
        "Toggle Quick Bar" => "显示快捷栏",
        "Toggle Sidebar" => "显示侧栏",
        // ── Mode / View 菜单按视觉基线去掉了动词前缀 ──
        // 键是英文原文，改文案等于改键：旧键连同 `Toggle` 一起删掉，
        // 不留两套说法（菜单上现在写的就是 `Hex Edit` / `Word Wrap` …）。
        "Hex Edit" => "十六进制编辑",
        "Word Wrap" => "自动换行",
        "Virtual Space" => "虚拟空间",
        "Multiple Caret" => "多光标",
        "Full Screen" => "全屏",
        "Always On Top" => "窗口总在最前",
        "Debug Mode" => "调试模式",
        "Highlight Caret Line" => "高亮光标行",
        "Toggle Left Docks" => "左侧面板",
        "Toggle Right Docks" => "右侧面板",
        "Toggle Bottom Docks" => "底部面板",
        "Left Docks" => "左侧面板",
        "Right Docks" => "右侧面板",
        "Bottom Docks" => "底部面板",
        "Toggle Tunnels" => "隧道总开关",
        "Tunnel Settings" => "隧道设置",
        "Panes" => "窗格",
        "Bars" => "栏",
        "Toggle Pane Explorer" => "窗格：资源管理器",
        "Toggle Pane Filer" => "窗格：文件",
        "Toggle Pane Outline" => "窗格：大纲",
        "Toggle Pane Sender" => "窗格：发送器",
        "Toggle Pane Session" => "窗格：会话",
        "Toggle Pane Shell" => "窗格：终端",
        "Toggle Pane Script" => "窗格：脚本",
        "Toggle Pane Transfer" => "窗格：传输",
        // ── 模式 / 工具 ──
        // `Local Mode` / `Remote Mode` 的译文在「状态栏」一节，键共用：
        // 菜单与状态栏说的是同一个模式，不该有第二份译法。
        "Focus Mode Settings" => "专注模式设置",
        "Focus Mode Settings..." => "专注模式设置…",
        "Sync Input" => "同步输入",
        "Sync Input..." => "同步输入…",
        "Focus Mode" => "专注模式",
        "Manage Tunnels" => "管理隧道",
        "Tunnels" => "隧道",
        "Tunnels..." => "隧道…",
        "Manage Triggers" => "管理触发器",
        "Manage One Keys" => "管理单键命令",
        // ── 视觉基线 Tool 菜单（对齐）──
        "OneKeys" => "单键命令",
        "OneKeys..." => "单键命令…",
        "Triggers" => "触发器",
        "Triggers..." => "触发器…",
        // ── 视觉基线 Selection 菜单平铺项 ──
        "Activate Next Selection" => "激活下一个选区",
        "Activate Previous Selection" => "激活上一个选区",
        "Lock Selection" => "锁定选区",
        "Drop Selection" => "放下选区",
        "Cancel Selection" => "取消选区",
        "Split Selection" => "拆分选区",
        "Invert Selection" => "反转选区",
        "Switch Stream And Column" => "流与列互换",
        "Exchange Caret And Anchor" => "交换光标与锚点",
        // ── 视觉基线 Goto 光标移动 ──
        "Char Left" => "左移一字符",
        "Char Right" => "右移一字符",
        "Line Up" => "上移一行",
        "Line Down" => "下移一行",
        // ── 视觉基线 Window 菜单 ──
        "Close Group" => "关闭组",
        "Windows Manager" => "窗口管理器",
        "Windows Manager..." => "窗口管理器…",
        "Highlight Text" => "高亮文本",
        "Highlight Text..." => "高亮文本…",
        "White Spaces" => "空白符",
        "Symbols" => "符号",
        "Folds" => "折叠",
        "Transfer Binary" => "二进制传输",
        "Send XModem" => "发送 XModem",
        "Send YModem" => "发送 YModem",
        "Send ZModem" => "发送 ZModem",
        "Receive XModem" => "接收 XModem",
        "Receive YModem" => "接收 YModem",
        "Receive ZModem" => "接收 ZModem",
        "Cancel Modem" => "取消 Modem",
        // ── 窗口 ──
        "Window Manager" => "窗口管理",
        "Window List" => "窗口列表",
        "Set Window Opaque" => "不透明",
        "Set Window Translucent" => "半透明",
        "Set Window Transparent" => "全透明",
        "Set Window Opacity" => "自定义不透明度",
        "Close Tab" => "关闭标签",
        "Close Active View" => "关闭当前视图",
        "Close All Views" => "关闭全部视图",
        "Close Active Group" => "关闭当前组",
        "Split View Horizontally" => "水平拆分视图",
        "Split View Vertically" => "垂直拆分视图",
        "Split Group Horizontally" => "水平拆分当前组",
        "Split Group Vertically" => "垂直拆分当前组",
        "Split Right" => "向右拆分",
        "Merge To Group" => "合并到组",
        "Move Group To Group" => "移动组到组",
        "Reset Layout" => "重置布局",
        "Lock Screen" => "锁定屏幕",
        "Screen Locked" => "屏幕锁定",
        "Password" => "密码",
        "Activate Next View" => "激活下一个视图",
        "Activate Previous View" => "激活上一个视图",
        "Pair" => "配对",
        "Close" => "关闭",
        // ── 帮助 / 命令面板 ──
        "About" => "关于",
        "Command Palette" => "命令面板",
        "Command Palette..." => "命令面板...",
        "Show Palette Command" => "面板：命令",
        "Show Palette Anything" => "面板：任意",
        "Anything Palette" => "任意面板",
        "Anything Palette..." => "任意面板...",
        "Palette: Anything" => "面板：任意",
        "Copy Session Name" => "复制会话名",
        "Copy Session Url" => "复制会话地址",
        // ── 面板标题（`PanelId::title`，也会出现在停靠条 / 浮动窗标题） ──
        // 这一组是 `Filer` / `Outline` / `Sender` 三条 key 的唯一规范译法
        // （文件 / 大纲 / 发送器），与上面视图组那三条冲突译文已删除。
        "Filer" => "文件",
        "Outline" => "大纲",
        "Sender" => "发送器",
        "Shell" => "终端",
        "Transfer" => "传输",
        "Sysmon" => "系统监控",
        "Name" => "名称",
        "Date" => "日期",
        // ── 面板 chrome：齿轮 / Filter / Filer 路径栏与状态行 ──
        "Size" => "大小",
        "items" => "项",
        "by" => "按",
        "Clear path" => "清空路径",
        "Up" => "上一级",
        "Refresh" => "刷新",
        "Sort" => "排序",
        "No outline items" => "没有大纲条目",
        // ── Filer 底栏三颗动作按钮 + 右键传输两项（键名照 windterm_en_zh.tsv）──
        "Download" => "下载",
        "Upload To Current Folder" => "上传到当前文件夹",
        "Sync Terminal Folder" => "同步终端文件夹",
        "Copy Directory Path To Terminal" => "将目录路径复制到终端",
        "Automatically Sync Terminal Folder" => "自动同步终端文件夹",
        // 灰显原因也取词：这两条在 TSV 里同样是原文字面。
        "No session" => "无会话",
        "Not available" => "不可用",
        // ── 关闭确认弹窗（关闭窗口 / 关闭会话）──
        "One or more sessions are opening," => "有会话正在打开，",
        "Do you want to close the current window?" => "要关闭当前窗口吗？",
        "Do you want to close the current session?" => "要关闭当前会话吗？",
        "Don't show this message again" => "不再显示此消息",
        "Yes" => "是",
        "No" => "否",
        // ── 底带齿轮菜单 ──
        "Split" => "拆分",
        "Float" => "浮动",
        // ── 状态栏 ──
        "Ready" => "就绪",
        "Ln" => "行",
        "Ch" => "列",
        "Local Mode" => "本地模式",
        "Remote Mode" => "远程模式",
        // ── 发送器（Sender）工具行 ──
        "Text" => "文本",
        "Hex" => "十六进制",
        "By:" => "按：",
        "Line" => "行",
        "Char" => "字符",
        "Count:" => "次数：",
        "Interval:" => "间隔：",
        "Targets:" => "目标：",
        "Current Session" => "当前会话",
        "Closed Session" => "已关闭会话",
        "Sessions In Current Group" => "当前组内的会话",
        "Sessions In Current Window" => "当前窗口内的会话",
        "Sessions In All Windows" => "所有窗口内的会话",
        "Selected Sessions" => "已选中的会话",
        "None" => "未选择",
        "No target session is selected" => "没有勾选任何目标会话",
        // ── 首选项 ──
        "Terminal Settings" => "终端设置",
        "Appearance" => "外观",
        "Terminal" => "终端",
        "Application" => "应用",
        "Language" => "语言",
        "Mono Font:" => "等宽字体：",
        "CJK Font:" => "中日韩字体：",
        "Cell Size:" => "单元格尺寸：",
        "Terminal Type:" => "终端类型：",
        "Scrollback:" => "回滚行数：",
        // 视觉基线：设计页左栏 13 项分类树 + Application 组三字段。
        // （Search / Text 两词菜单与别的页面已有，不在此重复。）
        "Proxy" => "代理",
        "Security" => "安全",
        "Tabs" => "标签",
        "Widgets" => "部件",
        "Auto Completion" => "自动补全",
        "Command History" => "命令历史",
        "Mouse Tracking" => "鼠标跟踪",
        "Binary" => "二进制",
        "Caret" => "光标",
        "Font" => "字体",
        "Highlight" => "高亮",
        "Wrap" => "换行",
        "Theme" => "主题",
        "Window opacity" => "窗口不透明度",
        "Transparent window" => "窗口透明",
        "* Requires a restart to take affect" => "* 需要重启才能生效",
        // ── 关于 ──
        "About WindTerm" => "关于 WindTerm",
        "WindTerm 2.6.1 Rebuilt" => "WindTerm 2.6.1 重建版",
        "A Rust & egui terminal emulator." => {
            "用 Rust 与 egui 净室复刻的 WindTerm。"
        }
        "Supports Local Shell, SSH, Telnet, TCP and Serial via portable-pty." => {
            "经 portable-pty 支持本地 Shell、SSH、Telnet、TCP 与串口。"
        }
        "Open project home" => "打开项目主页",
        // ── 首次启动：选择 profile 目录 ──
        "Choose Profiles Directory" => "选择配置文件目录",
        "Please choose your personal profiles directory; it will be used to store user preferences." => {
            "请选择您的个人资料目录，该目录将用于存储用户的偏好。"
        }
        "Application directory (A)" => "应用程序目录(A)",
        "User directory (H)" => "用户目录(H)",
        "Specified directory: (S)" => "指定目录：(S)",
        "Browse for the profiles directory" => "选择配置文件目录",
        "Directory path" => "目录路径",
        "A \".wind\" directory will be created in the selected directory." => {
            "在选定目录中新建 \".wind\" 目录。"
        }
        "Choose a valid directory." => "请选择一个有效目录。",
        "The selected directory is not writable." => "选定目录不可写。",
        "Failed to save the profile directory choice." => "保存配置文件目录选择失败。",
        // ── 不在菜单树里的 chrome：右键菜单 / 查找栏 / 浮层 / 面板 / 锁屏 ──
        "Activate" => "激活",
        "Close Others" => "关闭其他",
        "Reopen Closed" => "重新打开已关闭的会话",
        "Duplicate Session" => "复制会话",
        "Split Horizontally" => "水平分屏",
        "Split Vertically" => "垂直分屏",
        "Copy Session URL" => "复制会话地址",
        "Tab Color" => "标签颜色",
        // 标签右键菜单按原版 17 组对齐（缺能力的一项灰掉，不造假开关）。
        "Set Tab Color" => "设置标签颜色",
        "Rename View" => "重命名视图",
        "Duplicate SSH Channel" => "复制 SSH 通道",
        "Split To Group" => "拆分到组",
        "Move To Group" => "移到组",
        "Close All Views But Active" => "关闭除当前外的所有视图",
        "Close All Views To The Right" => "关闭右侧所有视图",
        "Default" => "默认",
        // 标签配色（TAB_COLORS 的 11 个具名色，第 0 项是 Default）
        "Red" => "红",
        "Orange" => "橙",
        "Yellow" => "黄",
        "Green" => "绿",
        "Teal" => "青绿",
        "Cyan" => "青",
        "Blue" => "蓝",
        "Purple" => "紫",
        "Magenta" => "品红",
        "Grey" => "灰",
        "White" => "白",
        // 标签右键 Set Tab Color ▸ 的原版 12 色 + 自定义 / 清除。
        "Color…" => "颜色…",
        "Dark Cyan" => "深青",
        "Deep Pink" => "深粉",
        "Forest Green" => "森林绿",
        "Goldenrod" => "金菊黄",
        "Indian Red" => "印度红",
        "Medium Orchid" => "中兰紫",
        "Medium Slate Blue" => "中板岩蓝",
        "Olive" => "橄榄绿",
        "Royal Blue" => "品蓝",
        "Steel Blue" => "钢蓝",
        "Empty" => "清除",
        // 标签右键 Sync Input ▸：四条通道 + 全部离开。
        "Join Channel A" => "加入通道 A",
        "Join Channel B" => "加入通道 B",
        "Join Channel C" => "加入通道 C",
        "Join Channel D" => "加入通道 D",
        "Leave All Channels" => "离开所有通道",
        // 标签右键 Split To Group ▸：四个方位。
        "Left Group" => "左侧组",
        "Right Group" => "右侧组",
        "Top Group" => "上方组",
        "Bottom Group" => "下方组",
        "Activate this pane" => "激活此窗格",
        // ：终端右键菜单的脚本入口 + 文件面板右键菜单的四项。
        // 对话框**正文**仍然只有英文（与 SSH 那几个窗口一致）；这里翻译的是
        // 菜单项这类「chrome」，它们和菜单栏里的条目是同一类东西。
        "Run Script" => "运行脚本",
        // `Tool ▸ Script` 子菜单；面板显隐的「Script」另有条目。
        "Stop Script" => "停止脚本",
        "Record Script" => "录制脚本",
        "New Script" => "新建脚本",
        "Manage Scripts" => "管理脚本",
        "Script file:" => "脚本文件：",
        // ADR-0031：触发器 / 快捷命令的嵌入式片段（源码与摘要同存配置）。
        "Run script" => "运行脚本片段",
        "Script source:" => "脚本源码：",
        "Run script fragment `{cmd}` (self-checked)" => "运行脚本片段 `{cmd}`（已自校验）",
        "Send Text" => "发送文本",
        "Type:" => "类型：",
        "Text:" => "文本：",
        "This session is read-only (Local mode); scripts will not run" =>
            "这条会话处于只读查看（Local mode），脚本不会执行",
        "This tab is stopping; wait for it to finish" => "这个页签正在停止，等它结束再运行",
        "Pick a script above first" => "先在上面选一个脚本",
        "Save the Python script before running it" => "请先保存 Python 脚本再运行",
        // 脚本面板工具条（`Record` / 单次授权折叠面板）属于 chrome，正文仍英文。
        "Record" => "录制",
        "Stop Recording" => "停止录制",
        "Nothing recorded (no keystrokes captured)" => "没录到内容（没有捕获到击键）",
        "Permissions (this run only)" => "权限（仅本次运行）",
        "Pick from script library" => "从脚本库选择",
        "Browse for a script file" => "浏览脚本文件",
        "Run options (this run only)" => "运行选项（仅本次运行）",
        "Pick a script, then press Run" => "先选一个脚本，然后点运行",
        "Run programs" => "运行程序",
        "Read clipboard" => "读取剪贴板",
        "Control window" => "控制窗口",
        "folder for file access" => "文件访问目录",
        "Writable" => "可写",
        "Sub-folders are included; `..` is rejected before comparing." =>
            "包含子目录；比较前会拒绝 `..`。",
        // 三处 Run 共用的预算档 / 拒绝排队提示 / 能力被拒时的可操作指引。
        // 这些开关是本项目为自动化安全加的，兼容终端没有对应概念。
        "Long-running" => "长跑模式",
        "10 min / 50M operations instead of 30 s / 1M" =>
            "10 分钟 / 5000 万次操作，而不是 30 秒 / 100 万次",
        "A script is already running; wait for it to finish" =>
            "已有脚本在跑；等它结束再试",
        "Permission denied? Declare it with // @cap in the script, or enable it under Script panel ▸ Permissions (this run only)." =>
            "权限被拒？在脚本里用 `// @cap` 声明，或在 Script 面板的「权限（仅本次运行）」里勾选。",
        // 脚本面板的自由路径行（本项目自己加的入口）。
        "Path:" => "路径：",
        "Browse…" => "浏览…",
        "/path/to/script.rhai (relative = script library)" =>
            "/path/to/script.rhai（相对路径按脚本库目录展开）",
        "— pick a script —" => "— 选择脚本 —",
        "New folder" => "新建文件夹",
        "Permissions" => "权限",
        "Delete" => "删除",
        "Find:" => "查找：",
        "Filter:" => "过滤：",
        // 行过滤栏右端的反转开关（与 Find 栏图标格同款绘制）。
        "Invert" => "反转",
        "Invert filter (grep -v): hide matching lines" => "反转过滤（grep -v）：隐藏命中行",
        "Find Previous (Shift+Enter)" => "上一个（Shift+Enter）",
        "Find Next (Enter)" => "下一个（Enter）",
        "Clear Screen" => "清屏",
        "In" => "放大",
        "Out" => "缩小",
        "Reset" => "重置",
        "Search commands" => "搜索命令",
        "Palette Anything" => "全局搜索",
        "Search all menu items" => "搜索所有菜单项",
        "No matches" => "没有匹配的项",
        "↑↓ Select · Enter Run · Esc Close" => "↑↓ 选择 · Enter 执行 · Esc 关闭",
        "{n} items, ↑↓ to scroll" => "共 {n} 项，↑↓ 滚动",
        "Line (0 = screen top, negative = history)" => {
            "绝对行号（0 = 当前屏首行，负数 = 历史）"
        }
        "Scrollback up to line {n}" => "可回看最远到第 {n} 行",
        "Enter an integer line number (may start with -)" => "请输入整数行号（可带前导 -）",
        "No open sessions" => "当前没有打开的会话",
        "Enter Jump · Esc Close" => "Enter 跳转 · Esc 关闭",
        "↑↓ Select · Enter Switch · Esc Close" => "↑↓ 选择 · Enter 切换 · Esc 关闭",
        " (disconnected)" => "（已断开）",
        "No active session." => "当前没有活动会话。",
        "Feed a control line:" => "输入控制行：",
        "Parse" => "解析",
        "No forwarding tunnel is running." => "当前没有运行中的转发隧道。",
        "Forwarding rules of the active session" => "当前会话的转发规则",
        "Stop" => "停止",
        "Restart" => "重启",
        "Add" => "添加",
        "Open" => "打开",
        // 脚本提问 / 文件框的提示行（`overlays/ask.rs`）。
        "Type a path:" => "输入路径：",
        "Duplicate" => "复制",
        "Move to" => "移动到",
        "Properties" => "属性",
        "New Group" => "新建分组",
        "Import" => "导入",
        "Shell Sessions" => "Shell 会话",
        "WindTerm Sessions" => "WindTerm 会话",
        "No session available" => "暂无可用会话",
        "Settings" => "设置",
        "Close sidebar" => "关闭侧边栏",
        "Filter" => "过滤",
        "Session Popup" => "会话菜单",
        "🔒 Screen locked" => "🔒 屏幕已锁定",
        "Enter the vault master password to unlock." => "输入保险库主密码以解锁。",
        "No vault yet — set a master password, or cancel to leave." => {
            "尚未创建保险库 — 设置主密码，或点取消退出。"
        }
        "Master password" => "主密码",
        "Wrong master password" => "主密码错误",
        "Unlock" => "解锁",
        "Create vault & unlock" => "创建保险库并解锁",
        "Cancel" => "取消",
        // ── 2026-12-01 OneKeys 新建方案模态框（`settings_live_onekeys_modal.rs`）。
        // 解锁框已随「页脚铜锁不再弹主密码」删除；`Master password:` 仍被
        // `vault.rs` 的 Authentication 页使用，保留。
        "Master password:" => "主密码：",
        "Enter a name for the new OneKey." => "为新 OneKey 输入名称。",
        "Name:" => "名称：",
        "Create" => "创建",
        // ── 会话树右键「Logon Script…」：菜单 / 对话框 / 提示 ──
        "Logon Script…" => "登录脚本…",
        "Logon script:" => "登录脚本：",
        "Takes effect on the next connect" => "下次连接时生效",
        "Session not found" => "找不到该会话",
        "Ok" => "确定",
        // 大写 OK 是 ask / 触发器等弹窗的按钮文案，与 Ok 同一个中文。
        "OK" => "确定",
        // 消息框按钮原文（`MessageButton::labels()`，大小写与标签一致）。
        "abort" => "中止",
        "retry" => "重试",
        "ignore" => "忽略",
        // ── 零散 ──
        "Not wired (placeholder)" => "未接线（占位）",
        "Not available in the current log state" => "当前日志状态下不可用",
        // 配置页底部条件状态块（只在有话要说时出现，英文原文保持不变）。
        "Status:" => "状态：",
        "File:" => "文件：",
        "Size:" => "大小：",
        "File" => "文件",
        "Network" => "网络",
        "System" => "系统",
        "Rename" => "重命名",
        "Remove" => "删除",
        "Property" => "属性",
        "Move" => "移动",
        // ── 18 个子菜单按 P1 补齐后的 56 条新文案 ──
        // 逐条逐页比对 `windterm-ui-screenshots/01-menu-bar/{session,selection,goto,view}/`。
        // 纯数字标签（2 / 7 / 8 / 10 / 16）没有可翻译内容，
        // 由 `every_visible_label_has_a_translation` 的字母判据豁免（见下方注释）。
        "Reopen Closed View" => "重新打开关闭的视图",
        "Clear Recent Urls" => "清除最近地址",
        // 工具栏地址行右端两颗方形按钮的 hover 文案（2026-11-29 四控件方案）。
        "Show candidates" => "显示候选列表",
        "Recent connections" => "最近连接记录",
        "Previous Char" => "上一个字符",
        "Previous Line" => "上一行",
        "Previous Page" => "上一页",
        "Previous Paragraph" => "上一段",
        "Next Char" => "下一个字符",
        "Next Line" => "下一行",
        "Next Page" => "下一页",
        "Next Paragraph" => "下一段",
        "Home Of Line" => "行首",
        "End Of Line" => "行尾",
        "Previous Word" => "上一个词",
        "Previous Word End" => "上一个词尾",
        "Previous Word Part" => "上一个词段",
        "Next Word" => "下一个词",
        "Next Word End" => "下一个词尾",
        "Next Word Part" => "下一个词段",
        "Previous Stuttered Page" => "上一个断续页",
        "Next Stuttered Page" => "下一个断续页",
        "Goto Previous Command" => "跳到上一条命令",
        "Goto Next Command" => "跳到下一条命令",
        "Previous Fold" => "上一个折叠",
        "Next Fold" => "下一个折叠",
        "Previous Scope" => "上一个作用域",
        "Next Scope" => "下一个作用域",
        "Previous Indentation" => "上一个缩进",
        "Next Indentation" => "下一个缩进",
        "Start Of Pair" => "配对起点",
        "End Of Pair" => "配对终点",
        "Previous Pair" => "上一对",
        "Next Pair" => "下一对",
        "Start Of Document" => "文档开头",
        "End Of Document" => "文档结尾",
        "8 Columns" => "8 列",
        "16 Columns" => "16 列",
        "24 Columns" => "24 列",
        "32 Columns" => "32 列",
        "1 Char" => "1 字符",
        "2 Chars" => "2 字符",
        "4 Chars" => "4 字符",
        "8 Chars" => "8 字符",
        "Line Endings" => "行尾符",
        "Column Marker" => "列标记",
        "Indent Guides" => "缩进引导线",
        "Wrap Symbols" => "折行符号",
        "Hide All" => "全部隐藏",
        "Show All" => "全部显示",
        "Show In Selection" => "在选区中显示",
        "Show In Line Start" => "在行首显示",
        "Show In Line End" => "在行尾显示",
        "Unfold" => "展开",
        "Fold Inside" => "折叠内部",
        "Unfold Inside" => "展开内部",
        "Fold All" => "全部折叠",
        "Unfold All" => "全部展开",
        // W2-b/c：命令面板的影子入口分组名与 tmux 面板菜单项。
        "Tab" => "标签",
        "Tmux Control Mode" => "tmux 控制模式",
        // hex 视图（`ui/terminal/bin.rs`）。整句那条必须整句进词表：它是一句
        // 提示，不拆成「选区」+「不可用」再拼——中文的语序拼不出来。
        "BIN" => "BIN",
        "bytes/row" => "字节/行",
        "bytes dropped" => "字节已丢弃",
        "base" => "进制",
        "group" => "分组",
        "needs a wider pane" => "需要更宽的窗口",
        "Bin history" => "十六进制历史",
        "bytes" => "字节",
        "scroll to bottom to follow" => "滚回底部继续跟随",
        "Selection and Find are unavailable in Bin mode (Mode ▸ Hex Edit to switch back)" => {
            "二进制模式下不能用选区与查找（菜单 模式 ▸ 十六进制编辑 可切回）"
        }
        // P9 快捷命令栏（`ui/shell/quick_command_bar.rs`）：配置弹层、溢出
        // 下拉与按钮提示。带 `{cmd}` 的那条整句进表，占位符交给调用方替换。
        "Configure command groups" => "配置快捷命令分组",
        "Show command groups" => "显示快捷命令分组",
        "Close quick command bar" => "关闭快捷命令栏",
        "Quick command bar settings" => "快捷命令栏设置",
        "More commands" => "更多命令",
        "Send `{cmd}` to the current session (no Enter)" => {
            "把 `{cmd}` 送进当前会话的输入行（不回车）"
        }
        // 独立弹窗的入口在底栏左侧配置菜单，不在 Preferences 那一页。
        "Edit commands" => "编辑快捷命令",
        "Open the quick command editor" => "打开快捷命令编辑器",
        "Default group is always shown" => "默认组始终显示，不能关闭",
        // ：视觉基线两份右键菜单里，菜单树没覆盖到的 5 条 chrome 文案。
        "Copy Command" => "复制命令",
        "Clear Scrollback" => "清除回滚缓冲",
        "Clear All" => "全部清除",
        "Show current session property" => "显示当前会话属性",
        "Url" => "地址",
        "Connect Time" => "连接时间",
        "Elapsed Time" => "已运行时间",
        "Buffer Lines" => "缓冲区行数",
        "Buffer Characters" => "缓冲区字符数",
        "Bytes" => "字节",
        "Session Triggers" => "会话触发器",
        "More" => "更多",
        // ：未挂接弹层（Outline ⋮ 菜单 + 地址栏下拉）的 chrome 文案。
        "Enable Symbol Preview" => "启用符号预览",
        "switch to tab" => "切换到标签页",
        "Opened" => "已打开",
        // 地址栏下拉第三段的分组名（`AddressKind::Host`）。
        // 另外两段 `Opened` / `Session` 已在上面 / 菜单词表里。
        "Host" => "主机",
        // ── 地址栏浮层（`apps/desktop/src/ui/address/`）──
        // 输入框占位、动作提示、`▾` 菜单三行、以及四条地址解析报错。
        // 报错里带 `{raw}` 的两条由 `plan::problem_text` 把用户敲的原话填回去。
        "Host, user@host, or pick a session" => "主机、user@host，或选一个会话",
        "connect" => "连接",
        "Session Properties" => "会话属性",
        "Clear Recent" => "清空最近使用",
        // 输入框右端 `>` 按钮的 hover 文案（点它把当前地址落地）。
        "Go to this session" => "跳转到这个会话",
        "Enter a host, or an address like ssh://user@host:22." => {
            "输入主机名，或形如 ssh://user@host:22 的地址。"
        }
        "This address has no host name." => "这个地址没有主机名。",
        "'{raw}' is not a port number (0-65535)." => "“{raw}”不是端口号（0-65535）。",
        "'{raw}' is not a valid user name." => "“{raw}”不是合法的用户名。",
        // ── D6：首次启动引导（`apps/desktop/src/ui/overlays/onboarding.rs`）──
        // 两页的全部文案。带 `{n}` / `{path}` 的两条整句进表：中文语序拼不出来，
        // 占位符由调用方替换（与 `… {n} items` 同一写法）。
        "Welcome" => "欢迎",
        "Detected hosts" => "探测到的主机",
        "Next" => "下一步",
        "Back" => "上一步",
        "Skip" => "跳过",
        "Finish" => "完成",
        "Import {n} sessions" => "导入 {n} 个会话",
        "From {path}" => "来自 {path}",
        "WindTerm can seed your session tree from the SSH hosts already configured on this machine. Passwords are never copied." => {
            "WindTerm 可以把这台机器上已配置好的 SSH 主机填进会话树。不会迁移任何密码。"
        }
        "No SSH hosts found — you can still add sessions from the sidebar later." => {
            "没有找到 SSH 主机 —— 之后仍可以从侧栏新建会话。"
        }
        // ── D6：预览窗（`apps/desktop/src/ui/overlays/preview.rs` + Filer 右键）──
        // 字符集名 / 图片格式 / `MiB` 单位 / 文件名 / 路径都是数据，不进词表。
        "Preview" => "预览",
        "Open Externally" => "用外部程序打开",
        "Only the beginning is shown" => "只显示了开头",
        "Binary file" => "二进制文件",
        "Empty file" => "空文件",
        "Cannot preview this file" => "无法预览这个文件",
        "Cannot decode this image" => "无法解码这张图片",
        "Image too large to preview" => "图片太大，未解码预览",
        "Could not open with the system default program" => "无法用系统默认程序打开",
        "Downloading to a temporary file" => "正在下载到临时文件",
        "Could not download the file" => "无法下载这个文件",
        "Not connected to SFTP" => "未连接 SFTP",
        // 本地 shell / 无 SFTP 的会话：Filer 跟本地目录，不需要 SFTP；
        // F8「同步终端文件夹」灰掉时要说清「没有远端可同步」，而不是怪 SFTP 没连。
        "No remote folder to sync" => "本地会话没有远端目录可同步",
        // ── 脚本编辑器（`apps/desktop/src/ui/overlays/script_editor.rs`）──
        // 语法高亮的颜色与 token 名是数据，不进词表；这里是窗口 chrome 与按钮。
        "Script Editor" => "脚本编辑器",
        "Run" => "运行",
        "Save As" => "另存为",
        "Save as:" => "另存为：",
        "● Unsaved" => "● 未保存",
        "(unsaved)" => "（未保存）",
        "This tab has no live session" => "这个标签页没有活着的会话",
        "Done" => "完成",
        "Failed" => "失败",
        "Go to line {n}" => "跳到第 {n} 行",
        // ── 「运行脚本」窗口的两份清单（`ui/terminal/script_library.rs`）──
        // 列头 + 两种空态。文件名是**数据**，不进词表。
        "Library" => "脚本库",
        "Recent" => "最近",
        "no scripts in library" => "脚本库里还没有脚本",
        "nothing run yet" => "还没有跑过脚本",
        // ── 隐藏末页 Preferences ▸ Script & API ──
        // 只读状态页的页名 / 分组 / 状态行 / 按钮 / 来源说明。数值、文件名与
        // 路径是数据（含 `PATH`），不翻译。ADR-0030 后控制面没有 token 文件，
        // 旧的 token 词条已删；准入口径按 UNIX 0600 / Windows 用户目录 ACL 写。
        "Script & API" => "脚本与 API",
        "Scripts" => "脚本",
        "Script Panel" => "脚本面板",
        "Bridge API" => "桥接 API",
        "Python" => "Python 解释器",
        "Registered scripts" => "已注册脚本",
        "Recent runs" => "最近运行",
        "Library files" => "库内脚本文件",
        "Trigger rules" => "触发器规则",
        "Control endpoint" => "控制端点",
        "Peer gate" => "对端准入",
        "Loopback peer + Unix 0600 / Windows user-dir ACL key file + HMAC challenge + unlocked screen (fail-open if undetectable; defense in depth)" => {
            "回环对端 + Unix 0600 / Windows 用户目录 ACL 密钥文件 + HMAC 挑战 + 未锁屏（探测不到时放行，纵深防御）"
        }
        "Python interpreter" => "Python 解释器",
        "Environment override" => "环境变量覆盖",
        "PATH fallback" => "PATH 查找",
        "Not found on PATH" => "PATH 中未找到",
        "Quick Commands" => "快捷命令",
        "Read-only. Buttons open the existing managers." => "只读。按钮会打开已有的管理器。",
        _ => en,
    }
}

#[cfg(test)]
mod tests {
    use super::zh;

    /// `match` 里写重复 key 不会报编译错：**先出现的赢**，于是同一句英文
    /// 在不同位置会显示两种中文，改哪一处都不生效。这里从源码里逐行取
    /// `"原文" =>` 的 key，重复即红；注释行不算（`//` 里经常引用旧键）。
    #[test]
    fn no_duplicate_translation_keys() {
        let source = include_str!("zh.rs");
        let mut seen = std::collections::BTreeSet::new();
        let mut duplicates = Vec::new();
        for line in source.lines() {
            let line = line.trim();
            if line.starts_with("//") {
                continue;
            }
            let Some((lhs, _)) = line.split_once("=>") else { continue };
            let lhs = lhs.trim();
            let Some(key) = lhs.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
                continue;
            };
            if key.is_empty() {
                continue;
            }
            if !seen.insert(key) {
                duplicates.push(key.to_string());
            }
        }
        assert!(!seen.is_empty(), "词表不该是空的（源码读取失败也要红）");
        assert!(duplicates.is_empty(), "重复 key：{duplicates:?}");
        // 三组曾经冲突的译文按规范只留一份。
        assert_eq!(zh("Filer"), "文件");
        assert_eq!(zh("Outline"), "大纲");
        assert_eq!(zh("Sender"), "发送器");
    }
}
