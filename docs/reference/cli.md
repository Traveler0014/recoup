# 命令参考

当前有两个入口。没有 `selftest`、`gui`、`report` 或 `config init`。

## `recoup`

`cargo run -p recoup-app`，或 Windows 上的 `recoup.exe`。

```text
recoup [--rest image|html|web] [--file 路径] [--url 网址] [--image 图片]
       [--fit crop|stretch|center|tile] [--motion fade|slide] [--motion-ms 毫秒]
       [--exercise posture|water|rest] [--dir 目录]
```

在 Windows 上常驻，大约每秒采样一次。姿势、喝水（以及烧屏）的开口弹出通知。对焦环、后台满了的开口用已经拍板的接受做功打开表面，并进入休息。

没写休息内容时，每块屏自己画一条短句，加上屏幕边缘的安静变化。不遮挡画面，也不把屏幕留黑。边缘变色只表示这次打开的项都已经低于各自的 `clear`，上面不写名称，也不写数字。

| 参数 | 作用 |
|---|---|
| （不写 `--rest`） | 短句和边缘 |
| `--rest image --file 图片` | 本进程把这张图铺到每块屏。也可以用 `--image` 代替 `--file`。解码失败就退回短句和边缘 |
| `--fit crop` | 缺省。按该屏客户区盖住并裁掉多余的边 |
| `--fit stretch` | 拉满该屏客户区，不保比例 |
| `--fit center` | 整张可见。比窗口大时缩进，比窗口小时不放大，余边铺一种深色 |
| `--fit tile` | 按原像素尺寸重复 |
| `--motion fade` | 缺省。整窗透明度淡入，离开时反过来。短句和边缘没有这段 |
| `--motion slide` | 同一段短定时器里从屏下沿滑入，离开时滑出 |
| `--motion-ms 400` | 进出的毫秒数，最长 2000。到点停表。人已经离开就立刻拆。定时器晚于这段超过 100 毫秒还没停，也拆 |
| `--rest html` | 本地 HTML。不给 `--file` 时用包内那页。休息打开时才创建 WebView2 |
| `--rest html --file 页面` | 用自己的 HTML |
| `--rest web --url 网址` | 线上网页。地址要以 `http://` 或 `https://` 开头 |
| `--image 图片` | 网页或 HTML 这一次打不开时，改铺这张图。没有这张图就改画短句和边缘 |
| `--exercise posture` | 马上弹出姿势那句。不写日常数据目录 |
| `--exercise water` | 马上弹出喝水那句 |
| `--exercise rest` | 马上进入休息。按 Esc 或「结束试看」离开 |
| `--dir` | 数据目录。默认是可执行文件旁边的 `recoup-data/` |
| `--help`、`-h` | 打印用法并退出 |

图片和网页都是每块屏一个窗口，窗口矩形用该屏的整块屏幕（含任务栏）。通知只有一块，放在光标所在屏的右下角。本机没有 WebView2 运行时，网页和 HTML 退回自己画的表面，不拉起系统里的 Edge 或 Chrome。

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
