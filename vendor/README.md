# vendor

Patched copies of upstream crates, applied through `[patch.crates-io]` in the root `Cargo.toml`.
Each entry states the upstream version, the change, and the condition for removing it. Nothing else
belongs here; vendoring is a last resort, never a way to fork behaviour.

No crate is vendored at present. A new entry adds a row to this table and a `[patch.crates-io]` line
in the root `Cargo.toml`:

| Crate | Upstream | Change | Remove when |
|---|---|---|---|

The last entry, `egui-winit` 0.36.2 (a cfg fix for `DroppedFile` on wasm32), was removed when
egui-winit 0.37.0 compiled for `wasm32-unknown-unknown` unpatched (#49).
