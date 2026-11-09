# mvs — music visualizer studio

Native Windows tool (Rust + egui + wgpu + LuaJIT) for building audio-reactive music videos and rendering them to MP4.

## Start every session

1. Read `docs/STATUS.md`, then only the docs your task needs (map in `docs/DESIGN.md` → "Docs map").
2. Follow `docs/dev/WORKFLOW.md` (branches, scoped commits, merge flow, testing rules, session end ritual).

## Commands

Available once the guardrails skeleton lands (see `docs/ROADMAP.md`, Phase 0).

- `cargo xtask check`: Tier 0 (fmt, clippy, unit tests). Runs as the pre-commit hook.
- `cargo xtask ci`: Tier 1 (integration and determinism). Runs as the pre-push hook and in CI.
- `cargo test -p <crate> <name>`: targeted tests while developing.

## Rules

- Don't run a full test tier twice without a code change in between. The hooks already run them.
- Commit messages are `scope: summary`, using a scope from the list in `docs/dev/WORKFLOW.md`.
- Never edit this file without the user's explicit approval. Propose additions in chat (see the lessons loop in `docs/dev/LESSONS.md`).
