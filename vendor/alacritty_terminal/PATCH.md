# alacritty_terminal 0.26.0 本地补丁

本目录是 crates.io 上 `alacritty_terminal 0.26.0` 的 `src/` 原样拷贝，加**一处**改动。
根 `Cargo.toml` 用 `[patch.crates-io]` 指到这里。

## 改了什么

`src/grid/mod.rs`：

| 位置 | 改动 |
|---|---|
| `Grid` 结构体 | 新增私有字段 `scrolled: u64`，`serde(skip)` |
| `Grid::new` | 初始化为 0 |
| `Grid::scroll_up` | 在 `region.start == 0` 分支里累加 `self.scrolled += positions` |
| 新增 `Grid::total_scrolled()` | 读取该计数器 |

一共 4 处、约 12 行，没有改动任何既有逻辑。

## 为什么必须改

scrollback 到达上限后，`history_size()` 恒定不变。`Grid` 既不暴露
`Storage::zero`（而且它是模 `inner.len()` 回绕的，`truncate()` 还会归零），
也不发任何滚动事件。于是应用层**完全没有**「这一批字节把几行推出了历史」的
信息——`term_screen::RowMeta` 的绝对行号只能停在原处。

实测（`history` 上限 8、可见 4、喂 40 行）：

```
history=8  row_times=[(0,1000) … (10,1010)]
```

第 12 行之后的所有行都没有时间戳，而且侧表里的 `(abs_row, time)` 全部挂在了
早已滚走的那几行上。装订线的时间列、OSC 133 命令块、软折续行会一起错位，
错位量随会话时长无界增长。

## 为什么不绕开

考虑过的替代方案，全部不成立：

| 方案 | 为什么不行 |
|---|---|
| 比对顶部行内容推断滚动量 | 重复内容（`yes`、重复日志）下任何偏移量都能自洽，无法判定 |
| 在 `vte::ansi::Handler` 上包一层计数 | 需要转发 58 个方法（漏一个就是静默丢功能），且 autowrap 是 `Term` 内部调 `linefeed`，包装器看不见 |
| 用很大的 `max_scrollback` 让封顶不发生 | 内存随行数线性涨（10 万行 × 120 列 ≈ 190MB），只是推迟问题 |
| 把绝对行号换成「窗口坐标」 | 属性仍然错位，只是不再有「行号冻结」这一个可见症状 |

## 升级时怎么办

1. 把新版 crate 的 `src/` 覆盖进来；
2. 在新版 `src/grid/mod.rs` 里按上表重做一遍；
3. 跑 `cargo test -p term-screen --test u6_scrollback_trim` —— 这条测试断言的就是
   「`total_scrolled` 的差值与侧表推进量一致」，补丁掉了会直接红。

`Cargo.toml` 取自 `Cargo.toml.orig`（未经 cargo 规范化，保留上游原始依赖声明）。
