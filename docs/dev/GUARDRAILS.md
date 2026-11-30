# Guardrails

Guardrails are automated checks that hold regardless of who writes the code or how carefully they read the docs. Prefer a guardrail to a prose rule wherever a rule can be checked mechanically.

Planning a feature includes deciding which guardrails it needs, and those guardrails are implemented **before** the feature code.

## Enforcement layers

1. **Git hooks** (`.githooks/`): pre-commit runs Tier 0 and pre-push runs Tier 1, each skipped when only markdown changed (see `WORKFLOW.md` → Testing). Install them with `cargo xtask install-hooks`.
2. **Claude Code hooks** (`.claude/settings.json`):
   - SessionStart installs the git hooks, so every agent session's commits and pushes are gated by them.
   - PreToolUse blocks git invocations that bypass the hooks (`--no-verify`, `commit -n`, setting `core.hooksPath`). It parses the command like a shell (`.claude/hooks/hook-bypass-guard.awk`) and checks only the arguments of commands that are git, so mentions in messages, heredoc bodies and patterns pass, and reading `core.hooksPath` is allowed. Its cases are in `hook-bypass-guard.test.sh`, which `cargo xtask check` runs (on Linux).
   - PostToolUse runs rustfmt after Rust files are edited: after Edit/Write on a `.rs` file, and after any Bash call while git sees a changed or new `.rs` file, since shell edits bypass the Edit/Write branch (`.claude/hooks/fmt-rust.sh`).
3. **CI** runs Tier 0 and Tier 1 on every push to `main` (decided by the user, 2026-11-29). Feature branches are gated by the hooks alone.
4. **Merges don't wait for CI** (decided by the user, 2026-11-28): the hooks run the same tiers with the same pinned toolchain (#19), so a branch the hooks passed should pass CI. CI is the backstop. If it fails, fix it on a new branch.

## Guardrail list

Status values: `planned`, `partial`, `active`.

