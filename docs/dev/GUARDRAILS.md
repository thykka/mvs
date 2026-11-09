# Guardrails

Guardrails are automated checks that hold regardless of who writes the code or how carefully they read the docs. Prefer a guardrail to a prose rule wherever a rule can be checked mechanically.

Planning a feature includes deciding which guardrails it needs, and those guardrails are implemented **before** the feature code.

## Enforcement layers

1. **Git hooks** (`.githooks/`): pre-commit runs Tier 0 and pre-push runs Tier 1. Install them with `cargo xtask install-hooks`.
2. **Claude Code hooks** (`.claude/settings.json`):
   - SessionStart installs the git hooks, so every agent session's commits and pushes are gated by them.
   - PreToolUse blocks git invocations that bypass the hooks (`--no-verify`, `commit -n`, `core.hooksPath` overrides).
   - PostToolUse runs rustfmt after Rust files are edited.
3. **CI** runs Tier 0 and Tier 1 on every push.
4. **Merge rule:** merge only green branches. This is honor-system, because branch protection isn't available on this private repo's plan.

## Guardrail list

Status values: `planned`, `partial`, `active`.

| # | Guardrail | Protects | Enforcement | Tier | Status |
|---|---|---|---|---|---|
| 1 | `cargo fmt --check` | Consistent formatting | xtask, hooks | 0 | active |
| 2 | Clippy with a curated lint set, `-D warnings` | Code quality | xtask, hooks | 0 | active |
| 3 | Wall-clock and RNG ban: clippy `disallowed_methods` forbids `Instant::now` and `SystemTime::now`; `disallowed_types` forbids `std` `HashMap`/`HashSet`, whose iteration order is random. Exceptions require an explicit `#[allow]` (the preview scheduler, UI and xtask). Add any RNG crate's unseeded constructors to `clippy.toml` when the crate is introduced. | Deterministic export | Clippy | 0 | active |
| 4 | Lua sandbox: no `os.time`, `os.clock` or `io`, and the global `math.random` is replaced by a seeded, frame-time-based version | Script determinism | Runtime | — | active |
| 5 | Determinism test: export a test project twice, and render frame N from a fresh start twice; frame hashes must match bit-for-bit (tiny resolution). The harness (`mvs_core::determinism`) and a script-level test are active; the export-level test lands with export. | Deterministic export | Test | 1 | partial |
| 6 | Example scripts load and run about 60 frames headless with no errors, deterministically | Script API stays working | Test | 1 | planned |
| 7 | Undo round-trip: random commands followed by undoing all of them equals the original project (capped cases) | Undo correctness | Property test | 1 | planned |
| 8 | Project file round-trip: save → load → save are equal, with a schema version present | File format stability | Test | 1 | planned |
| 9 | API definitions freshness: generated LuaLS definitions match the committed file | Docs can't drift from the API | xtask | 1 | planned |
| 10 | A few tiny (64×64) reference images for compositing math: blend modes, linear vs sRGB | Our color pipeline | Test | 1 | planned |
| 11 | Tier time budgets on test execution, excluding compilation: Tier 0 under 30 s, Tier 1 under 2 min. A tier that exceeds its budget is stopped and fails. | The test suite stays lean | xtask | 0/1 | active |
| 12 | Warning (not a failure) when `crates/` or `xtask/` changed but `docs/STATUS.md` didn't, compared with `main` | Docs stay current | xtask (pre-push) | 1 | active |
| 13 | Hook-bypass guard: the Claude Code PreToolUse hook blocks git invocations that skip hooks | The other guardrails can't be skipped | Claude Code hook | — | active |
| 14 | `unsafe_code = "deny"` workspace-wide; `dbg!` and `todo!` denied by clippy | Safety, no leftover debug code | Lints | 0 | active |
| 15 | Old project fixtures: a committed `project_v<N>.mvs.json` for every schema version must keep loading through the migrations | Old projects keep opening | Test | 1 | planned |
| 16 | Seek equivalence: modulation warm-up and script resimulate after a seek match a continuous run from frame 0 (modulation within ε, scripts by hash) | Seeking shows what export renders | Test | 1 | planned |
| 17 | Contained unsafe: `#[allow(unsafe_code)]` is only allowed in files on an allowlist in xtask (initially only the pixel-buffer module) | Memory safety outside one audited spot | xtask | 0 | planned |

## Adding a guardrail

1. Add a row to the table, with status `planned`.
2. Implement it, then change the status to `active`.
3. If it came from `LESSONS.md`, link the lesson entry.
