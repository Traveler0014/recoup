# 验证

> 本文件说明**怎么自证**，而不是"看起来对"。每条都给"应该看到什么"；
> **没看到就是没通过**，不要靠推测。所有命令见 `README.md`。

## 1. `recoup selftest`：这台机器哪些信号可用

逐行核对（每行都有"可用/不可用"，不猜）：

| 行 | 通过标准 |
|---|---|
| `[配置] … 0 错误 0 警告` | 不为 0 先修配置（每条诊断带 `文件:行:列`） |
| `[数据] 写入探测 可用` | 不可写则数据会丢 |
| `[信号] idle …` | 有秒数即可用（`GetLastInputInfo`） |
| `[信号] 锁屏` + `锁屏原始值` | **先看"本进程 session"是不是你正在用的那个会话**（通常是 `Console`），再看 `ConnectState`：`0`=Active，`4`=Disconnected=锁屏。若读的是别的会话（如 RDP 断开的控制台），说明取值口径错了 |
| `[强证据可用性]` | 锁屏 / 显示器熄灭 都应是"可用"；不可用就认它的现实——那类证据不会进账 |
| `[渲染] 首帧耗时` | 应是几百毫秒量级（冷启动接近 1 秒）——这就是窗口必须**预建预热**的理由 |
| `[渲染] 眨眼层(开)` | `p50` 应为个位数毫秒；`稳态空闲 CPU` 应接近 0（常驻层是事件驱动的，不是 60fps 空转） |
| `[渲染] 眨眼层(关)` | 对照：不建常驻层时内存/CPU 的数字（用来判断这份常驻成本是否值得） |
| `[渲染] 显示器唤醒` | 若 `powercfg` 需要管理员则外部证据不可得（不假装通过）；构造性证据：本仓不调用 `SetThreadExecutionState`/`PowerCreateRequest` |

`powercfg` 的外部复核（管理员终端，warm-idle 时跑）：
```powershell
powercfg /requests      # 输出里不该出现本程序
```

控制台出现 `Failed to unregister class Chrome_WidgetWin_0. Error = 1412` 时**可忽略**：
那是 Chromium/WebView2 在**进程收尾**时的噪音（1412 = 类不存在）。

## 2. `recoup watch`：锁屏链路（唯一的外部证据）

一行一个状态变化。做四个动作，每行都该出现：

| 动作 | 应该看到 |
|---|---|
| 按一次 `Win+L`，等 2 秒再解锁 | `lock on` → `lock off`；解锁后 `event away_observed（强证据；away=…s）` |
| 让显示器自动熄灭再唤醒 | `display on → off` → `display on`（`dimmed` 同样算强证据） |
| 全屏播一个视频再退出 | `suppression enter(fullscreen)` → `suppression exit` |
| 什么都不做 10 分钟 | `idle` 档位逐级上升；到阈值出现 `away_observed（弱证据）`——**只还债、不清连续段** |

没看到 `lock on/off` = 锁屏链路没通，长休息（`enforce = away`）就永远无法达标。
把原始输出留一份，它是排查的唯一依据。

## 3. `recoup preview`：绕开环境做视觉验收（不记账）

视觉验收**不能依赖环境状态**（机器正处在抑制态是正确行为，但那等于把自证权交给运气）。
预览绕过抑制与调度、**不写任何账本事件**：

```
recoup preview --preview bar   --seconds 20      # 预告条
recoup preview --preview hud   --seconds 20      # 角落 HUD（credit 实时表）
recoup preview --preview dim   --seconds 15      # dim 面
recoup preview --preview blink --seconds 20      # 眨眼
recoup preview --preview full  --seconds 15      # 整条链
```

调试档（"看不见"永远要能区分**没画** 和 **画了但看不见**）：

- `--fill`：把条画成**不透明纯色块**，先证明窗口能画、位置对、尺寸对；
  再调回设计值（极暗 + 低 alpha）。
- `--facts`：打印窗口自述（`IsWindowVisible` / `GetWindowRect` / ex-style / layered alpha），
  与桌面合成像素**并排看**。

采样要比**矩形内的像素分布**（分类计数 / 平均值），不要比单点——纯色桌面上单点没有区分度。

