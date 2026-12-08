# 构建

## 目标

跑测试，启动试跑页，并在 Windows 上编出 `recoup`。

需要 Rust 1.85 或更新。Windows 上编译 `rusqlite` 需要本机的 C 编译器。SQLite 使用 bundled 特性，不依赖系统里的 sqlite。

## 测试

```bash
cargo test
```

默认包含 `crates/app` 里的通知和休息判定。Win32 窗口只在 Windows 目标里编译。

## 试跑页

```bash
cargo run -p recoup-demo -- --debug
```

浏览器打开 `http://127.0.0.1:8732/`。

## Windows 壳

在 Windows 上：

```powershell
cargo run -p recoup-app --release
```

从 Linux 交叉编译一份不依赖额外 mingw DLL 的 exe：

```bash
rustup target add x86_64-pc-windows-gnu
cargo build -p recoup-app --release --target x86_64-pc-windows-gnu
```

产物是 `target/x86_64-pc-windows-gnu/release/recoup.exe`。仓库里的 `dist/recoup.exe` 是这份发布二进制。HTML 和线上页需要本机已安装的 WebView2 运行时；加载器打在 exe 里，没有运行时就退回自己画的表面。旧的过场层源文件留在 `crates/app`，这条入口不调用它们。
