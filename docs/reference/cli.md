# 命令参考

当前有两个入口。没有 `selftest`、`gui`、`report` 或 `config init`。

## `recoup`

`cargo run -p recoup-app`，或 Windows 上的 `recoup.exe`。

```text
recoup [--rest image|html|web] [--file 路径] [--url 网址] [--exercise posture|water|rest] [--dir 目录]
```

在 Windows 上常驻，大约每秒采样一次。姿势、喝水（以及烧屏）的开口弹出通知。对焦环、后台满了的开口用已经拍板的接受做功打开表面，并进入休息。

| 参数 | 作用 |
|---|---|
| `--rest image` | 缺省。本地图片铺满屏幕。不给 `--file` 时用包内的图 |
| `--rest html` | 本地 HTML。不给 `--file` 时用包内那页 |
| `--rest web --url` | 线上网页。地址要以 `http://` 或 `https://` 开头 |
| `--file` | 换一张 24 位 BMP，或一份自己的 HTML |
| `--exercise posture` | 马上弹出姿势那句。不写日常数据目录 |
| `--exercise water` | 马上弹出喝水那句 |
| `--exercise rest` | 马上进入休息。图片模式按 Esc 或「结束试看」离开 |
| `--dir` | 数据目录。默认是可执行文件旁边的 `recoup-data/` |
| `--help`、`-h` | 打印用法并退出 |

Linux 上没有窗口，这条命令说明后退出。试看三档不写日常库。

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
