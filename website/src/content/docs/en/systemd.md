---
title: systemd services
---

Import `service` from `anvix/systemd` to generate Linux service units on any build host. Building requires no local systemd installation. Installation, enablement and startup are separate deployment steps.

## Deploy Lisette services to one Linux machine

Use `deployment()` to bind a self-contained executable Artifact to a systemd service. A build produces the binary and unit. Only an explicit `anvix deploy` switches releases and restarts services. In this example the first argument selects the Lisette application's role and each instance exposes its own HTTP health endpoint.

```ts title="BUILD.ts"
import { lisette } from "anvix/lisette";
import { deployment } from "anvix/systemd";

const binary = lisette.binary({
  name: "monitor",
  env: { CGO_ENABLED: "0" },
  goFlags: ["-trimpath"],
});

for (const [name, port] of [["collector", 9101], ["reporter", 9102]] as const) {
  deployment({
    name,
    binary,
    scope: "system",
    user: "monitor",
    directory: `/opt/monitor/${name}`,
    args: [name, "--port", String(port)],
    environmentFile: `/etc/monitor/${name}.env`,
    restart: "on-failure",
    restartSec: 3,
    wantedBy: ["multi-user.target"],
    enable: true,
    healthCheck: { port, path: "/health", attempts: 10 },
  });
}
```

```sh
anvix deploy --host my-vps --dry-run :all
anvix deploy --host my-vps --target x86_64-unknown-linux-gnu :collector :reporter
anvix deploy --host my-vps --rollback :collector
anvix deploy --local --dry-run :collector
```

- Select `--local` or an SSH alias or `user@host` with `--host`. Specify labels explicitly. Use `:all` for deployments in the current package or `//...` across packages. List labels in the desired order when sequencing matters.
- `--dry-run` analyzes the configuration and prints a plan without compiling the application or connecting to the destination. It cannot verify remote permissions, paths or ports. Use `--target aarch64-unknown-linux-gnu` for ARM64. Anvix translates this to Lisette's `linux/arm64`.
- Provision accounts, working directories and environment files separately. Keep secrets out of BUILD.ts. Give each service a dedicated absolute directory that is initially absent or empty. Path components accept ASCII letters, digits, periods, plus signs, hyphens and underscores. Avoid symlinks. Store persistent data outside release directories.
- The destination needs Linux, systemd, Bash, GNU tar, coreutils, flock and optionally curl for HTTP checks. Remote deployments use non-interactive SSH without installing Anvix. The deployment account needs write access and systemd permissions. Anvix never escalates privileges. System units are linked in `/etc/systemd/system`. For a user service select `scope: "user"`, omit `user`, choose a user-owned directory and `default.target`, and ensure the login can run `systemctl --user`.

### Releases and recovery

Anvix builds all selected targets before deploying them sequentially. Each service keeps its executable, unit and health policy in `releases/<SHA-256>`. Existing releases are verified and reused without upload. Anvix atomically switches the `current` symlink. The executable runs at `<directory>/current/app`. Identical healthy versions skip the restart. Anvix refuses to replace units managed elsewhere.

The receiver checks systemd activity. With `healthCheck` it also expects a 2xx response from the configured path on localhost (IPv4). Each request has a two-second timeout. Attempts are one second apart with ten attempts by default. Set `enable: true` with `wantedBy` to enable startup after a successful check. Omitting or clearing this option leaves existing enablement alone.

Activation failure restores the previous version of the failing service or removes the new unit link on first deployment. Subsequent deployments stop. Earlier successful services stay updated. Use `--rollback` to locate the service from its current declaration and verify and restore `previous` without rebuilding. All releases are kept by default. External configuration and database changes are outside rollback.

### Public assets and credentials

```ts title="BUILD.ts"
import { glob } from "anvix/core";
import { lisette } from "anvix/lisette";
import { credential, deployment } from "anvix/systemd";

deployment({
  name: "api",
  binary: lisette.binary({ name: "server" }),
  scope: "system",
  user: "api",
  directory: "/opt/api",
  workingDirectory: "/opt/api/current",
  files: {
    "config.toml": "config.public.toml",
    ...Object.fromEntries(glob(["static/**"]).map(path => [path, path])),
  },
  credentials: { token: "/etc/api/token" },
  args: ["--config", "config.toml", "--token-file", credential("token")],
  retain: 3,
});
```

