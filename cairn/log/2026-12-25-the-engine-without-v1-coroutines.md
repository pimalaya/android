---
cairn: log
change: the-engine-without-v1-coroutines
date: 2026-12-25
---

# io-pimdir's engine pumped as async functions

The app's part of io-pimdir's change the-engine-on-io-free. Nothing a user sees changes, and the store keeps its format.

## What landed

- rust/src/offline.rs: the driver pumps io-pimdir's async verbs (`pimdir_sync`, `pimdir_upgrade`, `pimdir_mutate`) over `PimdirEngine` and asks Java what it asked before, in the same JSON. The options of a sync are a `PimdirSyncParams` value, and its report is lent by the caller, so a cut run still tells what landed.
- rust/src/search/refresh.rs: the index refresh is `pimdir_index_refresh`, its requests answered over `PimdirIndexSeam`.
- rust/src/ffi/vector.rs follows.
- flake.nix: the version of io-pimdir that rust/Cargo.lock locks is read from a git source too, so the tests find the spec's vectors on a git pin.
- io-pimdir and io-sasl are pinned to their `coroutine-v2` branches, and the family is relocked.

## Checks

- `cargo test`: 806 passed, 1 ignored. Clippy with `-D warnings` clean.
- `:app:assembleDebug` builds, and the JVM unit tests pass: 1,083 of the app (3 skipped) and 18 of the client.
- Nothing ran on a device or against a real account.

Capability moved: offline-store.
