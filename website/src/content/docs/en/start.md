---
title: Installation and first build
description: Install Anvix with mise, run a C++ program, or explore targets and tests in an existing repository.
---

Once you have Anvix and your project's toolchain, [create a C++ example](#run-your-first-program) or [explore an existing repository](#explore-an-existing-repository).

## Install Anvix

On Linux, install the CLI with [mise](https://mise.jdx.dev/) and check the version.

```sh
mise use -g github:SunDoge/anvix@latest
anvix --version
```

For a team project, replace `latest` with a tested version and omit `-g` to pin it locally. If mise can't find a new release, check `minimum_release_age`.

For manual installation, choose an archive for your OS and architecture from [GitHub Releases](https://github.com/SunDoge/anvix/releases). Extract it and add the directory containing `anvix` to `PATH`. Keep any bundled `libexec` directory next to the executable. macOS and Windows support is experimental.

:::note[Using features from main]
These docs track the main branch. If your CLI doesn't recognize a command or a camelCase rule, [build from source](/en/contributing/) and check `anvix --version`.
:::

## Run your first program

Install G++ and initialize a project in an empty directory.

```sh
mkdir hello-anvix
cd hello-anvix
anvix init
anvix run
```

You should see `Hello from Anvix`. The generated `BUILD.ts` defines an executable named after the directory.

```ts
import { glob } from "anvix/core";
import { binary as ccBinary } from "anvix/cc";
ccBinary({
  name: "hello-anvix",
  srcs: glob(["**/*.c", "**/*.cc", "**/*.cpp", "**/*.cxx"]),
});
```

`glob` collects source files in this package. Change the greeting in `main.cpp` and run `anvix run :hello-anvix`. The colon identifies [a target in the current package](/en/targets/).

## Explore an existing repository

From the project root, check the scripts and list buildable targets. Anvix can discover existing [Cargo](/en/cargo/) and [uv](/en/uv/) projects without `init`.

```sh
anvix check
anvix query --kind build //...
```

Pick a label from the results. For a target named `//:app`, inspect its direct dependencies before building it.

```sh
anvix query 'deps(//:app, 1)'
anvix build //:app
```

Builds prepare [external sources](/en/external/) on demand. Run `anvix fetch` to download them all in advance. In a Git repository, developers and AI agents can narrow down the tests to run with these commands.

```sh
anvix query --json //...
anvix affected
anvix test --affected //...
```

## Inspect the results

Back in the example directory, build twice. Look for `HIT` in the log and inspect the timing of the latest build.

```sh
anvix build :hello-anvix
anvix build :hello-anvix
anvix trace show
```

Anvix strictly type-checks the TypeScript scripts, evaluates the declarations and builds a dependency graph. Independent targets can build in parallel. To investigate a rebuild, inspect [cache decisions](/en/cli/#build-output) and [performance traces](/en/trace/).