Map each destination under `current/` to a regular source file or generated Artifact. Changes to public files create a new release. Rollback restores those files with the executable. Keep secrets out of `files` because these inputs enter the cache and are installed with mode 0644.

Provision `/etc/api/token` on the host. The unit references it via `LoadCredential`. At startup systemd expands `credential("token")` to a file path in the service credential directory. Anvix never reads the token. Restart the service after rotating it.

### Manage a deployed service

```sh
anvix status --host my-vps :api
anvix logs --host my-vps -n 50 -f :api
anvix stop --host my-vps :api
anvix start --host my-vps :api
anvix restart --host my-vps :api
anvix history --host my-vps :api
anvix rollback --host my-vps :api
```

These commands read the deployment declaration without rebuilding. Use `--local` for the current machine. Logs default to 100 lines. Follow one target at a time. History shows UTC timestamps and marks the active and previous releases. Rollback switches to the previous release.

Set `retain` to keep at least two versions. After a successful deploy Anvix protects the current and previous releases and removes older verified releases beyond the limit. Omit it to disable cleanup.

## Package multiple services with a program

This example assumes an executable named `demo` in the package directory. Provision the account, working directory and environment file on the destination machine. You can replace the source string `"demo"` in `files` with a binary Artifact. Set `executable` to its absolute path on the destination machine.

```ts title="BUILD.ts"
import { service } from "anvix/systemd";
import { archive } from "anvix/package";

const worker = service({
  name: "worker-unit",
  out: "demo-worker.service",
  scope: "system",
  user: "demo",
  executable: "/usr/local/bin/demo",
  args: ["worker", "--port", "9000"],
  workingDirectory: "/var/lib/demo",
  environmentFile: "/etc/demo/worker.env",
  restart: "on-failure",
  restartSec: 3,
  memoryMax: "128M",
  cpuQuotaPercent: 50,
  noNewPrivileges: true,
  privateTmp: true,
  protectSystem: "strict",
  wantedBy: ["multi-user.target"],
  package: true,
});

const api = service({
  name: "api",
  scope: "system",
  user: "demo",
  executable: "/usr/local/bin/demo",
  args: ["api"],
  after: [worker.unit],
  requires: [worker.unit],
  wantedBy: ["multi-user.target"],
});

archive({
  name: "release",
  files: {
    "usr/local/bin/demo": "demo",
    [`usr/lib/systemd/system/${worker.unit}`]: worker,
    [`usr/lib/systemd/system/${api.unit}`]: api,
  },
});
```

```sh
anvix build :api
anvix package :worker-unit
anvix package :release
```

- `build :api` generates `api.service`. The filename defaults to `<name>.service`. Override it with `out`.
- `package :worker-unit` exports `dist/demo-worker.service` and its checksum. Only standalone exports need `package: true`.
- `package :release` bundles both units and the program. Passing a service Artifact to `files` creates a build dependency. Use the installed filename in `worker.unit` for systemd relationships such as `after`, `requires` and `wants`. Startup order alone does not guarantee application readiness.

## User services

System services require an explicit `user`. User services run under the user manager and reject both `user` and `group`. This example uses a program that exits immediately to demonstrate verification.

```ts
import { service } from "anvix/systemd";

service({
  name: "sync",
  scope: "user",
  executable: "/usr/bin/true",
  type: "oneshot",
  wantedBy: ["default.target"],
  package: true,
});
```

```sh
anvix package :sync
systemd-analyze --user verify dist/sync.service
```

The default type is `exec`. Other options are `simple`, `notify` and `oneshot`. Omitting `wantedBy` leaves out the `[Install]` section. For system units, use `systemd-analyze verify` on a machine with the required programs and dependencies.

String entries in `args` are literal arguments. Spaces, dollar signs and percent signs are preserved. Keep secrets out of `environment` because these values appear in build plans, caches and exported units. Use `environmentFile` to reference a file managed separately on the destination.
