# Status

_Last updated: 2026-11-09_

## Done

- Design interview and living docs.
- Guardrails skeleton (Phase 0):
  - Workspace crates: `mvs-core` (pure logic: determinism hashing, seeded RNG), `mvs-script` (sandboxed LuaJIT runtime), `mvs-app` (a placeholder egui/wgpu window), `xtask`.
  - `cargo xtask check|ci|dist|install-hooks`, with time budgets on test execution.
  - Git hooks, Claude Code hooks, the clippy determinism bans, and the CI workflow.
  - Personal cloud environment "mvs", with a setup script that installs MinGW, the software Vulkan driver and the Windows Rust target, then fetches crates. The script is unproven until a fresh session starts on it.
  - The Windows cross-build (`x86_64-pc-windows-gnu`) works, LuaJIT included. The `.exe` depends only on system DLLs.
  - A native MSVC build runs on the user's Windows machine. The static C runtime is linked to match LuaJIT (fixes LNK4098).

## In progress

- Nothing.

## Next up

1. MVP feature specs in `docs/features/` for the features that need design.

## Known issues

- `CLAUDE.md` still says the commands become available "once the guardrails skeleton lands". The proposed replacement is waiting for the user's approval: "Install the git hooks with `cargo xtask install-hooks` (agent sessions install them automatically)."

## Open questions

- None.
