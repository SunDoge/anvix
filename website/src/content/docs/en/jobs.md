---
title: Concurrency
---

```sh
anvix build -j 4 //...
anvix test --jobs 2
ANVIX_JOBS=8 anvix watch :app
```

`-j` or `--jobs` takes precedence over `ANVIX_JOBS`. The default is the available system parallelism. Changing the budget replaces the workspace daemon. A single-threaded Tokio runtime drives DICE. Ready actions, C/C++ compilation units and batched file checks share a Rayon pool sized to the budget. Scheduler, DICE state and external tool threads are separate.

External build commands take tokens from the workspace jobserver. Directly launched Cargo and GNU Make processes can share the remaining tokens. Unless you set `GOMAXPROCS`, Go borrows idle slots and returns them on exit. Explicit tool parallelism, threads outside the jobserver and separate workspaces can exceed this budget. The final program launched by `anvix run` runs outside the scheduler.

Large directory scans, output checks and BLAKE3 hashing share the same Rayon pool. With multiple jobs, Anvix can use jwalk for directories with at least 48 subdirectories and hash files of 8 MiB or more in 4 MiB chunks. Use `-j 1` to keep these operations serial.

`anvix trace show` displays the job count. In JSON, `anvix.jobs` records the budget. Under `scheduler`, `ready queue` measures time waiting for Rayon workers and `process slot` measures time waiting for external process capacity.
