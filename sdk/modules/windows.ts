import { genRule, type Artifact, type Visibility } from "anvix/core";
import { xml } from "./xml.ts";

export function native() {
  return { kind: "native" } as const;
}
export function winsw() {
  return { kind: "winsw" } as const;
}

interface Common {
  name: string;
  displayName?: string;
  description?: string;
  start: "automatic" | "manual" | "disabled";
  account: "LocalService" | "NetworkService" | "LocalSystem";
  args?: readonly string[];
}

export type NativeOptions = Common &
  (
    | { start: "disabled"; startOnInstall?: false }
    | { start: "automatic" | "manual"; startOnInstall?: boolean }
  ) & {
    provider: ReturnType<typeof native>;
    /** Installation-relative key in msi.files, using forward slashes. */
    executable: `${string}.exe`;
    restartOnFailure?: never;
    package?: never;
  };

export type WinSWOptions = Common & {
  provider: ReturnType<typeof winsw>;
  executable: `%BASE%\\${string}` | `${string}:\\${string}`;
  restartOnFailure?: boolean;
  startOnInstall?: never;
  package?: boolean;
  visibility?: readonly Visibility[];
};

export interface NativeService {
  readonly kind: "native";
  readonly name: string;
  readonly displayName: string;
  readonly executable: string;
  readonly account: Common["account"];
  readonly start: Common["start"];
  readonly startOnInstall: boolean;
  readonly description?: string;
  readonly arguments?: string;
}

export interface WinSWArtifact extends Artifact {
  readonly xml: `${string}.xml`;
  readonly wrapper: `${string}.exe`;
}

// Windows argv quoting: double backslashes before a closing quote, and
// double plus one before an embedded literal quote.
function quote(arg: string): string {
  if (/[\r\n\0]/.test(arg)) throw Error("invalid service argument");
  if (arg && !/[\s"]/.test(arg)) return arg;
  let result = '"';
  let slashes = 0;
  for (const c of arg) {
    if (c === "\\") {
      slashes++;
      continue;
    }
    result += "\\".repeat(c === '"' ? slashes * 2 + 1 : slashes) + c;
    slashes = 0;
  }
  return result + "\\".repeat(slashes * 2) + '"';
}

export function service(options: NativeOptions): NativeService;
export function service(options: WinSWOptions): WinSWArtifact;
export function service(options: NativeOptions | WinSWOptions): NativeService | WinSWArtifact {
  const { name, displayName = name, description, start, account, executable } = options;
  if (!/^[a-zA-Z0-9_-]{1,200}$/.test(name) || !displayName.trim())
    throw Error("invalid Windows service name");
  const args = options.args?.map(quote).join(" ");
  if (options.provider.kind === "native") {
    if (
      executable.includes("\\") ||
      executable.includes(":") ||
      executable.startsWith("/") ||
      executable.split("/").some((part) => !part || part === "." || part === "..")
    )
      throw Error("expected a native MSI installation-relative executable");
    return {
      kind: "native",
      name,
      displayName,
      start,
      account,
      executable,
      startOnInstall: options.startOnInstall ?? false,
      ...(description !== undefined && { description }),
      ...(args && { arguments: args }),
    };
  }
  if (!/^(?:%BASE%|[A-Za-z]:)\\[^\\]/.test(executable) || executable.split("\\").includes(".."))
    throw Error("expected a WinSW absolute or %BASE% path");
  const mode = { automatic: "Automatic", manual: "Manual", disabled: "Disabled" }[start];
  const lines = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    "<service>",
    "  <id>" + name + "</id>",
    "  <name>" + xml(displayName) + "</name>",
    "  <description>" + xml(description ?? displayName) + "</description>",
    "  <executable>" + xml(executable) + "</executable>",
    "  <startmode>" + mode + "</startmode>",
    "  <serviceaccount><username>" +
      (account === "LocalSystem" ? "" : "NT AUTHORITY\\") +
      xml(account) +
      "</username></serviceaccount>",
  ];
  if (args) lines.push("  <arguments>" + xml(args) + "</arguments>");
  if (options.restartOnFailure) lines.push('  <onfailure action="restart" delay="10 sec"/>');
  lines.push("</service>", "");
  const file = genRule({
    name,
    out: name + ".xml",
    tool: "anvix:write-file",
    args: [lines.join("\n")],
    ...(options.package && { package: true }),
    ...("visibility" in options && options.visibility && { visibility: options.visibility }),
  });
  return {
    ...file,
    xml: `${name}.xml`,
    wrapper: `${name}.exe`,
  };
}
