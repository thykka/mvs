# Workflow

How work gets done in this repo, by humans and by agent sessions. The guiding principle is to keep things lightweight and spend tokens and time where they matter.

## Session ritual

**Start:**
1. Read `CLAUDE.md`, then `docs/STATUS.md`.
2. Read only the other docs the task needs (the map is in `DESIGN.md`).

**End:** in the same branch as the code, update:
- `docs/STATUS.md`, with live state only: what's in progress, next up, not yet checked, known issues and open questions. How a finished feature is built goes in its spec's Implementation notes, and that it's finished is its ROADMAP checkbox.
- `docs/ROADMAP.md` checkboxes
- `docs/dev/LESSONS.md`, if any mistakes happened
- `DESIGN.md` or a new ADR, if a decision was made

## Platform usage

- The repo, git and these docs are the whole system. There are **no GitHub issues and no PRs**.
- GitHub Actions is only a thin runner, and all check logic lives in `cargo xtask`. Moving off GitHub means rewriting one short YAML file.
- **Features and todos:**
  - `ROADMAP.md` is the feature list.
  - `docs/features/<name>.md` holds a spec, only when a feature needs design.
  - `STATUS.md` → "Next up" is the active queue, kept to 3–7 items.
- **Code TODOs** must use the form `TODO(scope): …`. They're counted for visibility, never as a failure.

## Branches and merging

- Each piece of work goes on its own branch named `<scope>/<topic>`, for example `text-layers/fades`.
- **Cloud sessions** start on an assigned `claude/<random-name>` branch. Once the task is clear, and before the first push, rename it locally (`git branch -m <scope>/<topic>`) and push the new name. Renaming after a push leaves the old branch on the remote for the user's periodic cleanup.
- **Desktop sessions** can't write `.git/config` (the Bash sandbox refuses it), and git commands that do so fail partway through.
  - Create branches with `git switch --no-track -c <scope>/<topic> origin/main`, so no upstream is written.
  - After a refused config write, check what the command did (`git branch --list <name>`) before retrying.
  - After `git branch -D`, check `git config --local --get-regexp '^branch\.'` for a leftover section, and give the user `git config --local --remove-section branch.<name>` if one is there.
- **Agent authorization:** the agent may commit and push to feature branches without asking. It touches `main` only on the user's explicit "merge".
- When work is ready, the agent gives a short summary in chat: what changed, how to try it, and anything to check. Lasting state goes in `STATUS.md`, not in chat.
- **Merge flow:** after the user says "merge", `git fetch origin main`, rebase the branch onto `origin/main` (no squash), then `git push origin <branch>:main`. Local `main` is never used: in a reused cloud container it can be hours old. The remote accepts only a fast-forward, so if `main` moved since the fetch the push is refused: fetch and rebase again. If the rebase can't find the branch's base (the cloud clone keeps only 50 commits of history), `git fetch --unshallow origin main` first. Then delete the local branch: confirm `git merge-base --is-ancestor <branch> origin/main`, then `git branch -D <branch>`. Plain `-d` refuses whenever the rebase moved the branch, because its pushed copy no longer matches. **Cloud agent sessions can't delete remote branches** (the session's git proxy refuses with 403), so don't try. The user deletes old branches periodically.
- **Never force-push a rebased branch** (auto mode refuses it as destructive anyway). To publish a rebased branch before a merge, push it under a new name, `<scope>/<topic>-2`, and leave the old one for the user's cleanup. During a merge, don't push the feature branch itself: only `<branch>:main`.

## Commits

- The format is `scope: summary`, for example `text-layers: configurable fade-ins and fade-outs`.
- Group the edits that belong to one scope into the same commit. A change spanning several scopes is usually several commits.
- There is no commit-msg hook. If format mistakes recur, LESSONS.md decides whether to add one.

### Scopes

Add a line here to introduce a new scope.

- `audio`: decoding, playback, analysis
- `render`: GPU pipeline, compositor
- `layers`: shared layer model and behavior
- `text-layers`
- `image-layers`
- `video`: video clip layers, decoding, proxies
- `script`: Lua runtime and script API
- `modulation`
- `timeline`: time, tempo, timeline strip
- `ui`
- `export`
- `filters`: filter layers and filter definitions
- `project`: project model, serialization, commands and undo
- `docs`
- `guardrails`: lints, hooks, determinism and test infrastructure
- `ci`
- `build`: workspace, dependencies, xtask, dist

## Testing

- **What we test:** our own logic, such as the modulation chain, timing and tempo math, commands and undo, serialization, the Lua sandbox and bindings, layer fitting math and determinism.
- **What we don't test:** whether wgpu, egui, symphonia, ffmpeg or other dependencies do what they advertise. There are no UI tests.
- **Tier 0**, through `cargo xtask check` and the pre-commit hook, with a budget under 30 s on a warm cache: fmt check, clippy and unit tests (`--lib`).
- **Tier 1**, through `cargo xtask ci`, the pre-push hook and CI, with a budget under 2 min:
  - the determinism hash test at tiny resolution
  - example scripts run headless
  - capped property tests for undo
  - project round-trip
  - API definitions freshness check
  - a few tiny reference images for compositing math
