import { genRule, type Artifact, type Source, type Visibility } from "anvix/core";

type AbsolutePath = `/${string}`;
type Unit =
  `${string}.${"service" | "target" | "socket" | "mount" | "timer" | "path" | "slice" | "device"}`;

export interface ServiceArtifact extends Artifact {
  readonly unit: `${string}.service`;
}

type Identity =
  | { scope: "user"; user?: never; group?: never }
  | { scope: "system"; user: string; group?: string };

type Lifecycle =
  | { type?: "simple" | "exec" | "notify"; restart?: "no" | "always" | "on-failure" | "on-success" }
  | { type: "oneshot"; restart?: "no" | "on-failure" };

export interface Credential {
  readonly kind: "credential";
  readonly name: string;
}

/** Pass a path inside the service's systemd credential directory as one argument. */
export function credential(name: string): Credential {
  return { kind: "credential", name };
}

type Fields = {
  name: string;
  out?: `${string}.service`;
  description?: string;
  args?: readonly (string | Credential)[];
  /** Service credential name to existing absolute path on the destination. */
  credentials?: Readonly<Record<string, AbsolutePath>>;
  workingDirectory?: AbsolutePath;
  environment?: Readonly<Record<string, string>>;
  environmentFile?: AbsolutePath;
  restartSec?: number;
  after?: readonly Unit[];
  wants?: readonly Unit[];
  requires?: readonly Unit[];
  wantedBy?: readonly Unit[];
  memoryMax?: `${number}${"K" | "M" | "G" | "T"}`;
  cpuQuotaPercent?: number;
  noNewPrivileges?: boolean;
  privateTmp?: boolean;
  protectSystem?: boolean | "full" | "strict";
  package?: boolean;
  visibility?: readonly Visibility[];
};

export type ServiceOptions = Fields &
  Identity &
  Lifecycle & {
    /** Absolute path on the destination machine. */
    executable: AbsolutePath;
  };

export type DeploymentOptions = Fields &
  Identity & {
    /** Single self-contained Linux executable built by Anvix. */
    binary: Artifact;
    /** Dedicated version directory on the destination machine. */
    directory: AbsolutePath;
    type?: "simple" | "exec" | "notify";
    restart?: "no" | "always" | "on-failure" | "on-success";
    enable?: boolean;
    /** Map paths relative to current/ to package files or generated artifacts. */
    files?: Readonly<Record<string, Source>>;
    /** Retain at least the active and previous releases. Omit to keep all. */
    retain?: number;
    healthCheck?: { port: number; path?: `/${string}`; attempts?: number };
  };

function literal(value: string): string {
  if (/[\r\n\0]/.test(value)) throw Error("systemd: expected a single line");
  return value.replaceAll("%", "%%");
}

// systemd.syntax uses C escapes inside quoted words. ExecStart's ':' prefix
// disables dollar expansion independently of percent specifier expansion.
function word(value: string): string {
  if (value === ";") return "\\;";
  return '"' + literal(value).replaceAll("\\", "\\\\").replaceAll('"', '\\"') + '"';
}

function path(value: string): string {
  if (!value.startsWith("/") || value.includes("/../") || value.endsWith("/.."))
    throw Error("systemd: expected an absolute installation path");
  return value;
}

function unit(value: string): string {
  if (
    !/^[A-Za-z0-9_.:-]+(?:@[A-Za-z0-9_.:-]*)?\.(service|target|socket|mount|timer|path|slice|device)$/.test(
      value,
    ) ||
    value.length > 255
  )
    throw Error("systemd: invalid unit name " + value);
  return value;
}

function account(value: string): string {
  if (!/^[A-Za-z_][A-Za-z0-9_-]*$/.test(value)) throw Error("systemd: invalid account name");
  return value;
}

function amount(value: number): number {
  if (!Number.isSafeInteger(value) || value <= 0)
    throw Error("systemd: expected a positive integer");
  return value;
}

