# 事件与数据库参考

## 事件流

`events` 表是唯一事实来源。事件追加写，按 `at_ms, id` 升序回读。
其余表都是物化视图，可以用事件流和当前策略重建。

表结构：

```sql
events (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  at_ms        INTEGER NOT NULL,
  kind         TEXT    NOT NULL,
  payload_json TEXT    NOT NULL
)
```

`kind` 是短名，`payload_json` 是 serde 序列化后的完整事件。

## 事件类型

| `kind` | 字段 | 含义 |
|---|---|---|
| `work_started` | `session_id` | 开始一段在工位工作 |
| `work_ended` | `session_id` | 结束工作区间。不清零连续段 |
| `session_closed` | `session_id`、`after_idle_s` | 输入停止超过 `session_gap`。清零 `unrested_s` |
| `break_scheduled` | `break_id`、`tier`、`planned_s` | 决定安排一次休息 |
| `break_rest_started` | `break_id`、`tier`、`planned_s`、`min_s` | 进入休息稳态，开始计时 |
| `break_rest_ended` | `break_id` | 休息计时停止 |
| `break_settled` | `break_id`、`tier`、`outcome`、`actual_s`、`away_s`、`idle_s`、`confidence` | 结算。信用由账本按策略计算 |
| `away_observed` | `occurrence_id`、`from_ms`、`to_ms`、`away_s`、`idle_s`、`confidence`、`source`、`strong` | 计划外离席 |
| `break_suppressed` | `reason` | 全屏、演示或用户暂停导致不弹提醒 |
| `break_skipped` | `break_id`、`tier`、`reason` | 跳过。理由非空 |
| `break_postponed` | `break_id`、`tier`、`seconds` | 推后 |
| `rating` | `eye`、`neck`、`energy` | 主观评分，当前无 UI 写入 |
| `hydration` | `ml` | 喝水 |
| `theme_timeout` | `break_id`、`theme` | 主题或过场超时 |
| `config_reloaded` | `changes[]` | 配置热重载，带每个键的旧值和新值 |

`reason` 取值：

- 用户选择：`interaction.reasons` 中的字符串。
- 系统常量：`emergency`、`forced`、`hold_end`。
- 空理由在构造期被拒绝，数据库还有 `CHECK(length(reason_id) > 0)`。

## 派生表

| 表 | 来源 |
|---|---|
| `sessions` | `work_started`、`work_ended`、`session_closed` |
| `breaks` | `break_*` |
| `skips` | `break_skipped` |
| `away_observed` | `away_observed` |
| `suppressions` | `break_suppressed` |
| `postpones` | `break_postponed` |
| `ratings` | `rating` |
| `hydration` | `hydration` |

重建接口：`Store::rebuild_derived(policy)`。当前没有对应 CLI。
改变策略后，余额会按新策略从事件流重算，派生表不会自动重写。

## 时间与区间

- `at_ms` 是 Unix 毫秒。
- 结算前，账本先把已打开的工作区间推进到事件时刻，再处理事件。
- 单个工作区间最长按 4 小时计。超过它的空档（关机、休眠、进程被杀）只按上限累计，
  并按会话边界处理：`unrested_s` 清零、连续段闭合。没有这条上限时，一次重启能把
  55 天记成连续工作。
- 启动时如果发现上一次进程留下的「开着」的会话或休息，会按**最后一条事件的时间**
  补写 `work_ended` / `session_closed`（休息还会补 `break_rest_ended` 与
  `break_settled`，`outcome = partial`、证据全 0）。补写不改变已有事件。
- `break_rest_started` 会闭合工作区间，休息时间不计入工作时长。
- `break_settled`、`break_skipped`、`break_postponed` 会在会话仍进行时重新打开工作区间。
- `away_observed` 的区间必须与已记账游标不重叠。重叠会被拒绝，并增加 `rejected_overlaps`。
- 同一段时间不会同时计入 `away_s` 和 `idle_s`。强证据优先。

## 数据库文件

默认路径：`data_dir\recoup.sqlite`。

WAL 模式会额外产生：

- `recoup.sqlite-wal`
- `recoup.sqlite-shm`

备份时连同这三个文件一起复制，或先退出程序再复制主文件。

## 常用查询

```sql
-- 最近 20 条跳过及理由
SELECT at_ms, reason_id, source FROM skips ORDER BY id DESC LIMIT 20;

-- 最近 20 次结算
SELECT tier, outcome, actual_s, away_s, idle_s, credited_s, confidence
FROM breaks WHERE settled_at_ms IS NOT NULL
ORDER BY settled_at_ms DESC LIMIT 20;

-- 每日喝水
SELECT date(at_ms / 1000, 'unixepoch', '+8 hours') AS day, SUM(ml)
FROM hydration GROUP BY day ORDER BY day DESC;

-- 事件类型计数
SELECT kind, COUNT(*) FROM events GROUP BY kind ORDER BY 2 DESC;
```

查询时注意 `utc_offset_min`。上面示例用 `+8 hours` 表示北京时间。
