---
title: 并发控制
---

```sh
anvix build -j 4 //...
anvix test --jobs 2
ANVIX_JOBS=8 anvix watch :app
```

`-j` 或 `--jobs` 优先于 `ANVIX_JOBS`，默认使用系统可用的并行度。修改并发数会替换工作区 daemon。单线程 Tokio 驱动 DICE，已就绪的动作、C/C++ 编译单元和批量文件检查共享 Rayon 工作线程池。线程池大小由并发数决定。调度线程、DICE 状态线程和外部工具自己的线程另计。

外部构建命令占用工作区 jobserver 的令牌。直接启动的 Cargo 和 GNU Make 可以共享剩余额度。Go 在未指定 `GOMAXPROCS` 时借用空闲额度，命令退出时归还。工具显式指定的并行参数、未接入 jobserver 的工具内部线程和独立工作区可能超出这个预算。通过 `anvix run` 启动的最终程序不受构建调度器控制。

大目录扫描、产物检查和 BLAKE3 哈希共用 Rayon 线程池。启用多个作业时，包含至少 48 个子目录的目录可以使用 jwalk 并行遍历，达到 8 MiB 的文件会分成 4 MiB 的块并行计算哈希。使用 `-j 1` 可让这些操作串行执行。

`anvix trace show` 显示本次构建的并发数。JSON 的 `anvix.jobs` 记录预算，`scheduler` 下的 `ready queue` 和 `process slot` 分别记录等待 Rayon 工作线程和外部进程额度的时间。
