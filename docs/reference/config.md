# 配置参考

试跑页使用 `Config::builtin()`，不读配置文件，也不热重载。
`load_str` 能把一份扁平 TOML 叠到内置值上，供测试调用。未知键打印警告并跳过。类型不对就拒绝整份文本。

文件里的点、毫升在加载时换成毫点、微升。时长写成 `"20s"`、`"30m"` 或 `"18h"`，只接受 `s`、`m`、`h`。

## 能写的键

| 键 | 单位 |
|---|---|
| `film_cap`、`cramp_cap`、`silt_cap`、`stuck_cap` | 点 |
| `film_line`、`cramp_line`、`silt_line`、`stuck_line` | 点 |
| `film_clear`、`cramp_clear`、`stuck_clear` | 点 |
| `fresh_cap_ml`、`prepee_cap_ml`、`fresh_initial_ml` | 毫升 |
| `fresh_line_ml`、`prepee_line_ml` | 毫升 |
| `sip_ml`、`cup_ml` | 毫升 |
| `input_window`、`session_gap`、`heartbeat`、`heartbeat_gap`、`water_reset` | 时长 |
| `film_repair_limit`、`dismiss_window` | 时长 |

上升速率、离开速率、代谢、出汗、冷却、每条是否启用、`posture_ease`、`complete_ease`、`away_complete_ms` 都在 `Config::builtin()` 里，没有对应的 TOML 键。

## 校验

- `film`、`cramp`、`stuck`：`0 < clear < line < cap`
- `silt`、`fresh`、`prepee`：`0 < line < cap`
- `0 < input_window < session_gap < water_reset`
- `0 < heartbeat < heartbeat_gap`
- `fresh_initial_ml` 大于 0，且不超过 `fresh_cap_ml`

不满足就返回错误。没有上一份配置文件可保留，因为试跑页不加载文件。

内置数量级写在 `crates/core/src/config.rs`。本文不复制那张默认表。
