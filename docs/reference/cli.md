# 命令参考

当前有两个入口。没有 `selftest`、`gui`、`report` 或 `config init`。

## `recoup`

`cargo run -p recoup-app`，或编出来的 `recoup`。

不读参数。打印窗口壳还没接上身体模型，并提示改跑 `recoup-demo`，然后退出。

## `recoup-demo`

```text
recoup-demo [--manual] [--debug] [--no-debug] [--port 8732] [--dir 目录]
```

| 参数 | 作用 |
|---|---|
| `--manual` | 不读本机。用页面上的开关 |
| `--debug` | 把数值变化追加到数据目录里的 `debug.jsonl` |
| `--no-debug` | 不写 `debug.jsonl` |
| `--port` | 监听端口，默认 `8732`，只绑 `127.0.0.1` |
| `--dir` | 数据目录。默认是可执行文件旁边的 `recoup-demo-data/` |
| `--help`、`-h` | 打印上面这一行并退出 |

Windows 上只要不是 `--manual`，就读取这台电脑的键鼠空闲、锁屏、亮屏和全屏。
这种本机模式下，没有 `--no-debug` 时 debug 默认开着。
未知参数打印到标准错误，然后忽略。

页面提供喝水、倒茶、接受提示、姿势切换和点完成。没有命令行子命令做这些事。
