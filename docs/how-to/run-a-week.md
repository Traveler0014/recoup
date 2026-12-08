# 把试跑页留着跑

欠债账本的一周记录不在当前程序里。这里只说明试跑页的数据放在哪。

1. 启动：

```bash
cargo run -p recoup-demo -- --debug
```

2. 看终端打印的数据目录。默认是可执行文件旁边的 `recoup-demo-data/`。
3. `body.sqlite` 是事件。`debug.jsonl` 是数值变化。
4. 关掉终端即停。没有开机自启，也没有托盘。

旧库若带 `sessions` 或 `breaks` 表，试跑页会拒绝打开。换一个目录，或删掉那个文件再跑。不要把它换算成新事件。
