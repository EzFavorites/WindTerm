//! OSC 133 命令块前置解析器（看门狗，不改变字节流）。
//!
//! 为什么必须有它：上游 `alacritty_terminal` 0.26 **完全不支持 OSC 133**——
//! `term/mod.rs` 全文没有 `133` / `shell integration` / `prompt_start`，也没有
//! 对应 `Event` 变体（对比 OSC 52 有 `clipboard_store`、OSC 0/1/2 有 `set_title`、
//! BEL 有 `bell()`，说明「支持某 OSC 就会有 handler」的推断成立）。因此
//! blueprint 原写的「`Handler::osc_dispatch` 拦截」不可行：没有回调入口。
//!
//! 设计选择：**旁路观察，原样透传**。
//! 解析器只旁听字节流、报告标记与它在本次输入中的**字节偏移**，
//! **一个字节都不修改**。调用方据此把同一段输入切成若干片顺序喂给上游，
//! 切分顺序与原始字节完全一致，因此显示结果不受影响——即使解析器有 bug，
//! 最坏也只是标记错位，而不是花屏。
//!
//! 为什么需要偏移而不只是「有没有标记」：标记必须锚定在**它出现那一刻**的
//! 光标行。若等整段 `feed` 结束后再取光标行，前面 `\r\n` 已经把光标推走了，
//! 标记会全部落到最后一行。按偏移分段推进可让锚点精确。
//!
//! 序列格式（xterm shell integration）：
//!
//! ```text
//! ESC ] 1 3 3 ; <A|B|C|D>[;params] (BEL | ESC \)
//! ```
//!
//! - `A` 提示符开始  - `B` 提示符结束（命令开始）
//! - `C` 命令输出开始 - `D;<exit>` 命令结束（携带退出码）

/// 命令块标记种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellMark {
    /// `A`：提示符开始。
    PromptStart,
    /// `B`：提示符结束，即将执行命令。
    PromptEnd,
    /// `C`：命令输出开始。
    CommandStart,
    /// `D`：命令结束，携带退出码（缺省视为 0）。
    CommandEnd(i32),
}

/// 一条带位置锚点的标记。
///
/// `grid_line` 用上游 `Line` 的绝对值（负数表示仍在 scrollback 中）。
/// 这是**稳定锚点**：reflow 改变的是行的物理位置，不是行的身份；用 Grid 行号
/// 绑定标记，缩放后仍然指向同一条逻辑行。这正是 blueprint 5.1 要的语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkAt {
    pub mark: ShellMark,
    pub grid_line: i32,
}

/// 解析结果：标记 + 它在输入缓冲区中的起始偏移（`ESC` 的下标）。
///
/// 偏移的用途是把输入按标记切开，逐段喂给上游，从而在正确时刻取光标行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkHit {
    pub mark: ShellMark,
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    /// 已见到 `ESC ]`，等待首个内容字节。
    Osc,
    /// 正在累积 OSC 内容。
    OscBody,
    /// OSC 内遇到 ESC，可能是 ST（`ESC \`）的开头。
    OscEsc,
}

/// 前置解析器。可跨多次 `feed` 累积（序列被 chunk 边界切断也能识别）。
pub struct Osc133 {
    state: State,
    body: Vec<u8>,
    /// 只在 OSC 133 被识别时置位，避免把普通 OSC 的尾部当标记解析。
    enabled: bool,
    /// 当前序列 `ESC` 在**本次**输入中的下标。跨 chunk 延续时为 0。
    seq_start: usize,
}

impl Default for Osc133 {
    fn default() -> Self {
        Self::new()
    }
}

impl Osc133 {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            body: Vec::with_capacity(64),
            enabled: false,
            seq_start: 0,
        }
    }

    /// 扫描一段字节，返回其中的标记及其偏移。
    ///
    /// 不返回「清洗后的字节」——本解析器不改字节流。调用方仍按原顺序把
    /// `bytes` 喂给上游，只是可以按 `offset` 分段推进。
    pub fn scan(&mut self, bytes: &[u8]) -> Vec<MarkHit> {
        let mut hits = Vec::new();

        for (i, &b) in bytes.iter().enumerate() {
            match self.state {
                State::Ground => {
                    if b == 0x1b {
                        self.state = State::Esc;
                        self.seq_start = i;
                    }
                },
                State::Esc => {
                    if b == b']' {
                        self.state = State::Osc;
                        self.body.clear();
                        self.enabled = false;
                    } else if b != 0x1b {
                        self.state = State::Ground;
                    } else {
                        // 连续 ESC：把起点更新为最新的这一个
                        self.seq_start = i;
                    }
                },
                State::Osc => {
                    self.state = State::OscBody;
                    self.push_body(b, &mut hits);
                },
                State::OscBody => {
                    self.push_body(b, &mut hits);
                },
                State::OscEsc => {
                    if b == b'\\' {
                        // ST 终止（`ESC \`）：与 BEL 等价地产出标记。
                        if self.enabled {
                            if let Some(mark) = self.parse_body() {
                                hits.push(MarkHit { mark, offset: self.seq_start });
                            }
                        }
                        self.state = State::Ground;
                    } else if b == 0x1b {
                        self.seq_start = i;
                        self.state = State::Esc;
                    } else {
                        self.state = State::Ground;
                    }
                },
            }
        }

        hits
    }

    fn push_body(&mut self, b: u8, hits: &mut Vec<MarkHit>) {
        match b {
            0x07 => {
                // BEL 终止。
                if self.enabled {
                    if let Some(mark) = self.parse_body() {
                        hits.push(MarkHit { mark, offset: self.seq_start });
                    }
                }
                self.state = State::Ground;
            },
            0x1b => {
                // 可能是 ST 的开头。
                self.state = State::OscEsc;
            },
            _ => {
                // 限制长度：OSC 133 的正常内容极短；异常长的序列（例如 OSC 52
                // 的大段 base64）不该被长期缓存。超过上限就放弃本次识别，但仍
                // 继续吃到终止符——不修改字节流，所以放弃是安全的。
                if self.body.len() < 64 {
                    self.body.push(b);
                    if self.body.len() == 4 && &self.body[..] == b"133;" {
                        self.enabled = true;
                    }
                } else {
                    self.enabled = false;
                }
            },
        }
    }

    /// 解析 `133;<X>[;...]` 的主体。
    fn parse_body(&self) -> Option<ShellMark> {
        let s = std::str::from_utf8(&self.body).ok()?;
        let rest = s.strip_prefix("133;")?;
        let mut parts = rest.split(';');
        let kind = parts.next()?;
        match kind {
            "A" => Some(ShellMark::PromptStart),
            "B" => Some(ShellMark::PromptEnd),
            "C" => Some(ShellMark::CommandStart),
            "D" => {
                let code = parts.next().and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
                Some(ShellMark::CommandEnd(code))
            },
            _ => None,
        }
    }
}
