# ADR-0032 · egui / eframe 升到 0.35，语义差异逐条对齐旧观感

- 状态：已采纳

## 背景

桌面 UI 停在 egui 0.29。0.35 是 **MSRV ≤ 1.94 的最后一档**（0.38 要求 rustc 1.95，而全仓 MSRV 与本机工具链都是 1.94），且它内部的 winit 0.30.13 与现有 `Cargo.lock` 完全一致——升级面最小的一档。

代价是这中间夹着一次**框架级迁移**，不是版本号加几。按编译错误聚类，实际要处理的是四类：

1. **入口换了**：`eframe::App::update(&mut self, ctx, frame)` → `ui(&mut self, ui, frame)`。面板不再挂 `Context`，而挂一棵**根 `Ui`**。
2. **弹层换了**：`Memory` 上的 `open_popup` / `is_popup_open` / `close_popup` 全部私有化，改成 `egui::Popup` 的静态方法；`menu::bar` / `menu::menu_custom_button` 换成 `MenuBar` / `MenuButton`；`TopBottomPanel` / `SidePanel` 收敛成 `egui::Panel`。
3. **单位换了**：`Rounding` → `CornerRadius`（字段 `f32`→`u8`）、`Margin` 字段 `f32`→`i8`、`Shadow::offset` → `[i8; 2]`；`rect_stroke` / `painter.rect` 新增 `StrokeKind` 参数。
4. **字体与滚轮换了**：`FontData` 变成 `Arc<FontData>`，只读 `fonts()` 不能再 layout，一律 `fonts_mut()`；`InputState::raw_scroll_delta` 被删，只剩惯性平滑后的 `smooth_scroll_delta`。

首编译 601 个错误。逐条机械迁移之后，剩下的是**行为差异**——编译能过、测试会红。本篇记录这些差异和取舍，而不是逐行列改动。

## 决策

**升级只换 API 与框架内部实现，不换像素。** 凡 0.35 的行为与 0.29 不同、且会改变观感或交互的地方，都在我们自己的代码里补回 0.29 的语义，而不是改测试的期望值。唯一例外是「差异来自 0.29 的实现巧合、而非产品意图」的判定，必须在下面逐条写明理由。

### 逐条对齐（改代码）

1. **`rect_stroke` 一律补 `StrokeKind::Outside`。** 0.29 的 `RectShape::stroke` 与 tessellator 内部固定走 `PathStroke::from(stroke).outside()`，所以 0.29 的语义就是 Outside。89 处调用点统一补 Outside，描边才落在原来那一像素上（Inside 会让 1px 描边整体内缩一格，边框看着变细）。
2. **终端滚轮从原始事件自己累加。** `smooth_scroll_delta` 是给惯性滚动用的：一帧只放出 `exponential_smooth_factor` 那一小段，对终端是错的语义——终端滚动必须**行对齐**。新增 `ui/wheel.rs`，从 `raw.events` 里的 `MouseWheel` 自行累加（Point/Line/Page 三种单位换算），替换 `pane.rs` / `pane_scrollbar.rs` / `filer_view.rs` 三处读取点。不这么做，四舍五入到 0 行，滚轮直接失效。
3. **`TextEdit` 的 `margin` 合进 `frame` 的 `inner_margin`。** 0.35 在给了 `frame` 之后**不再读 `margin`**（`frame.unwrap_or_else(|| Frame::new().inner_margin(margin))`）；0.29 里这两件事分开算：`margin` 决定正文内边距、`frame` 只管背景。地址栏激活态因此丢了 10pt 水平内缩，且正文行高（15）比框高（14）大时 AtomLayout 把 galley 顶到上缘（不再像 0.29 那样溢出居中），整行低 2.5pt。把旧 `margin(10, v)` 写进 `Frame::NONE.inner_margin` 即可回到原位。
4. **`eframe` 显式保留 `glow`。** 0.29 的默认渲染后端是 glow，0.35 改成了 wgpu。换后端会同时动 sRGB、透明窗口混合与字形光栅——那是另一件事，不该混进这次提交。`Cargo.toml` 里 `default-features = false` 并显式列出 `glow`。
5. **`menu_compat` / `root_ui` 两个薄适配层。** 前者把 `MenuButton::ui` 的 `(Response, Option<InnerResponse>)` 元组包成具名字段，7 处调用点因此不必改；后者给「手里只有 `Context`、但要调 `CentralPanel::show(ui, ..)`」的两处（锁屏覆盖层、立即视口夹具）造一棵根 `Ui`。

### 认定是「0.29 的实现巧合」（改期望值）

三条，都写在对应测试的注释里：

