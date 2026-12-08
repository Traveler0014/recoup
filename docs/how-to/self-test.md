# 自检

没有 `recoup selftest`。壳的通知和休息判定在 `cargo test` 里。Win32 窗口只在 Windows 目标里编译。

## 跑测试

```bash
cargo test
```

默认成员是 `recoup-core`、`recoup-triggers`、`recoup-demo` 和 `recoup-app`。

core 覆盖演进、做功、折叠和配置拒绝。触发器覆盖开口、冷却、全屏、表面和修复关闭。这些测试不画窗口。

## 看本机采样

Windows 上：

```bash
cargo run -p recoup-demo -- --debug
```

打开 `http://127.0.0.1:8732/`。
锁屏、熄屏和空闲应反映到页面上的离散位。亮屏在第一条电源通知之前当作亮着。
数据目录里的 `debug.jsonl` 记下数值变化。

不读本机时加上 `--manual`。Linux 上只有这条。
