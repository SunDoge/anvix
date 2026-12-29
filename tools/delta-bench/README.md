# Linux delta benchmark

Compare two trusted local directories of regular files. Run from the repository root.
Use a separate directory for each CLI version with the same executable name in both.

```sh
cargo build --locked --release --manifest-path tools/delta-bench/Cargo.toml
bench=tools/delta-bench/target/release/delta-bench
RAYON_NUM_THREADS=1 "$bench" old/ new/
DELTA_LEVEL=6 RAYON_NUM_THREADS=1 "$bench" old/ new/ tar files
```

- `full` compresses a deterministic GNU tar of the new directory.
- `tar` uses the old deterministic tar as the Zstd reference prefix, following the approach in nsh-updater at 06b6d3b. Both Zstd modes enable long-distance matching and default to level 19.
- `files` and `bsdiff` reuse matching BLAKE3 content across paths. For changed files at the same path they keep the smaller of a full Zstd frame and a prefix frame or BSDIFF40 patch respectively. This includes the cost of compressing the fallback. Both include the postcard manifest in the measured size. The latter tests the strategy used by MyGo at 492277a with qbsdiff's bzip2 encoding. Neither format targets wire compatibility with an existing updater.
- The `-rust` rows apply the same Zstd patches using mzstd with the old bytes as a raw dictionary. Generation uses libzstd.

Each phase runs in its own process. CSV reports elapsed wall time including file I/O and peak process RSS from Linux VmHWM. The parent warms the file cache and independently compares every restored path, file mode and BLAKE3 digest outside the timers. A failed verification exits nonzero. Discard that run's CSV. Inputs must stay fixed. Empty directories, ownership, timestamps, signing, network transfer and installation are outside the experiment. Symlinks and special files are rejected. The temporary format is only for this local benchmark.

## Local measurements

Linux, Core Ultra 9 285K, release build, RAYON_NUM_THREADS=1. CLI compares Anvix 0.4.0 to 0.5.0 (one executable). Player compares Plico Player staging trees f8dac0f8d5 and e47f507c25 (32 files, only the executable and README changed, seven shared libraries reused). Level 6 tar and files rows show medians of three runs. Other rows are single samples. For bsdiff the level only affects full-file fallback compression. RSS columns correspond to generation and native application. All restored trees passed verification.

| Input | Level | Method | Bytes | Make s | Apply ms | Make MiB | Apply MiB | mzstd ms | mzstd MiB |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| cli | 19 | full | 14841652 | 15.032 | 76.8 | 235 | 118 | – | – |
| cli | 19 | tar | 4878527 | 18.755 | 66.3 | 304 | 158 | 66.3 | 157 |
| cli | 19 | files | 4879471 | 33.357 | 71.4 | 317 | 163 | 73.8 | 160 |
| cli | 19 | bsdiff | 3148529 | 19.564 | 262.9 | 330 | 65 | – | – |
| cli | 6 | full | 17318915 | 0.367 | 70.5 | 134 | 121 | – | – |
| cli | 6 | tar | 5736264 | 0.254 | 68.5 | 180 | 160 | 64.6 | 158 |
| cli | 6 | files | 5739125 | 0.638 | 74.2 | 195 | 166 | 70.2 | 163 |
| cli | 6 | bsdiff | 3148529 | 5.184 | 267.7 | 332 | 64 | – | – |
| player | 19 | full | 21813521 | 19.532 | 108.3 | 308 | 161 | – | – |
| player | 19 | tar | 2519557 | 14.927 | 88.4 | 424 | 214 | 84.8 | 214 |
| player | 19 | files | 2328162 | 27.634 | 59.4 | 281 | 125 | 59.4 | 123 |
| player | 19 | bsdiff | 1470565 | 14.790 | 167.2 | 265 | 49 | – | – |
| player | 6 | full | 25720496 | 0.515 | 95.7 | 184 | 166 | – | – |
| player | 6 | tar | 3371978 | 0.245 | 87.2 | 251 | 214 | 82.5 | 213 |
| player | 6 | files | 3363809 | 0.524 | 68.3 | 157 | 127 | 66.1 | 125 |
| player | 6 | bsdiff | 1470565 | 3.453 | 164.3 | 266 | 49 | – | – |
