# Artifact manifest v1

Manifests record hashes and metadata, never proprietary BIOS images. The synthetic fixture represents an **empty byte sequence**, whose SHA-256 digest is public and deterministic.

The verifier streams file bytes, calculates SHA-256 and size, and compares to the manifest. It must reject duplicate logical names, unsafe paths, mismatch, missing artifacts, and symlink escape when resolving manifest entries. `logical_name` is a label, not a filesystem path.

`origin` is self-reported metadata and does **not** establish copyright ownership or provenance. Hash equality does not prove legality or full platform compatibility. A minimal CLI is now available: `biosdevkit verify-manifest <manifest> --root <dir> [--expected-size <path>=<bytes>]...`.

The synthetic test checks duplicate names and streams fixture bytes through SHA-256 and size verification. Since logical names are labels, they MUST NOT be joined to directories as paths. The file-reading verifier rejects unsafe paths and symlink escape before opening files, and filesystem tests cover valid and malicious temporary directories.

## Standard sha256sum manifest front-end (Issue #15, F6)

`src/sha256_manifest.rs` provides a strict parser and verifier for standard
`sha256sum` text lines of the form `<64-hex digest><space><space-or-*><path>`.

Supported forms:
- text mode: `<digest>  <path>` (two spaces)
- binary mode: `<digest> *<path>` (space then `*`)

GNU backslash-escaped filenames (lines beginning with `\`) are explicitly
rejected with a distinct reason; they are never ambiguously interpreted.
Full GNU compatibility is not provided; any unsupported form fails closed.

An explicit root/base directory is always required. Manifest paths are resolved
through `artifact_paths::open_mapped`, so absolute paths, `..` traversal,
symlinks, non-regular files and missing files are rejected with distinct reasons.
Duplicate manifest entries are rejected.

Safe resolution is currently implemented only on Linux x86_64/aarch64 (#15).
On other platforms manifest verification fails closed with an explicit
unsupported-resolution error; it does not fall back to unsafe path handling.

Standard `sha256sum` lines carry no expected size. Size validation is performed
only when an expected size is supplied separately (via the `expected_sizes` map);
otherwise no size claim is made and size is not reported as verified. A supplied
size mismatch is a distinct failure reason. Hash mismatch is also a distinct
reason.

No new hash implementation or dependency is used: SHA-256 verification reuses
`artifacts::verify`.


## CLI

```
biosdevkit verify-manifest <manifest> --root <dir> [--expected-size <path>=<bytes>]...
```

`--expected-size` is repeatable and takes `PATH=BYTES` (the last `=` separates
path from size). Every supplied path must match a manifest entry, and a path may
be supplied only once; otherwise verification fails. Size is checked only when
supplied; omission makes no size claim. An empty manifest is an error. Exit
status is nonzero with a path-scoped error message on failure; the exact OS
detail text is not stable.