- **Markdown-only changes skip both tiers.** No check reads markdown, so the hooks pass `--skip-if-docs-only`: pre-commit skips Tier 0 when every staged file is `.md`, and pre-push skips Tier 1 when every file changed on the branch since `main` is `.md`. Run by hand, without the flag, `cargo xtask check` and `cargo xtask ci` always run. If a check ever starts reading markdown, drop this skip and the CI `paths-ignore`.
- **Budgets are enforced:** a tier whose test execution (compilation excluded) exceeds its budget fails. Slim the suite; don't raise the budget without the user's agreement.
- **Agent rules:**
  - During development, run only targeted tests (`cargo test -p <crate> <name>`).
  - Let the hooks run the full tiers.
  - Never rerun a suite without a code change in between.

## CI (GitHub Actions)

- **Every push to `main`:** `cargo xtask check` and `cargo xtask ci` on Linux, with caching. Pushes that change only `.md` files don't start a run (`paths-ignore`).
- **Not on feature branches** (decided by the user, 2026-11-29): the hooks already run both tiers there, so branch runs only repeated them. CI on `main` is the backstop: it checks exactly what was merged, on a clean machine, which also catches what the hooks can miss (unstaged edits in the working tree, a skipped hook, tests that skip on Windows). Each `main` run restores the previous one's cache; a branch can't share it while branches don't save their own. To check a branch anyway, use "Run workflow" in the Actions tab.
- **Releases** are built only from `main`, by `.github/workflows/release.yml`, triggered by a version tag, never on feature branches. To release:
  1. Raise `version` in the workspace `Cargo.toml` on a branch, and merge it.
  2. Tag that commit on `main` with the same version (`v0.1.0` for `0.1.0`) and push the tag.
  3. The workflow checks that the tag is on `main` and matches the version, then builds in parallel and zips each `dist/` with `LICENSE` and `THIRD-PARTY-LICENSES.txt`: on Windows `mvs.exe` (`cargo xtask dist`), on macOS a universal `mvs.app` for Apple Silicon and Intel (`cargo xtask dist universal-apple-darwin`). A last job creates a **draft** GitHub Release with both zips and generated notes.
  4. Edit the notes and publish the draft. Mention that ffmpeg is a prerequisite (`winget install ffmpeg`, `brew install ffmpeg`), and that neither build is signed by a developer certificate: Windows SmartScreen warns, and macOS blocks the first launch until **System Settings → Privacy & Security → Open Anyway** (or `xattr -dr com.apple.quarantine mvs.app`). The Mac app is only ad-hoc signed, which Apple Silicon needs to run it at all; notarizing it needs a paid Apple Developer account.
- **Trying a release change:** "Run workflow" on the release workflow builds both platforms on any branch without releasing; the zips are the run's artifacts.
- **Mac builds locally:** `cargo xtask dist` on a Mac makes `dist/mvs.app` for that Mac's CPU; `cargo xtask dist universal-apple-darwin` needs both targets (`rustup target add aarch64-apple-darwin x86_64-apple-darwin`).
- **The Rust version is pinned** in `rust-toolchain.toml` (guardrail #19), and rustup installs it everywhere on first use. To move to a newer Rust, raise the pin and fix any new clippy lints in the same branch.
- **Linux needs the ALSA headers** for cpal (`apt-get install libasound2-dev`). The workflow and the cloud environment's setup script install them.
- **The render tests need a GPU adapter.** CI uses lavapipe, Mesa's software Vulkan driver (`apt-get install mesa-vulkan-drivers`).
- **The video tests need ffmpeg** (with libx264) to generate their clip, and skip without it. CI installs it (`apt-get install ffmpeg`).
- **No Windows build in CI.** Windows builds happen locally with `cargo xtask dist`. Windows-only compile errors surface there, because CI only compiles for Linux.

## Local Windows builds

- **One-time setup:** install Rust (rustup), the Visual Studio Build Tools (C++ workload), and ffmpeg (`winget install ffmpeg`).
- **Build:** `cargo xtask dist` produces a native MSVC build in `dist/`. It works on any branch.
- **Dev builds** (`cargo run -p mvs-app`) are fully unoptimized, dependencies included, so video plays slowly there (a proxy frame decodes in about 100 ms against 2 ms in release). Optimizing dependencies in dev builds was tried and removed: it doubled cold builds and CI. Test the app with `cargo xtask dist`, and measure performance only in a release build.
- **Install the git hooks:** `cargo xtask install-hooks`. Agent sessions install them automatically through a SessionStart hook.
- **Licenses:** mvs is GPL-3.0-or-later. `cargo deny check licenses` checks every dependency's license against `deny.toml`, which lists only GPL-3.0-compatible ones. `cargo xtask notices` regenerates `THIRD-PARTY-LICENSES.txt` (cargo-about, from `about.toml` and `about.hbs`), which `dist` copies next to the exe with `LICENSE`. After adding or updating a dependency, run `cargo xtask notices` and commit the regenerated file. `cargo xtask licenses` runs both checks: `cargo deny` and whether the committed notices match a fresh generation. CI runs it (guardrail #20); the hooks don't, since the tools are installed separately: `cargo install --locked cargo-deny` and `cargo install --locked cargo-about --features cli`.
- **Cross-build from Linux:** `cargo xtask dist x86_64-pc-windows-gnu`, which needs `mingw-w64` (installed by the cloud environment's setup script). Useful for checking that Windows-specific code compiles from a cloud session.
