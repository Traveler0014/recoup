//! 窗口壳还没接上身体模型。
//! 试跑用 `recoup-demo`。旧的窗口源文件先留在这个目录里，不参与编译。

fn main() {
    eprintln!("窗口壳还没接上身体模型。");
    eprintln!("在 Windows 上先运行：cargo run -p recoup-demo");
    eprintln!("浏览器会打开只读试跑页。加上 --debug 会把指标变化写入 debug.jsonl。");
}
