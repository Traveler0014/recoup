# 构建

## 目标

跑测试，并启动试跑页。窗口壳还没接线，编出来的 `recoup` 只会说明并退出。

需要 Rust 1.85 或更新。Windows 上编译 `rusqlite` 需要本机的 C 编译器。SQLite 使用 bundled 特性，不依赖系统里的 sqlite。

## 测试

```bash
cargo test
```

默认不编 `crates/app`。

## 试跑页

```bash
cargo run -p recoup-demo -- --debug
```

浏览器打开 `http://127.0.0.1:8732/`。

## 窗口壳入口

```bash
cargo run -p recoup-app
```

打印尚未接线并退出。旧的窗口源文件留在 `crates/app`，这条入口不调用它们。
