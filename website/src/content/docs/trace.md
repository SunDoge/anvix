---
title: 构建性能追踪
---

每次构建默认在工作区 `.anvix/traces/` 保存一份 Chrome Trace Event JSON。无需提前加参数。在运行构建的项目根目录执行以下命令。

```sh
anvix trace                       # 最近一次记录的耗时、慢任务和缓存统计
anvix trace list                  # 按完成时间倒序列出记录和 ID
anvix trace show <id>             # 查看指定记录
anvix trace diff                  # 对比最近两次记录
anvix trace diff <old> <new>      # 对比两个指定 ID
anvix trace json > build.json     # 导出最近一份记录，也可以在 json 后传 ID
```

用 [Perfetto](https://ui.perfetto.dev/) 的 Open trace file 打开 JSON。每个轨道对应一个 Anvix 工作线程。耗时包含子任务，多个线程可以同时工作。diff 按类别和名称汇总时间，不能把各行相加当作总耗时。原始 JSON 的 `traceEvents` 中 `ts` 和 `dur` 单位为微秒。`anvix` 包含命令、目标、模式、成功状态、总时长和文件摘要统计。

- `phase` 分解工作区锁等待、构建图分析、输入检查和执行。`target` 从依赖就绪后开始计时。`cargo` 区分 metadata、输出锁和编译调用，fresh 表示 Cargo 复用了产物。
- `graph reuse` 表示复用了已检查的构建图。`cargo / metadata reuse`、`cargo / dep-info` 和 `cc / depfile` 分别表示省去了 Cargo 元数据查询、Cargo 构建调用和 C/C++ 预处理。`inputs / batch` 区分整批命中、局部更新和首次扫描。外部命令按整体耗时记录，不拆解 rustc 内部阶段。
- `cache` 记录动作命中、恢复、执行或失败。`verify` 表示常驻进程重新检查上次生成的清单。`snapshot`、`hash` 和 `io` 可用于定位快照、BLAKE3 和复制成本。文件大小为逻辑字节数，写时复制不一定产生等量物理写入。
- build、check、plan、query、compdb、test 和每轮 watch 均单独记录，包括返回错误的构建。test 包含测试执行。run 只统计程序启动前的构建。daemon 记录服务端处理时间，不含客户端启动和排队。计时不含追踪文件写入。被强制终止的进程可能没有记录。
- 最近 100 份记录保存在本地，clean 不删除追踪历史。每次最多记录 100000 个事件，超过时用 `anvix.dropped` 标记省略数量。写入失败只打印警告。追踪不保存完整命令行、环境变量或工具输出，分享前仍应检查目标名与文件名。设置 `ANVIX_TRACE=0` 可以关闭。
