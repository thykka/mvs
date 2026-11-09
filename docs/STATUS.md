# Status

_Last updated: 2026-11-09_

## Done

- Design interview completed, with all decisions recorded in `DESIGN.md`.
- Living docs bootstrapped (branch `docs/bootstrap`).

## In progress

- Docs review: waiting for the user to review and merge `docs/bootstrap`.

## Next up

1. Guardrails skeleton (Phase 0 in `ROADMAP.md`) on its own branch.
2. Saved setup script for the cloud environment (Rust, MinGW, software Vulkan, ffmpeg).
3. MVP feature specs in `docs/features/` for the features that need design.

## Known issues

- None yet.

## Open questions

- Can LuaJIT, built through `mlua`, cross-compile to `x86_64-pc-windows-gnu` reliably in CI? This gets checked during the skeleton. If it's fragile, CI drops the Windows build and only local `cargo xtask dist` builds remain.
