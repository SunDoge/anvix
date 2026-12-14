/** Anvix preloads this function. Scripts describe work, the Rust host executes it. */
declare function build(project: {
  bin: string;
  cpp: { src: `${string}.cpp`; flags?: string[] }[];
  assets?: Record<
    string,
    { file: string } | { tool: string; inputs: string[]; args: string[]; output: string }
  >;
}): void;
