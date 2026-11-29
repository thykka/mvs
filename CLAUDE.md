# mvs — music visualizer studio

Native Windows tool (Rust + egui + wgpu + LuaJIT) for building audio-reactive music videos and rendering them to MP4.

## Start every session

1. Read `docs/STATUS.md`, then only the docs your task needs (map in `docs/DESIGN.md` → "Docs map").
2. Follow `docs/dev/WORKFLOW.md` (branches, scoped commits, merge flow, testing rules, session end ritual).

## Commands

Install the git hooks with `cargo xtask install-hooks` (agent sessions install them automatically).

- `cargo xtask check`: Tier 0 (fmt, clippy, unit tests). Runs as the pre-commit hook.
- `cargo xtask ci`: Tier 1 (integration and determinism). Runs as the pre-push hook and in CI.
- `cargo test -p <crate> <name>`: targeted tests while developing.

## When something fails

A failure is a **lesson** unless it's the expected result of work in progress
(a compile error or failing test in code you're currently writing).
Lessons include: an environment or permission refusal, a doc instruction that
turned out wrong, a wrong assumption about a tool or API, an accidentally
tripped guardrail, and anything the user corrects.

On a lesson, before doing anything else:
1. Check `docs/dev/LESSONS.md` for a matching entry. Increment it, or add one. Confirm its cause against facts (command output, timestamps) before writing it.
2. Don't retry the same action unchanged. Diagnose first, or change the approach.
3. When an entry reaches count 2, propose a guardrail or a CLAUDE.md rule to the user.

## Rules

- Don't run a full test tier twice without a code change in between. The hooks already run them.
- In cloud sessions, once the task is clear, rename the assigned `claude/…` branch to `<scope>/<topic>` (see `docs/dev/WORKFLOW.md`) before the first push, and push there. This is standing permission to push to that branch.
- Commit messages are `scope: summary`, using a scope from the list in `docs/dev/WORKFLOW.md`.
- Edit files with the Edit tool. If a script does the edit instead, make it fail when an old text isn't found: the rustfmt hook reflows Rust files after every Bash call, so text copied from earlier output may no longer match.
- Changes that don't compile apart go in one commit, under the scope of the change that drives them. After a refused commit, check `git diff --cached --stat` before committing again.
- A background command returns immediately; wait for its completion notification before acting as if it ran. State how long something took only from `date` or a timestamp.
- When a tool's output contradicts what you believe, verify the belief before attributing the difference to the tool.
- In desktop sessions, run `git fetch`, `git rebase` and `git push` as separate plain commands, with no `cd`, chaining or redirects: the sandbox exclusion only matches a bare `git push …`, and the fetch needs `github.com` in `allowed_domains`.
- When a feature takes on an existing feature's behavior, generalize that feature's code and point the spec at its decisions; don't add a parallel copy or restate them.
- Never edit this file without the user's explicit approval. Propose additions in chat (see the lessons loop in `docs/dev/LESSONS.md`).