## 4. `recoup bench`：延迟分布与故障注入

```
recoup bench --runs 10                  # 眨眼延迟 p50/p95 + 常驻层 CPU/内存
recoup bench --layer off                # 对照：不建常驻层
recoup bench --stall                    # 故障注入：页面活着、画布全黑、但不再上报进度
recoup bench --kill-mid-blink           # 故障注入：杀掉 WebView2 渲染进程
```

`--stall` 是**唯一能端到端验证看门狗**的注入：此刻页面还活着且全黑，
**只有宿主的看门狗能解除黑屏**。通过标准（实测口径）：

| 时刻 | 事件 |
|---|---|
| ~0.5s | 页面画出全黑 |
| ~1.1s | 宿主看门狗触发（= 收拢时长 + 余量，与预算一致） |
| ~1.1s+ | 屏幕恢复（`ShowWindow(SW_HIDE)`） |

杀进程那条**证明不了看门狗**：透明窗口一失去内容，桌面自己就透出来了。
它测的是另一件事（渲染进程崩溃的表现），别把它当成兜底证据。

## 5. `recoup report`：结论怎么读

`recoup report` 按 `trusted_mode` **分成基线 / 干预两列**（分段依据是 `config_reloaded`
里那次键变更），每列给六组数字，并**直接给 A1/A2/A3 的判定**：

- **A1** 债只在被验证的休息后减少（干预期里债被清空过，且清空伴随新离席证据）；
- **A2** 关掉 UI ≠ 义务解除（跳过/超时发生时 `debt > 0` 的比例，以及之后债是否继续涨）；
- **A3** 跳过必须带理由（空理由恒为 0；用户理由 vs `emergency`/`forced`/`hold_end` 分开）。

末尾的**数据质量**一节里，`rejected_overlaps > 0` 是**采集层区间划分出错**的告警，
不是统计——它必须显眼。

## 6. 机制验收（不测"弹了多少次"）

| 编号 | 判据 | 检验方式 |
|---|---|---|
| A1 | 债只在 `credited_s > 0` 的休息后减少 | 工作 30 分钟 → 债 30s；一次有证据的微休息 → 债下降；零信用的"完成"（打字穿过）→ 债不动 |
| A2 | 关掉 UI ≠ 义务解除 | 跳过 / 什么都不做 / 进程被杀：债都不动，且跳过计数 +1 |
| A3 | 跳过必须带理由 | 代码里不存在无理由路径；`skips.reason_id` NOT NULL；系统路径用固定常量 |
| A4 | 三层各自成立 | 微：不遮挡、无按钮、自动恢复；短：长按 ≥1.2s 才能提前结束；长：只在真实离席时计时（键鼠输入暂停） |
| A5 | 离席是验证出来的 | 强证据（锁屏/熄屏）满额清零连续段；弱证据（屏幕亮着但空闲）只还债、**不清零** |
| A6 | 主题挂了账本也对 | 塞一个 sleep 的主题：核心按 `theme_ready_timeout` 照常计时、照常记账、记 `theme_timeout` |
| A7 | 回程零成本 | 休息开始时记住前台窗口，回来先贴给用户 |
| A8 | 配置是唯一事实源 | `config check` 打印每个生效值及其来源；改 TOML 无需重启（热更范围见 `docs/themes-and-config.md`） |

## 7. 出问题怎么回滚

| 症状 | 处理 |
|---|---|
| 屏幕上出现不该有的黑幕 | 看门狗应在 ~1.1 秒内收掉（已实测）；仍不消失就按应急组合键，再不行结束进程——**账不会坏**（事件是 append-only 追加写的） |
| 过场层一次崩溃后不再眨眼 | 设计如此：本会话降级为无过场（数据仍在记），并在事件里留痕 `iris:disabled_for_session` |
| 配置改坏 | `recoup config check` 看 `文件:行:列`；`config init --config 新路径` 生成干净版本对照 |
| 数据看着不对 | 先复制一份 `recoup.sqlite` 再看；确认无误后删掉重来 |
| 想让它安静但继续记账 | 托盘 → 暂停（**暂停期间仍然记账**，不是刷账户的后门） |
