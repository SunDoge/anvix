import { native } from "anvix/internal";

/** Lowercase hexadecimal BLAKE3 digest of UTF-8 text or raw bytes. */
export const blake3 = native.blake3;

/** Lowercase hexadecimal SHA-256 digest of UTF-8 text or raw bytes. */
export const sha256 = native.sha256;

/** Lowercase hexadecimal SHA-512 digest of UTF-8 text or raw bytes. */
export const sha512 = native.sha512;
