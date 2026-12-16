---
title: Python and uv
---

Put a version of uv supporting `uv workspace list --paths` on `PATH` (tested with 0.11.26). Use these commands directly for a project with `pyproject.toml` and no Anvix script or `Cargo.toml`. Cargo takes precedence if both manifests exist. To use both, call `cargoWorkspace()` and `uvWorkspace()` in `BUILD.ts` or declare named rules to avoid collisions.

```sh
anvix query
anvix plan
anvix build
anvix run -- hello
anvix test
```

- `query`, `plan` and `check` discover members with `uv workspace list --paths --offline`. They read names, Python requirements, direct dependencies and entry points from `pyproject.toml`. The plan indexes `uvPackages` by member path. Analysis creates neither a lockfile nor a virtual environment.
- `build` runs `uv build --wheel` for distributable projects and caches `:package.wheel`. For applications, `:package.sync` runs `uv sync --inexact`, preserving extra packages. uv manages Python, locking and environments during sync and run.
- `run` uses entries from `[project.scripts]` as `:script`, adding package prefixes on conflicts. Without an installable entry point, Anvix detects `main.py` as `:package.run`. Specify a label if several entries exist.
- `test` finds `test*.py` in the member root and `tests/` and creates `:package.test`. With pytest declared directly in project or dev dependencies it also finds `*_test.py` and runs pytest. Otherwise it runs unittest. Use `uvTest` for custom layouts or dependency groups.

`anvix init` can generate a `BUILD.ts` calling `uvWorkspace()`. To customize targets, use the rules below. `project` is relative to `BUILD.ts` and `package` selects a member. Anvix forwards `locked`, `groups` and `extras` to uv run and sync. Wheel builds use uv's isolated environment.

```ts
import { test as uvTest, run as uvRun, wheel as uvWheel, sync as uvSync } from "anvix/uv";
uvSync({ name: "env", project: "python", locked: true });
uvRun({ name: "serve", project: "python", args: ["python", "main.py"] });
uvTest({ name: "unit", project: "python", groups: ["test"], args: ["pytest", "-q"] });
const wheel = uvWheel({ name: "dist", project: "packages/lib" });
```

`uvWheel` returns an Artifact for downstream targets. Pass Rust or C++ artifacts to `uvRun`, `uvTest` and `uvSync` via `deps`. The child process reads them from `ANVIX_DEP_0`, `ANVIX_DEP_1` and so on.