| # | Guardrail | Protects | Enforcement | Tier | Status |
|---|---|---|---|---|---|
| 1 | `cargo fmt --check` | Consistent formatting | xtask, hooks | 0 | active |
| 2 | Clippy with a curated lint set, `-D warnings` | Code quality | xtask, hooks | 0 | active |
| 3 | Wall-clock and RNG ban: clippy `disallowed_methods` forbids `Instant::now` and `SystemTime::now`; `disallowed_types` forbids `std` `HashMap`/`HashSet`, whose iteration order is random. Exceptions require an explicit `#[allow]` (the preview scheduler, UI and xtask). Add any RNG crate's unseeded constructors to `clippy.toml` when the crate is introduced. | Deterministic export | Clippy | 0 | active |
| 4 | Lua sandbox: no `os`, `io`, `debug`, `package`/`require`, `ffi` or `jit` for scripts (`ffi` is loaded but kept in the registry for the pixel API's own chunk; `jit` is opened to turn the compiler on, then removed); `load`/`loadstring` take text only and `string.dump` is removed; `math.random` and `rnd` are seeded from the layer seed and restarts with every fresh state (`crates/mvs-script/src/sandbox.rs`) | Script determinism | Runtime | — | active |
| 5 | Determinism test: export a test project twice, and render frame N from a fresh start twice; frame hashes must match bit-for-bit (tiny resolution). The harness (`mvs_core::determinism`), a script-level test, an analysis-track test (`crates/mvs-audio/tests/determinism.rs`) and a render-level test (`crates/mvs-render/tests/determinism.rs`, 160×90, read back through the double-buffered `Readback`), an image-content test (`crates/mvs-render/tests/image_layer.rs`) and the export-level test (`crates/mvs-export/tests/determinism.rs`: the export loop twice over 30 frames with a hashing sink, and frame N from a fresh start, with audio, LFO and random modulators) are active, as is a video-layer export test (`crates/mvs-export/tests/video.rs`, a clip ffmpeg generates; skipped without ffmpeg). | Deterministic export | Test | 1 | active |
| 6 | Example scripts load and run about 60 frames headless with no errors, deterministically | Script API stays working | Test | 1 | planned |
| 7 | Undo round-trip: random commands followed by undoing all of them equals the original project, and redoing all of them equals the edited state (capped at 200 cases). Harness in `mvs_core::testkit::undo`; the project test is `crates/mvs-core/tests/project.rs`. | Undo correctness | Property test | 1 | active |
| 8 | Project file round-trip: save → load → save are equal, with a schema version present. Harness in `mvs_core::testkit::roundtrip`; the project test is `crates/mvs-core/tests/project.rs`. | File format stability | Test | 1 | active |
| 9 | API definitions freshness: generated LuaLS definitions match the committed file | Docs can't drift from the API | xtask | 1 | planned |
| 10 | A few tiny (64×64) reference images for compositing math: blend modes, linear vs sRGB. `crates/mvs-render/tests/compositing.rs` compares each render with `tests/reference/*.png` and with a CPU model of the spec's formulas, so blessing (`MVS_BLESS=1`) can't hide a wrong result. | Our color pipeline | Test | 1 | active |
| 11 | Tier time budgets on test execution, excluding compilation: Tier 0 under 30 s, Tier 1 under 2 min. A tier that exceeds its budget is stopped and fails. | The test suite stays lean | xtask | 0/1 | active |
| 12 | Warning (not a failure) when `crates/` or `xtask/` changed but `docs/STATUS.md` didn't, compared with `main` | Docs stay current | xtask (pre-push) | 1 | active |
| 13 | Hook-bypass guard: the Claude Code PreToolUse hook blocks git invocations that skip hooks, parsing the command so mere mentions pass. Self-test `.claude/hooks/hook-bypass-guard.test.sh` runs in `cargo xtask check` (skipped on Windows). | The other guardrails can't be skipped | Claude Code hook, xtask | 0 | active |
| 14 | `unsafe_code = "deny"` workspace-wide; `dbg!` and `todo!` denied by clippy | Safety, no leftover debug code | Lints | 0 | active |
| 15 | Old project fixtures: a committed `crates/mvs-core/tests/fixtures/project_v<N>.mvs.json` for every schema version must keep loading through the migrations. Harness in `mvs_core::testkit::fixtures`; checked by `crates/mvs-core/tests/project.rs`, which also requires the current fixture to load without warnings and save back unchanged. | Old projects keep opening | Test | 1 | active |
| 16 | Seek equivalence: modulation warm-up and script resimulate after a seek match a continuous run from frame 0 (modulation within ε, scripts by hash). The harness (`mvs_core::testkit::seek`), the modulation tests (`crates/mvs-core/tests/modulation.rs`, plus a pipeline-level seek in `crates/mvs-render/tests/pipeline.rs`) and the script resimulate tests (`crates/mvs-render/tests/scripts.rs` and `pipeline.rs`, by state and frame hash) are active. | Seeking shows what export renders | Test | 1 | active |
| 17 | Contained unsafe: `unsafe_code` may appear (outside comments) only in files on `UNSAFE_ALLOWLIST` in xtask: the pixel-buffer module (`crates/mvs-script/src/pixel_buffer.rs`). Also fails if a crate opts out of the workspace lints, the workspace drops `unsafe_code = "deny"`, or an allowlist entry is stale. | Memory safety outside one audited spot | xtask | 0 | active |
| 18 | One GPU device per test process: clippy `disallowed_methods` forbids `Gpu::headless`; tests call `Gpu::shared_for_tests()`, which hands out one device behind a lock. Only that helper and the headless tools (examples) `#[allow]` it. | GPU tests don't crash software drivers (lavapipe in CI) | Clippy | 0 | active |
| 19 | One pinned Rust toolchain: `rust-toolchain.toml` names the version, clippy and rustfmt. rustup installs it for the hooks, CI (`rustup toolchain install` in `ci.yml`) and local builds alike, so a new clippy lint arrives everywhere at once, when the pin is raised on purpose. From [LESSONS](LESSONS.md#guardrails-local-clippy-older-than-cis). | Local checks and CI agree | rustup, CI | 0 | active |
| 20 | Dependency licenses: `cargo xtask licenses` runs `cargo deny check licenses bans sources` against `deny.toml` (GPL-3.0-compatible licenses only, crates.io only) and fails if `THIRD-PARTY-LICENSES.txt` differs from a fresh `cargo xtask notices`. CI only, with prebuilt tools (`taiki-e/install-action`). | License compliance of releases | CI | 1 | active |

## Adding a guardrail

1. Add a row to the table, with status `planned`.
2. Implement it, then change the status to `active`. A guardrail whose feature doesn't exist yet gets its harness first, in `mvs_core::testkit` with self-tests that prove it catches bugs, and status `partial` until the feature's test uses it.
3. If it came from `LESSONS.md`, link the lesson entry.
