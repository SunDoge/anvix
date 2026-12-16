import { native } from "anvix/internal";

/** Lexical operations on relative paths with forward slashes. */
export const { join, normalize, dirname, basename, extname, relative } = native;
