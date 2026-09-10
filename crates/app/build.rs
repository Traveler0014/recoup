//! Tauri 的构建期代码生成。**只在目标平台是 Windows 时才跑**：
//! build 脚本本身跑在 host（交叉编译时是 Linux），所以不能靠 `cfg!(windows)`
//! 判断，必须看 `CARGO_CFG_TARGET_OS`。
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        tauri_build::build();
    }
}
