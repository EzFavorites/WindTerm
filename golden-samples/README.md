# golden-samples · 阶段 0 夹具

**契约，不是测试。** 一份夹具 = 一段固定字节流 + 一份**手算**的期望状态。
规范在 `../terminal-refactor-04-golden-samples.md`（格式 v1 / 冻结协议 / 验收标准）。

```
cases/*.json        16 份夹具（P0 11 / P1 5）
SHA256SUMS          冻结后的唯一真相
bootstrap.py        一次性生成器 —— 冻结后禁止重跑
validate.py         契约校验；--seal 重新冻结
```

## 三条规矩

1. **期望值从规范推导，不从内核导出。** 当前内核行为本身有错，把它跑一遍存成期望
   等于把 bug 写成契约。`bootstrap.py` 里没有一行 VT 代码，全部是 ASCII 宽度手算。
2. **算不出来的留白。** DA2 的版本串、依赖宿主像素的 `CSI 14t` 登记在
   `pending_upstream_capture` 里，不伪造具体字节。
3. **改了夹具就要重签。** `validate.py --seal` 之后提交，commit message 标
   `golden: <reason>`。不重签的话 `scripts/verify.sh` 3b 步会红——这是设计，不是障碍。

## 跑

```bash
python3 golden-samples/validate.py            # 契约（SHA256SUMS 必须对得上）
python3 golden-samples/validate.py --seal     # 重新冻结（改动夹具后）
cargo test -p term-screen --test golden_samples   # 语义（16 份夹具驱动上游内核）
```

执行器按目录遍历，不硬编码 id：清单一致性由 `validate.py` 守，只有一个来源。
