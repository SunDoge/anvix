declare module "anvix/legacy" {
  export function build(project: {
    bin: string;
    cpp: { src: `${string}.cpp`; flags?: string[] }[];
    assets?: Record<
      string,
      { file: string } | { tool: string; inputs: string[]; args: string[]; output: string }
    >;
  }): void;
}
