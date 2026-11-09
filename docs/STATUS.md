# Status

_Last updated: 2026-11-09_

## Done

- Design interview and living docs (merged into `main`).
- Guardrails skeleton (branch `guardrails/skeleton`):
  - Workspace crates: `mvs-core` (pure logic: determinism hashing, seeded RNG), `mvs-script` (sandboxed LuaJIT runtime), `mvs-app` (a placeholder egui/wgpu window), `xtask`.
  - `cargo xtask check|ci|dist|install-hooks`, with time budgets on test execution.
  - Git hooks, Claude Code hooks, the clippy determinism bans, and the CI workflow.
  - Personal cloud environment "mvs", with a setup script that installs MinGW, the software Vulkan driver and the Windows Rust target, then fetches crates. The script is unproven until a fresh session starts on it.
  - The Windows cross-build (`x86_64-pc-windows-gnu`) works, LuaJIT included. The `.exe` depends only on system DLLs.

## In progress

- Review of `guardrails/skeleton`: the user tries the Windows build (via a local `cargo xtask dist`, or the CI artifact after merge).

## Next up

1. MVP feature specs in `docs/features/` for the features that need design.

## Known issues

- `CLAUDE.md` still says the commands become available "once the guardrails skeleton lands". That line needs an approved edit after this branch merges.
- The Windows `.exe` hasn't been run on real Windows yet.

## Open questions

- None.
