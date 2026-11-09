# Guardrails

Guardrails are automated checks that hold regardless of who writes the code or how carefully they read the docs. Prefer a guardrail to a prose rule wherever a rule can be checked mechanically.

Planning a feature includes deciding which guardrails it needs, and those guardrails are implemented **before** the feature code.

## Enforcement layers

1. **Claude Code hooks** (`.claude/settings.json`): rustfmt runs after edits, and `git commit`/`git push` are blocked unless the matching tier passes.
2. **Git hooks**, checked into the repo and installed with one command: pre-commit runs Tier 0 and pre-push runs Tier 1.
3. **CI** runs Tier 1 on every push.
4. **Merge rule:** merge only green branches. This is honor-system, because branch protection isn't available on this private repo's plan.

## Guardrail list

Status values: `planned`, `active`.

| # | Guardrail | Protects | Enforcement | Tier | Status |
|---|---|---|---|---|---|
| 1 | `cargo fmt --check` | Consistent formatting | xtask, hooks | 0 | planned |
| 2 | Clippy with a curated lint set, `-D warnings` | Code quality | xtask, hooks | 0 | planned |
| 3 | Wall-clock and RNG ban: clippy `disallowed_methods` forbids `Instant::now`, `SystemTime` and unseeded RNG outside one whitelisted module (preview scheduler and UI) | Deterministic export | Clippy | 0 | planned |
| 4 | Lua sandbox: no `os.time`, `os.clock` or `io`, and the global `math.random` is replaced by a seeded, frame-time-based version | Script determinism | Runtime | — | planned |
| 5 | Determinism test: export a test project twice, and render frame N from a fresh start twice; frame hashes must match bit-for-bit (tiny resolution) | Deterministic export | Test | 1 | planned |
| 6 | Example scripts load and run about 60 frames headless with no errors, deterministically | Script API stays working | Test | 1 | planned |
| 7 | Undo round-trip: random commands followed by undoing all of them equals the original project (capped cases) | Undo correctness | Property test | 1 | planned |
| 8 | Project file round-trip: save → load → save are equal, with a schema version present | File format stability | Test | 1 | planned |
| 9 | API definitions freshness: generated LuaLS definitions match the committed file | Docs can't drift from the API | xtask | 1 | planned |
| 10 | A few tiny (64×64) reference images for compositing math: blend modes, linear vs sRGB | Our color pipeline | Test | 1 | planned |
| 11 | Tier time budgets: Tier 0 under 30 s, Tier 1 under 2 min; exceeding a budget fails the tier | The test suite stays lean | xtask | 0/1 | planned |
| 12 | Warning (not a failure) when `src/` changed but `docs/STATUS.md` didn't, compared with `main` | Docs stay current | xtask (pre-push) | 1 | planned |

## Adding a guardrail

1. Add a row to the table, with status `planned`.
2. Implement it, then change the status to `active`.
3. If it came from `LESSONS.md`, link the lesson entry.
