# anvix-delta

Apply a versioned Anvix patch in a Rust application. The default client has no Anvix CLI, build graph or native libzstd dependency. Use a path dependency on this crate in a checkout, or pin the Anvix Git repository to a revision containing it.

```rust
fn stage() -> anyhow::Result<()> {
    // Authenticate the patch against your signed release metadata first.
    anvix_delta::apply("installed", "release.avdelta", "staged")?;
    Ok(())
}
```

Use immutable local inputs and a private, writable parent for the new path. A single-file patch needs the exact previous file. A directory patch needs the previous regular file set with matching relative paths and content. Keep mutable user data elsewhere. Apply checks the BLAKE3 trailer, base fingerprint and reconstructed file digests, and writes to temporary storage before publishing the new path. Handle download, publisher authentication, switching versions and rollback in the application. On errors keep the current release and offer a verified full download.

Enable the optional `generate` feature on the release builder for `create(old, new, output, Algorithm::Bsdiff)` or `Algorithm::Zstd`. Generation uses libzstd. Both inputs must be files or both directories. Output must be a fresh path outside the inputs.

## Format v1

The stream starts with `ANVXDLT` followed by byte 1. Postcard metadata blocks have a little-endian u32 byte length. The header declares the algorithm, input kind, base fingerprint and file count. Sorted records contain UTF-8 paths, Unix permissions, target BLAKE3, sizes and an action, followed immediately by the recorded number of payload bytes. Actions reuse a base file by name, decode a complete Zstd frame or apply a same-path delta. Zstd deltas use the old bytes as raw history. Bsdiff deltas contain a Zstd-compressed bsdiff-rs instruction stream. The last 32 bytes are BLAKE3 over the preceding bytes. These are Anvix patches, incompatible with standalone bspatch.

Limits are 256 MiB per file, 100,000 files and 8 GiB total input per tree. Memory depends on the largest file. Directory mode supports regular files with portable UTF-8 names and rejects symlinks and special files. Empty directories, extended attributes, ownership and timestamps are omitted. For signed bundles and trees requiring links, patch the packaged file.
