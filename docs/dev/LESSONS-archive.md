# Lessons archive

Resolved entries moved out of [`LESSONS.md`](LESSONS.md), which keeps a one-line index of them under **Resolved**. An entry moves back there if its mistake happens again (the loop's step 5).

## Entries

### guardrails: pattern-matching guard was too broad
- Count: 2
- Seen: 2026-11-09 (`guardrails/skeleton`), 2026-11-10 (`ui/inspector-core`, twice)
- What happened: the first version of the hook-bypass guard grepped the whole Bash command text, so it blocked a docs edit that only mentioned `--no-verify`. It was narrowed to inspect only git invocations.
- Second time: a read-only query of git's hooks-path setting (to see where the hooks live) was blocked as a bypass, though only setting it bypasses the hooks. `git rev-parse --git-path hooks` answered the same question. Then a Bash command that wrote this very entry through a heredoc and also ran `git commit` was blocked, because the entry's text named that setting: the guard still matches the whole command once any git invocation is in it.
- Status: resolved → guardrail #13 rewritten (2026-11-10, approved by the user): the guard parses the command like a shell and checks only git's own arguments; reading the hooks path is allowed. Its self-test runs in `cargo xtask check`.

### workflow: retried an action the environment forbids
- Count: 2
- Seen: 2026-11-09 (merging `docs/bootstrap`: 3 attempts), 2026-11-09 (merging `guardrails/skeleton`: 1 attempt)
- What happened: WORKFLOW.md said to delete the branch after merging, and the agent kept trying to delete remote branches, which the cloud session's git proxy always refuses (403). The repeat wasn't logged here until the user pointed it out: the agent treated each failure as an environment quirk, not as a mistake.
- Status: resolved → WORKFLOW.md merge flow (delete the local branch only; the user deletes old remote branches periodically), plus the CLAUDE.md "When something fails" section, approved 2026-11-09.

### workflow: pre-commit checks the working tree, not the staged commit
- Count: 2
- Seen: 2026-11-09 (`project/project-model`), 2026-11-10 (`export/offline-render`)
- What happened: splitting work into scoped commits, the agent staged only the `timeline` files, but the pre-commit hook's `cargo xtask check` compiled the whole working tree, including an untracked test that needed the not-yet-staged `project` module, so the commit failed. The fix was `git stash push --keep-index --include-untracked`, then commit, then `git stash pop`.
- Second time: splitting the export-quality change into scoped commits, the agent staged `mvs-export` alone and stashed the app. But the new `ExportRequest.quality` field needed the app change too, so the hook's clippy failed. The commit was refused, yet its files stayed staged, and the next `git add crates/mvs-app && git commit` swept them into the `ui:` commit (7a5fd73), which was pushed. Nothing broke, but the history mislabels the ffmpeg changes.
- Status: resolved → CLAUDE.md rule on interdependent changes and refused commits, approved 2026-11-10.

### workflow: `git branch -d` refused after merging
- Count: 2
- Seen: 2026-11-09 (merging `audio/playback`), 2026-11-10 (merging `text-layers/text-layer`)
- What happened: a last docs commit was made on the feature branch after its final push, then rebased and fast-forwarded into `main`. `git branch -d` refused because the remote feature branch didn't have that commit, even though `main` did. Checking `git merge-base --is-ancestor <branch> origin/main` and then using `git branch -D` was correct. Pushing the feature branch before merging avoids it.
- Second time: the merge rebased the branch onto `main`, which had new commits, so the local branch no longer matched its pushed copy and `git branch -d` refused, although `git merge-base --is-ancestor` had just confirmed the branch was in `origin/main`. A rebase that moves the branch always makes `-d` refuse, so the merge flow should say to delete with `-D` after the ancestor check.
- Status: resolved → WORKFLOW.md merge flow (ancestor check, then `git branch -D`), approved 2026-11-10.

### guardrails: GPU tests crashed on CI's software driver
- Count: 2
- Seen: 2026-11-09 (`render/compositor`, reported by the user), 2026-11-10 (`export/offline-render`, caught before running)
- What happened: each compositing test created its own wgpu device, and the test harness runs tests on parallel threads. On the GitHub runner, the test binary died with SIGSEGV after 3 of 5 tests. 90 local runs on the same Mesa version (lavapipe and GL) never crashed, so the exact cause is unconfirmed. The fix removed concurrent device creation and teardown: each test process shares one device behind a mutex (`crates/mvs-render/tests/common`), and headless devices skip the GL backend (EGL). The agent had assumed parallel per-test devices were safe because they were locally.
- Second time: writing `crates/mvs-export/tests/determinism.rs`, the agent gave its second test its own `Gpu::headless()` with a comment claiming the tests "run on one thread here". They don't: the test harness runs them in parallel. It was caught on rereading, before any run, and replaced with the shared-device-behind-a-lock helper, now copied in two test crates.
- Status: resolved → guardrail #18 (`Gpu::shared_for_tests`, `Gpu::headless` disallowed by clippy), approved 2026-11-10.

### workflow: treated a background sleep as elapsed time
- Count: 1
- Seen: 2026-11-09 (`render/compositor`, pointed out by the user)
- What happened: waiting for CI, the agent started `sleep N` with `run_in_background`, which returns at once, and checked the Actions API in the same turn. It added up the sleep durations as if they had passed and told the user that steps were "stuck for 6+ / 15+ minutes" and that it had polled "25 minutes after the run finished". In fact the whole exchange took about 7 minutes and the run took 3. It also blamed the GitHub API for "stale" status. The background timers then piled up as pointless wakeups. The correct approach: to wait, block (a foreground `until` loop or one Monitor). Never start a background sleep and then act as if time has passed. Take elapsed time from `date` or from timestamps, never from intended waits. CI takes about 3 minutes, and the user can also just say when it's done.
- Status: resolved → CLAUDE.md rule on background commands and measured durations, approved 2026-11-09.
- If it recurs: add a non-blocking PreToolUse hook that, on a Bash call that is only a `sleep` with `run_in_background`, lets it run and adds the reminder "This returns immediately; end your turn and wait for its notification." Considered and deferred on 2026-11-09.

### workflow: explained away contradicting evidence
- Count: 1
- Seen: 2026-11-09 (`render/compositor`, pointed out by the user)
- What happened: while waiting for CI, the run's status kept contradicting the agent's sense of elapsed time (steps looked stuck, the run looked unfinished). Three times the agent blamed an outside cause ("GitHub's side", "the API reports late") without checking its own assumption, which one `date` would have disproved. It told the user to cancel a healthy run because of it.
- Status: resolved → CLAUDE.md rule on contradicting evidence, approved 2026-11-09.

### workflow: logged an unverified cause in LESSONS.md
- Count: 1
- Seen: 2026-11-09 (`render/compositor`, pointed out by the user)
- What happened: the agent's first entry for the CI polling mistake said it had polled "25 minutes after the run finished", which was false, and pushed it. A lesson with the wrong cause teaches the wrong fix. The user caught it, and the entry was rewritten.
- Status: resolved → CLAUDE.md "When something fails" step 1 (confirm the cause), approved 2026-11-09.

### workflow: shell edit skipped rustfmt, commit refused
- Count: 3
- Seen: 2026-11-10 (`ui/app-shell`), 2026-11-10 (`timeline/timeline-strip`), 2026-11-10 (`modulation/sources-chain`)
- What happened: the agent changed a Rust line with `sed` after its last `cargo fmt`. The PostToolUse rustfmt hook only runs on Edit/Write, so the line stayed unformatted and the pre-commit hook's fmt check refused the commit. Fix: run `cargo fmt` after any shell edit to Rust files, before committing.
- Second time: the agent edited `engine.rs` with a Python script and committed without `cargo fmt`; the pre-commit fmt check refused it.
- Third time, in a parallel session before the fix reached it: the modulation wiring was written with Python string replacements and committed without `cargo fmt`; the fmt check refused it and `cargo fmt --all` fixed it.
- Status: resolved → the rustfmt PostToolUse hook also runs after Bash calls when git sees a changed `.rs` file (GUARDRAILS.md → Enforcement layers), approved by the user 2026-11-10.

### workflow: force-pushed a rebased feature branch
- Count: 2
- Seen: 2026-11-10 (merging `ui/app-shell`), 2026-11-10 (`modulation/sources-chain`, rebasing onto `main` before a merge)
- What happened: after rebasing the branch onto `main`, the agent added `git push --force-with-lease` of the feature branch to the merge command, to keep the remote branch in step. The auto-mode classifier denied the whole command as destructive, so nothing in it ran. The WORKFLOW merge flow never asks for that push: rebase, fast-forward `main`, push `main`, then delete the local branch (`git branch -D` once `git merge-base --is-ancestor` confirms it's in `main`). The stale remote branch is left for the user's cleanup.
- Second time: asked to make `modulation/sources-chain` mergeable after the timeline landed on `main`, the agent rebased it and tried `git push --force-with-lease` to update the pushed branch. Denied again as destructive. The rebased branch was pushed under a new name, `modulation/sources-chain-2`, instead; the old one is left for cleanup.
- Status: resolved → WORKFLOW.md rule "Never force-push a rebased branch" (Branches and merging), approved by the user 2026-11-10.

### guardrails: local clippy older than CI's
- Count: 2
- Seen: 2026-11-10 (`text-layers/text-layer`), 2026-11-13 to 2026-11-28 (`video/clip-layers` onward)
- What happened: the hooks' clippy passed on the cloud box (Rust 1.97), but CI uses `dtolnay/rust-toolchain@stable` (Rust 1.99 that day), whose new `chunks_exact_to_as_chunks` lint failed the push. The agent reported the branch done without checking CI's result; it was found only when asked whether the branch was ready to merge. Check the branch's CI run before calling work ready. If it recurs, pin the toolchain (`rust-toolchain.toml`) so local and CI clippy agree.
- Second time: the same lint, on `.chunks_exact(ENTRY)` in `crates/mvs-video/src/proxy.rs`, added on `video/clip-layers` (2026-11-13). Every CI run failed from then on: runs 94 to 101, across three later branches, all merged to `main`. CI had Rust 1.100 by then, and the box still had 1.97. No session checked CI's result before calling work ready or merging, despite this entry. The user noticed on 2026-11-28.
- Status: resolved → guardrail #19 (`rust-toolchain.toml`, Rust 1.100.0), approved by the user 2026-11-28. Checking CI before every merge was proposed too, and declined: with one toolchain, the hooks already run what CI runs.

### workflow: merged onto a stale local `main` in a shallow clone
- Count: 2
- Seen: 2026-11-10 (merging `audio/device-recovery`), 2026-11-10 (merging `script/vector-mode`)
- What happened: the merge flow's `git checkout main && git pull --ff-only origin main` refused with "diverging branches". The session's local `main` had been created from `origin/main` when the container was cloned (`git reflog main`: 01:32), and `origin/main` had moved on 62 commits since. The clone is shallow (`--depth 50`), so git found no common ancestor and the two looked unrelated. `git fetch --unshallow origin main` then `git merge-base --is-ancestor <old main> origin/main` showed local `main` was only behind, so a fast-forward to `origin/main` lost nothing. In a cloud session, before fast-forwarding `main`, fetch `origin/main`, fast-forward local `main` to it first, and if git calls them diverged, deepen the history and check ancestry before touching either branch.
- Second time: `git checkout main && git merge --ff-only script/vector-mode` refused with "unrelated histories", and the push of `main` was rejected (nothing changed on the remote). Local `main` was still the container's original 7867e9c, from its clone at 01:32, about 20 hours before the session started at 21:50 in that same container (the reflogs of `main`, `origin/main` and `HEAD`). The harness checked out the session's branch but updated neither `main` nor `origin/main`. Work in a parallel session didn't cause it: that session touched only its own branch. Earlier in the session a plain `git fetch` had printed `+ 7867e9c...8aad487 main (forced update)`, and the agent told the user `main` had been force-updated without checking. `git fetch --unshallow origin main` and `git merge-base --is-ancestor 7867e9c origin/main` showed it was an ordinary fast-forward that the shallow clone hid. So the shallow clone fakes both "unrelated histories" and "forced update".
- Status: resolved → WORKFLOW.md merge flow: fetch `origin/main`, rebase onto it and push `<branch>:main`, never using local `main`; unshallow only if the rebase can't find the base. Approved by the user 2026-11-10. A SessionStart hook that unshallows every clone was considered and dropped: it wouldn't refresh a stale `main`, and fixing the misleading fetch output is already covered by the CLAUDE.md rule on verifying contradicting evidence.

### tooling: a scripted text replacement silently matched nothing
- Count: 2
- Seen: 2026-11-10 (`script/runtime`), twice
- What happened: the agent edited Rust files with Python `str.replace`, copying the old text from what it had written earlier. The PostToolUse hook had run rustfmt after the earlier Bash call and reflowed that text, so `replace` matched nothing and changed nothing, without an error. First a reflowed function signature in `draw.rs` (a compile error showed it), then the body of `Script::take_log`, which only a failing unit test revealed (the log of replaced Lua states was lost). Fix in the session: a small helper that refuses unless each old text occurs exactly once, used for every scripted edit after that.
- Status: resolved → CLAUDE.md rule "Edit files with the Edit tool. If a script does the edit instead, make it fail when an old text isn't found…", approved by the user 2026-11-10. (The first proposal's "exactly once" was dropped: it would forbid bulk renames.)
- Again on 2026-11-11 (`script/drawing-api-updates`): a Python edit to a test that rustfmt had just reflowed. The script followed the rule's second half and stopped with "substring not found", so nothing was lost; the redo used the Edit tool. The rule works as a net; preferring the Edit tool for single edits would have avoided the retry.
- Again on 2026-11-29 (`filters/review-fixes`): a Python edit to `media_paths_mut` that rustfmt had just reflowed onto one line. The assert stopped it and nothing was lost; the redo used the Edit tool. Same lesson: single edits go through Edit.

### environment: local desktop sandbox blocks pushes to GitHub
- Count: 2
- Seen: 2026-11-11 (`ui/async-file-dialogs`, macOS desktop session), 2026-11-12 (merging `docs/roadmap-post-mvp`)
- What happened: `git push` from the Claude desktop app's Bash sandbox failed with "CONNECT tunnel failed, response 403"; the sandbox report said `github.com:443` wasn't in the command's allowed domains. Unlike the cloud proxy's 403 on branch deletion, this one is lifted per command: re-run the push with `github.com` in `allowed_domains`.
- Then the pre-push hook's Tier 1 failed: the GPU tests (`mvs-export --test determinism`) found no adapter ("metal found no adapters"). The app itself runs on this Mac, so the sandbox likely hides the GPU from wgpu (not confirmed: running the test outside the sandbox was refused by auto mode). So in a sandboxed macOS desktop session, the agent can't push; the user pushes from their own terminal.
- Status: resolved → `sandbox.excludedCommands: ["git push *"]` in the user's `.claude/settings.local.json` on the Mac (gitignored), added with the user's approval 2026-11-11: a plain `git push …` and its pre-push hook run outside the sandbox, still through the permission flow. Don't chain it with `cd` or redirects, or it stays sandboxed.
- Second time: the merge flow ran as one command, `cd … && git fetch origin main && git rebase origin/main && git push origin <branch>:main`, so the exclusion didn't apply and the fetch failed with the same 403. Re-running it with `github.com` in `allowed_domains` worked (a docs-only push skips Tier 1, so the missing GPU didn't matter). Run fetch, rebase and push as separate plain commands, with no `cd`.
- Then: CLAUDE.md rule "In desktop sessions, run `git fetch`, `git rebase` and `git push` as separate plain commands…", approved by the user 2026-11-12.
- 2026-11-13 (merging `modulation/keyframes`), a related slip: the agent gave the plain `git push` `allowed_domains` too, following the first paragraph's advice, which predates the exclusion. The tool refused it before running: `allowed_domains` only applies to sandboxed commands, and the excluded push isn't sandboxed. Only `git fetch` takes `allowed_domains`; a plain `git push` takes nothing extra.

### environment: desktop sandbox refuses writes to `.git/config`
- Count: 4
- Seen: 2026-11-12 (merging `docs/roadmap-post-mvp`, `docs/lessons-desktop-merge`, then `docs/lua-api-reference`); 2026-11-13 (creating `modulation/keyframes`)
- What happened: `git branch -D docs/roadmap-post-mvp` deleted the branch but printed "could not lock config file .git/config" and "update of config-file failed". Branch deletion also removes a `branch.<name>` section from the config. The branch had no such section (`grep` found none afterwards), so nothing was left behind. The cause is likely the Bash sandbox denying writes to `.git/config`, though the repo folder is writable (not confirmed). Git commands that write the config (`branch -D`, `branch -m`, `push -u`, `config`) may fail or warn the same way in desktop sessions.
- Third time, a correction: the agent again reported "nothing left behind" without checking. `git config --local --get-regexp '^branch\.'` afterwards showed `branch.docs/lua-api-reference.vscode-merge-base origin/main`, a setting VS Code adds to branches it sees, so the section stayed in the config after the branch was gone. Harmless, but stale; the user removes it with `git config --local --remove-section branch.<name>`, since the sandbox can't write the file. Any branch with an upstream or VS Code setting leaves a section this way. After `git branch -D` in a desktop session, check that command's output before saying nothing was left behind, and give the user the removal command if a section is there.
- Fourth time: `git switch -c modulation/keyframes origin/main` failed with "could not lock config file .git/config" and "unable to write upstream branch configuration", and stayed on the old branch. The agent concluded from `git branch --show-current` that no branch was made, but it had been, at `origin/main`, without an upstream; only the switch was skipped, so a retry said "already exists". Branching from a remote-tracking ref sets an upstream, which writes the config. `git switch --no-track -c <branch> origin/main` writes no config. After a refused config write, check with `git branch --list <name>` what was done, not only the current branch.
- Status: resolved → WORKFLOW note under "Branches and merging" (desktop sessions: `--no-track` branching, check what a refused config write did, leftover sections after `branch -D`), approved by the user 2026-11-13.

### environment: auto mode refused installing a system package
- Count: 1
- Seen: 2026-11-13 (`timeline/key-rows`)
- What happened: to check the strip's key rows by eye under Xvfb, the agent ran one command that set up a test project, ran `apt-get install -y xdotool` (as the xdotool entry above suggests) and built the app. The auto-mode classifier refused the whole command ("Undermining Oversight"), so none of it ran. Installing system packages in a cloud session needs the user's approval, or the package in the environment's setup script. Without xdotool, the check used a temporary, uncommitted code change to show the state that needed a click. Keep installs out of compound commands, so a refusal doesn't take the rest with it.
- Status: resolved → `xdotool` added to the "mvs" environment's setup script by the user (2026-11-13).

### workflow: a new layer type missed a path gated on another type
- Count: 2
- Seen: 2026-11-29 (`filters/user-shader-files`), reported by the user, twice
- What happened: shader layers (and, since `filters/core`, built-in filters) reuse the script param plumbing, but the inspector's modulation reading came from `script_reading`, which returned `None` for any layer that isn't `Content::Script`. The match compiled, so nothing flagged it, and the Xvfb check never opened a modulation editor on a filter or shader param. The "now" row showed no value. Fixed with `declared_reading`, which takes any layer's declarations.
- Second time: the inspector's reset for a declared param checked for a stored value with `Content::Script(s) => …, Content::Filter(f) => …, _ => false`, so a shader layer's reset was never enabled. The `_` arm hid it from the compiler. Fixed with `Content::declared_params`, which every such check now uses.
- Cause (asked by the user, 2026-11-29): not the guards themselves. When filters became the second layer type with declared params, the script code was copied per site (a branch in each `match`, a second parser, a second inspector widget) instead of generalized, and the filter spec restated the script decisions instead of referring to them, dropping `step`. Each new declarer then needs every copy updated by hand. The user: parallel copies are a common cause of missed bugs; copy only on purpose.
- Status: resolved → the refactor (`features/declared-params.md`, branch `filters/declared-params`, 2026-11-29), and the CLAUDE.md rule, approved by the user (2026-11-29): "When a feature takes on an existing feature's behavior, generalize that feature's code and point the spec at its decisions; don't add a parallel copy or restate them." (This replaces an earlier proposal to ban `_` arms on `Content`, which only guarded a symptom.)

### workflow: read one command's output as another's
- Count: 2
- Seen: 2026-11-10 (`ui/inspector-core`)
- What happened: `git commit … && git push … | tail -6` printed "xtask: only markdown changed, skipping", and the agent took it for the pre-push hook skipping Tier 1 on a branch with code changes. It came from the docs commit's pre-commit hook (only `.md` staged); `tail` had cut off the pre-push's own output. Reading `branch_changes` in `xtask` and the hook scripts showed it. Run commits and pushes as separate commands, and don't `tail` a hook's output. (The container's `origin/main` was also stale until `git fetch origin main`. That was harmless here: a stale base only adds files to the diff.)
- Second time: 2026-11-30 (`build/release-prep-2`): the same chain, `git commit … && git push 2>&1 | tail -1`, and the same misreading. The agent then ran Tier 1 by hand (it passed), a needless second run.
- Status: resolved → xtask's skip messages name their tier and hook ("xtask: Tier 0 (pre-commit): only markdown staged, skipping", "xtask: Tier 1 (pre-push): only markdown changed on the branch, skipping"), approved by the user 2026-11-30.
