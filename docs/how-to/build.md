# 构建

## 目标

生成 Windows 可执行文件 `recoup.exe`，并确认 Linux 上的核心测试通过。

## 在 Linux 或 WSL 上交叉编译

需要：

- Rust 1.77 或更高。
- `cargo-xwin`：`cargo install cargo-xwin`。
- `clang` 与 `lld-link`。

```bash
rustup target add x86_64-pc-windows-msvc
cargo xwin build -p recoup-app --release --target x86_64-pc-windows-msvc
```

输出：`target/x86_64-pc-windows-msvc/release/recoup.exe`。

## 在 Windows 上原生构建

需要 Visual Studio Build Tools 的「使用 C++ 的桌面开发」组件。

```powershell
cargo build -p recoup-app --release
```

输出：`target\release\recoup.exe`。

## 测试与静态检查

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

Windows 目标的静态检查：

```bash
cargo xwin clippy -p recoup-app --target x86_64-pc-windows-msvc -- -D warnings
```

`crates/app` 的 Windows 依赖由 `[target.'cfg(windows)'.dependencies]` 限定。Linux 上不会拉入 WebKit 或 GTK。

## 常见错误

| 现象 | 原因 | 处理 |
|---|---|---|
| `linker 'link.exe' not found` | 未使用 `cargo xwin` | 改用 `cargo xwin build` |
| `failed to find tool clang` | 缺少 clang | 安装 clang |
| `error: failed to run custom build command for tauri-build` | 缺少 WebView2 SDK 或图标文件 | 确认 `crates/app/icons/` 完整 |
| Linux 上 `cargo test` 拉入 GTK | 直接构建了 app 的 Windows 依赖 | 用默认成员（只测 core），或加 `-p recoup-core` |

## 验证产物

```powershell
& .\recoup.exe --help
& .\recoup.exe selftest
```

`selftest` 的判读见[自检](self-test.md)。
