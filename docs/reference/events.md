# 事件与数据库参考

`events` 是唯一的表。身体每次从这些事件折叠出来，没有派生表。

```sql
events (
  id      INTEGER PRIMARY KEY AUTOINCREMENT,
  at_ms   INTEGER NOT NULL,
  payload TEXT    NOT NULL
)
```

`payload` 是整条 `Event` 的 JSON，里层 `kind.type` 区分种类。按 `at_ms, id` 读回。

| `kind.type` | 含义 |
|---|---|
| `presence` | 五个离散位有变化 |
| `heartbeat` | 进程还活着，离散位没变 |
| `process_stopped` | 进程正常退出 |
| `process_started` | 进程启动 |
| `drank` | 喝水，带 `micro_ml` |
| `voided` | 倒茶，带当时倒掉的 `micro_ml`。茶本来是 0 则不写 |
| `repair_set` | 修复开关，`channel` 是 `film`、`cramp` 或 `stuck` |
| `prompted` | 宿主说了一句，`trigger` 是六个名字之一 |

打开时若看见 `sessions` 或 `breaks` 表，拒绝这个文件，不迁移。
试跑页把库放在数据目录的 `body.sqlite`。

没有 `Eased`。姿势切换和点完成的那一截还没写进代码，见 [身体模型](../explanation/body.md)。