function render(options: ServiceOptions, deploy?: DeploymentOptions): ServiceArtifact {
  const { name, out = `${name}.service`, visibility } = options;
  if (!out.endsWith(".service")) throw Error("systemd: expected .service output");
  unit(out);
  const lines = ["[Unit]"];
  function field(key: string, value: string) {
    if (!value || value.trim() !== value || value.endsWith("\\"))
      throw Error("systemd: invalid " + key);
    lines.push(key + "=" + literal(value));
  }
  function units(key: string, values?: readonly Unit[]) {
    if (values?.length) field(key, values.map(unit).join(" "));
  }
  if (options.description !== undefined) field("Description", options.description);
  units("After", options.after);
  units("Wants", options.wants);
  units("Requires", options.requires);
  lines.push("", "[Service]");
  field("Type", options.type ?? "exec");
  if (options.scope === "system") {
    field("User", account(options.user));
    if (options.group !== undefined) field("Group", account(options.group));
  } else if (
    options.scope !== "user" ||
    options.user !== undefined ||
    options.group !== undefined
  ) {
    throw Error("systemd: invalid service identity");
  }
  if (options.workingDirectory !== undefined)
    field("WorkingDirectory", path(options.workingDirectory));
  if (options.environmentFile !== undefined)
    field("EnvironmentFile", path(options.environmentFile));
  const env = options.environment ?? {};
  for (const key of Object.keys(env).sort()) {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) throw Error("systemd: invalid environment key");
    lines.push("Environment=" + word(key + "=" + env[key]));
  }
  const credentials = options.credentials ?? {};
  for (const key of Object.keys(credentials).sort()) {
    if (!/^[A-Za-z0-9_-][A-Za-z0-9_.-]{0,254}$/.test(key)) throw Error("invalid credential name");
    field("LoadCredential", key + ":" + path(credentials[key]!));
  }
  const command = [word(":" + path(options.executable))];
  for (const arg of options.args ?? []) {
    if (typeof arg === "string") command.push(word(arg));
    else {
      if (arg.kind !== "credential" || !Object.hasOwn(credentials, arg.name))
        throw Error("undeclared systemd credential " + arg.name);
      command.push('"%d/' + arg.name + '"');
    }
  }
  lines.push("ExecStart=" + command.join(" "));
  if (options.restart !== undefined) field("Restart", options.restart);
  if (options.restartSec !== undefined) field("RestartSec", amount(options.restartSec) + "s");
  if (options.memoryMax !== undefined) {
    if (!/^[1-9][0-9]*[KMGT]$/.test(options.memoryMax)) throw Error("systemd: invalid MemoryMax");
    field("MemoryMax", options.memoryMax);
  }
  if (options.cpuQuotaPercent !== undefined)
    lines.push("CPUQuota=" + amount(options.cpuQuotaPercent) + "%");
  for (const [key, value] of [
    ["NoNewPrivileges", options.noNewPrivileges],
    ["PrivateTmp", options.privateTmp],
    ["ProtectSystem", options.protectSystem],
  ] as const) {
    if (value !== undefined)
      field(key, typeof value === "boolean" ? (value ? "yes" : "no") : value);
  }
  if (options.wantedBy?.length) {
    lines.push("", "[Install]");
    units("WantedBy", options.wantedBy);
  }
  const files = deploy?.files ?? {};
  const paths = Object.keys(files).sort();
  const file = genRule({
    name,
    out,
    tool: deploy ? "anvix:systemd-deploy" : "anvix:write-file",
    args: [
      lines.join("\n") + "\n",
      ...(deploy
        ? [
            JSON.stringify({
              directory: deploy.directory,
              scope: options.scope,
              enable: deploy.enable ?? false,
              healthCheck: deploy.healthCheck,
              retain: deploy.retain,
              paths,
            }),
          ]
        : []),
    ],
    ...(deploy && { deps: [deploy.binary], srcs: paths.map((key) => files[key]!) }),
    ...(options.package && { package: true }),
    ...(visibility && { visibility }),
  });
  return { ...file, unit: out };
}

export function service(options: ServiceOptions): ServiceArtifact {
  return render(options);
}

/** Build a service unit. Only the deploy command activates it. */
export function deployment(options: DeploymentOptions): ServiceArtifact {
  if (options.enable && !options.wantedBy?.length) throw Error("systemd: enable requires wantedBy");
  return render({ ...options, executable: `${options.directory}/current/app` }, options);
}
