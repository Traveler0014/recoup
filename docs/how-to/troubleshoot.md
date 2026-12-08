# 排错

## `recoup` 在 Linux 上不能开窗口

发布的 `recoup.exe` 只在 Windows 上打开。Linux 上这条命令会说明并退出。核对身体用试跑页：

```bash
cargo run -p recoup-demo -- --debug
```

Windows 上马上看通知或休息：`recoup.exe --exercise posture`、`--exercise water`、`--exercise rest`。

## 端口打不开

默认 `127.0.0.1:8732`。被占用时换 `--port`。终端会写出「端口打不开」。

## 打开库失败，提示还是旧账本

`body.sqlite` 里有 `sessions` 或 `breaks` 表。程序不迁移。换 `--dir`，或删掉这个文件。

## 亮屏一直是亮着

显示器电源通知还没到，或没挂上。采样在第一条通知之前把亮屏当作亮着。终端若打印「显示器电源通知没挂上」，就是这条。

## 页面上拨不动键鼠或锁屏

Windows 本机模式以采样为准，页面上的时间、键鼠、亮屏、锁屏和全屏不生效。加上 `--manual` 再用页面开关。

## Linux 上看不到本机锁屏

本机采样只在 Windows 上。Linux 使用 `--manual` 的页面开关。