1. **弹层行的首次点击。** 0.35 的 `Area` 首帧是 sizing pass：那一帧里弹层内容不参与命中测试（`Response::contains_pointer()` 为 false），紧接着按下会被整个吞掉。0.29 没有 sizing pass，所以「开菜单 → 下一帧就按」能中。真实点击不会隔一帧就按（人要移动、要看），所以这不是产品行为差异。测试改成每次点击前先让弹层落地一帧，并且**每次点击前都确认菜单开着**（点到菜单外面会 `CloseOnClick` 关掉它，旧写法只在一整行扫完才重开，能不能点到行里全靠第一枪落在菜单内——那是几何巧合，不是判据）。
2. **关菜单后 hover 的恢复时机。** 0.29 的 `Area` 关掉之后命中测试要晚一帧才追上（上一帧的弹层还压在上面），所以那时「菜单刚关那一帧不许画缩略图」。0.35 把弹层换成 `Popup`：关掉的当帧该层就从 `visible_layer_ids` 里消失，hover 是真的恢复了，再压一帧反而会闪。测试仍钉住顺序（菜单确实关掉之后才准画），不再钉「必须多等一帧」。
3. **widget 坐标量化从 1 点变成 1/32 点。** 0.35 起所有 widget 坐标在 `Layout::align_size_within_rect` 等位置按 `emath::GUI_ROUNDING` 量化，`set_width(168.94)` 之后读回来是 `168.9375`。判据改成「半个量化格」（`GUI_ROUNDING / 2`），仍钉住「可用宽必须等于内容宽」，不跟量化较劲。

另有一条**不是巧合、但确实是 8bit 固有误差**：`ecolor` 0.29 的 `from_rgba_unmultiplied` / `to_srgba_unmultiplied` 走线性空间（`Rgba`，f32），半透明往返一次能原样回到 27；0.35 改成 gamma 字节空间（`value * a/255` 再 `value * 255/a`），`8/77` 这一档往返掉 1 个色阶（27 → 26）。窗口透明度测试因此允许 1 个色阶，并**加断言证明不会累积漂移**（再走一轮 0.3 → 1.0 必须停在同一个字节上）——真正要钉的是「会不会一路往下漂」，生产上 `apply_ui_style` 每帧从调色板整体重建，只受这一跳。

### 不变式

1. **像素等价优先于「用上新 API」。** 能补回 0.29 语义的，就不改期望值；只有能论证「差异来自 0.29 的实现细节」的才改期望值，且必须在测试注释里写出机制（不是「升级导致，已更新」）。
2. **渲染后端不变。** 升级提交里 glow 不变；换 wgpu 单独一次提交，单独一轮像素复测。
3. **弹层的关闭策略不变。** `PopupCloseBehavior` 用默认 `CloseOnClick`（与 0.29 菜单一致：点菜单内外都关），不借升级顺手改成 `CloseOnClickOutside`。
4. **测试红项必须先定因再改。** 一条红项要么是「我们漏了语义」，要么是「0.29 巧合」，两类修法不同，不许混着改。

## 后果

正面：

- 拿到 0.35 的 IME 能力：`ImeEvent::Preedit { text, active_range_chars }` 与 `ViewportCommand::IMERect/IMEAllowed/IMEPurpose` 都在，S1（IME overlay）不必再等框架。0.38 才有、但 0.35 没有的是 `DeleteSurrounding`，S1 已裁定忽略。
- 依赖树干净：winit 0.30.13 与升级前一致，没有引入第二份窗口后端。
- 三处「我们自己补回的语义」都有明确注释与对应的回归测试，下次再升级时能直接看出哪些是框架债、哪些是产品意图。

代价：

- 三处测试期望值必须带机制说明，否则下一个人会以为是在「迁就框架」而改回去。
- `ui/wheel.rs` 是**替框架补语义**：0.35 认为平滑滚动是唯一正确答案，我们需要原始增量。这段代码在升级后仍然存在，不是临时补丁。
- `GUI_ROUNDING` 量化是**全局**的：任何依赖「设宽之后读回来完全相等」的判据都会差半个量化格。已知且只影响这类断言，不影响像素（量化格 1/32 点）。

## 备选方案与否决理由

- **上 0.38**：`rust-version = "1.95"` 高于全仓 MSRV 1.94，要连带升工具链与 CI，且 0.38 的 winit 与现有 lock 不一致。为一个用不到的 `DeleteSurrounding` 不值得。
- **留在 0.29、只把 IME 用别的方式硬做**：0.29 的 `ImeEvent` 没有 `active_range_chars`，预编辑串无法与候选窗对齐，S1 必然要重做一遍。
- **顺手切 wgpu**：会把 sRGB、透明窗口混合、字形光栅三件事混进升级提交，一旦视觉回归变红无法判断是谁的锅。
- **把 `smooth_scroll_delta` 加个积分器凑回原始增量**：积分器要维护状态、且有累积误差；直接读 `raw.events` 是精确的，代码也更短。
