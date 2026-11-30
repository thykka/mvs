# Lessons

A log of mistakes made during development, so that recurring ones can be prevented.

## The loop

1. When a mistake happens (one the agent notices itself, or one the user points out), log it here. If an entry in the same category already exists, increment its count.
2. When a category's count reaches **2**, the agent proposes a fix to the user. If the fix can be checked mechanically, propose a **guardrail** (see `docs/dev/GUARDRAILS.md`); otherwise propose a `CLAUDE.md` rule.
3. **`CLAUDE.md` is only changed after the user explicitly approves.**
4. Once the fix is in place, mark the entry `resolved →` with a link to the guardrail or rule, move it to `LESSONS-archive.md`, and add a line for it under **Resolved** below.
5. A mistake matching a **Resolved** line means its fix didn't hold. Move the entry back from the archive to Entries, increment its count, set its status to `reopened`, and propose a stronger fix.

## Entry format

```
### <category>: <short title>
- Count: N
- Seen: YYYY-MM-DD (<branch or context>), …
- What happened: …
- Status: open | proposed | reopened | resolved → <guardrail # / CLAUDE.md rule>
```

## Entries

### guardrails: byte-exact test broke on Windows line endings
- Count: 1
- Seen: 2026-11-09 (`project/project-model`, reported by the user)
- What happened: `current_fixture_is_canonical` compared the committed fixture byte for byte with `to_json`. It passed on Linux, but Git for Windows' `core.autocrlf` checked the fixture out with CRLF, so the test failed there. CI only runs on Linux, so it couldn't catch this. Fixed with `.gitattributes` (`* text=auto eol=lf`) and a test message that names the cause.
- Status: open

### workflow: guessed a doc path instead of checking the docs map
- Count: 1
- Seen: 2026-11-09 (`audio/analysis`, pointed out by the user)
- What happened: `STATUS.md` says "see `GUARDRAILS.md`" with no folder, and the agent read `docs/GUARDRAILS.md`, which doesn't exist (it's `docs/dev/GUARDRAILS.md`). It recovered with `find` but didn't log the miss. The docs map in `DESIGN.md` has the real paths; check it before opening a doc. Bare doc names in `STATUS.md` and `LESSONS.md` now carry their folder.
- Status: open

### environment: the cloud box can't open the app window as set up
- Count: 1
- Seen: 2026-11-10 (`ui/app-shell`)
- What happened: to smoke-test the app shell, the agent ran `target/debug/mvs` under Xvfb. It panicked at startup with "Library libxkbcommon-x11.so could not be loaded"; the environment's setup script doesn't install it. `apt-get install -y libxkbcommon-x11-0` fixed it for the session, after which Xvfb plus `import -window root` gave a screenshot (lavapipe Vulkan, no audio device). - Status: resolved → `libxkbcommon-x11-0` added to the "mvs" environment's setup script (2026-11-10). Xvfb is already in the image.

### environment: xdotool keys didn't reach the app under Xvfb
- Count: 2
- Seen: 2026-11-10 (`ui/inspector-core`), 2026-11-29 (`ui/filter-layers`)
- What happened: checking undo by eye, the agent clicked the canvas and sent `xdotool key ctrl+z`, and nothing happened, though mouse clicks and drags worked. Xvfb runs without a window manager, so a click doesn't give the window keyboard focus. `xdotool windowfocus $(xdotool search --name mvs | head -1)` before the keys fixed it. `xdotool` is in the environment's setup script since 2026-11-13.
- Second time: a Shift-drag (`xdotool keydown shift`, then a mouse drag) moved one row instead of the chain, as the Shift never arrived. With `windowfocus` first it worked.
- Status: proposed (2026-11-29): fold the focus into the Xvfb helper script proposed below ("the app started before Xvfb was listening"), so it focuses the window once the app is up.

### workflow: read one command's output as another's
- Count: 2
- Seen: 2026-11-10 (`ui/inspector-core`)
- What happened: `git commit … && git push … | tail -6` printed "xtask: only markdown changed, skipping", and the agent took it for the pre-push hook skipping Tier 1 on a branch with code changes. It came from the docs commit's pre-commit hook (only `.md` staged); `tail` had cut off the pre-push's own output. Reading `branch_changes` in `xtask` and the hook scripts showed it. Run commits and pushes as separate commands, and don't `tail` a hook's output. (The container's `origin/main` was also stale until `git fetch origin main`. That was harmless here: a stale base only adds files to the diff.)
- Second time: 2026-11-30 (`build/release-prep-2`): the same chain, `git commit … && git push 2>&1 | tail -1`, and the same misreading. The agent then ran Tier 1 by hand (it passed), a needless second run.
- Status: proposed (2026-11-30): the skip message names its tier, e.g. "xtask: Tier 0 (pre-commit): only markdown staged, skipping" and "xtask: Tier 1 (pre-push): only markdown changed on the branch, skipping", so the line can't be mistaken for the other hook's.

### environment: long-running session's container predates the setup script
- Count: 1
- Seen: 2026-11-10 (rewriting commit authors on `main`)
- What happened: the pre-push hook's Tier 1 build failed in `alsa-sys` (no ALSA headers). The "mvs" setup script already installs `libasound2-dev`, but this session's container was built before that line was added, and setup scripts don't rerun in a running container. Installing the script's packages by hand (`libasound2-dev libxkbcommon-x11-0`) fixed it. Before blaming the code for a build failure in a long-running session, compare the container with the current setup script (`get_environment`).
- Status: open

### tooling: added an ffmpeg option without checking its side effects
- Count: 1
- Seen: 2026-11-10 (`export/offline-render`)
- What happened: the agent added `-frames:v N` to the export command to pin the video length, which the spec's command didn't have. In a real export the copied MP3 lost its last packet, so it wasn't bit-identical. The agent first blamed `-t` without checking; removing it changed nothing. A plain remux and an A/B run with a generated video source then showed that `-frames:v` ends the whole output once the video count is reached. Fix: no `-frames:v` (stdin already carries exactly N frames), and no `-t` for a copied stream. Lesson: check each ffmpeg option you add with ffprobe on a real file, and test one variable at a time before naming a cause.
- Status: open

### testing: edge-case test used a value on the grid
- Count: 1
- Seen: 2026-11-10 (`timeline/timeline-strip`, reported by the user)
- What happened: `drag_edge` turns an out edge at the project end into `null`, and its test passed with an end of 10.0 s, which is on the frame grid. In real projects the end (head + audio + tail) is rarely on a frame, so the strip's snapping to the nearest frame always landed just before the end and out never became `null`. The test checked the function, not the snap-then-drag path the strip runs. Fixed with `snap_edge` and a test with a 10.01 s end. When a rule depends on a boundary, test it with a value off the grid.
- Status: open

### guardrails: code tripped the determinism lint
- Count: 2
- Seen: 2026-11-10 (`audio/device-recovery`), 2026-11-11 (`script/text`)
- What happened: the audio device's retry timer used `Instant::now()` in `mvs-audio`, and the pre-commit clippy refused it (guardrail #3, `clippy.toml`). Wall-clock time is fine outside render and export, but it needs an explicit, commented `#[allow(clippy::disallowed_methods)]` on the smallest item. Check `clippy.toml`'s bans before reaching for time or hashing.
- Second time: the script text glyph atlas (`mvs-render/src/glyphs.rs`) keyed its entries in a `HashMap`, and clippy refused it (`disallowed-types`: random iteration order). A `BTreeMap` with `Ord` keys fixed it; the clippy run caught it before the commit. Both times the lint did its job, but the ban list wasn't known up front.
- Status: open; a rule was proposed and declined for now (2026-11-11): "Determinism bans (`clippy.toml`): no `HashMap`/`HashSet` and no wall-clock reads; use `BTreeMap`/`BTreeSet`, and an allowed, commented exception for time outside render and export."

### environment: desktop sandbox hides the GPU from targeted GPU tests
- Count: 1
- Seen: 2026-11-13 (`modulation/keyframe-core`, macOS desktop session)
- What happened: a targeted `cargo test -p mvs-render --test pipeline …` run in the Bash sandbox panicked with "metal found no adapters", as the pre-push hook did in the entry above. Re-run with the sandbox disabled (the user's permission flow allowed it this time), the same test found the GPU. That confirms the cause the entry above left unconfirmed: the sandbox hides Metal from wgpu. In desktop sessions, run the GPU integration tests (`mvs-render`, `mvs-export`) outside the sandbox; the unit tests (`--lib`) don't need it.
- Status: open

### guardrails: docs-only push ran Tier 1 in a shallow clone
- Count: 1
- Seen: 2026-11-11 (`script/text-images-design`)
- What happened: pushing a branch whose only commit changed `.md` files ran the full Tier 1 (the pre-commit hook had skipped correctly). `xtask ci --skip-if-docs-only` finds the branch's changes with `git merge-base HEAD origin/main`, but `origin/main` was the container's stale 7867e9c (its reflog: the clone's `fetch --depth 50`), while the branch had been cut from a newer `main` (ecf8818). In the shallow clone the two shared no history, so `git merge-base` failed, `branch_changes` returned `None`, and the skip fell through to running the tier. Same root as the "stale local `main` in a shallow clone" entry, in a different place: the hook, not the merge flow.
- Status: open

### workflow: assumed a library default without checking it
- Count: 1
- Seen: 2026-11-12 (`script/pixel-mode`)
- What happened: the sandbox was written assuming LuaJIT compiles by default, and opened the `jit` library only to turn the compiler off in tests. But LuaJIT only turns its compiler on when that library is opened, so every script ran in the interpreter from the start, and the speed figures and the count-hook measurement in the docs were taken that way. It showed up when a pixel-mode loop ran 30–50× slower than expected. The fix opens `jit` and then removes it, and a test checks the compiler is on.
- Status: open

### workflow: restored files kept old timestamps, so cargo ran a stale build
- Count: 1
- Seen: 2026-11-12 (`script/pixel-mode`)
- What happened: to commit in scoped steps, the agent saved the finished files with `tar`, stashed, and extracted them back between commits. `tar` restores modification times, so `xtask/src/main.rs` (edited at 23:54) looked older than the xtask binary the previous commit's hook had built (00:09). Cargo judged the binary fresh and the hook ran the old guardrail #17 without the new allowlist entry, refusing the commit. Touching the extracted files fixed it. Restore files with `cp` (which sets a new time), or `touch` them after `tar xf`. The agent also ran `cargo xtask check` by hand while diagnosing, then the hook ran it again with no code change in between.
- Status: open

### workflow: local toolchain older than CI's
- Count: 1
- Seen: 2026-11-12 (`script/pixel-mode`, reported by the user)
- What happened: the cloud box had Rust 1.97 and CI installs the latest stable (1.99 via `dtolnay/rust-toolchain@stable`). Clippy 1.99's new `chunks_exact_to_as_chunks` lint failed CI on code the local hooks had passed. `rustup update stable` brought the box to 1.99.1. A `rust-toolchain.toml` pinning one version for local, cloud and CI would prevent it, at the cost of bumping it by hand.
- Status: open

### workflow: UI state changed a frame before the project it describes
- Count: 1
- Seen: 2026-11-13 (`timeline/editing-keys`)
- What happened: the strip's key drag set the selection to the keys' new frames in the same frame it sent the move, but the app applies the strip's actions after the strip draws. For that frame the selection named frames the keys weren't on yet, so selected keys drew amber, and a slow drag blinked. The Xvfb check took screenshots only after the drag settled, so it missed it; the user reported it. Fixed by taking up the new selection on the next frame. To catch this kind of bug, take screenshots in the middle of a gesture, right after each pointer step.
- Status: open

### environment: the app started before Xvfb was listening
- Count: 2
- Seen: 2026-11-13 (`ui/add-menu`), 2026-11-13 (`video/clip-layers`)
- What happened: to check the Add… menu by eye, the agent started Xvfb in the background and the app right after it in the same command. The app exited with `XOpenDisplayFailed`, and the screenshot was black. Started again once Xvfb was up, it worked.
- Second time: following this entry's advice, the agent waited with `until xdpyinfo -display :99 …`, but `xdpyinfo` isn't installed in the cloud image, so the loop never ended and the command hung until its timeout. `xdotool getdisplaygeometry` (with `DISPLAY=:99`) works as the readiness check, since xdotool is installed. Start the app with `setsid … < /dev/null &` so the command returns.
- Status: proposed (2026-11-13): a checked-in helper script that starts Xvfb, waits with xdotool, and launches the app detached.

### environment: git fetch refused with 503 by the session's git proxy
- Count: 1
- Seen: 2026-11-13 (`ui/add-menu`, merge)
- What happened: at merge time `git fetch origin main` failed twice in a row with "credential service temporarily unavailable; retry shortly" (HTTP 503 from the session's git proxy), while the MCP servers were reconnecting. The push to the feature branch a few minutes earlier had worked. The rebase that followed in the same command ran against the stale local `origin/main` and said "up to date", which proved nothing. Don't chain the rebase after a fetch with `&&` hidden behind `| tail`: the pipe hides the fetch's failure. Wait a minute and retry the fetch alone.
- Status: open

### workflow: performance diagnosed without knowing the build profile
- Count: 1
- Seen: 2026-11-13 (`video/clip-layers`)
- What happened: the user reported video playback at under 9 fps. The agent measured release builds only and shipped a proxy-priority change, which didn't help; then built a profiling window. The user had been running `cargo run` (the unoptimized dev profile), where a proxy frame took 102 ms to decode against 2 ms in release. Asking how the app was started, or timing the hot step in both profiles, would have found it at once. Fixed by optimizing dependencies in dev builds.
- 2026-11-29: dependency optimization in dev builds was removed again (it doubled cold builds and CI; the user tests the app with `cargo xtask dist`), so `cargo run` plays video slowly once more. The lesson stands: ask which build the user ran.
- Status: open

### environment: a WAV song didn't load
- Count: 1
- Seen: 2026-11-13 (`timeline/clip-editing`)
- What happened: for an Xvfb check, the agent made the test project's silent song a WAV file. The app said "no suitable format reader found": mvs reads MP3 and FLAC only (`features/audio.md`). Converted to FLAC, it loaded. Generate test songs as FLAC.
- Status: open

### workflow: UI built from a one-line decision, without a spec
- Count: 1
- Seen: 2026-11-28 (`ui/app-settings`)
- What happened: the user chose "a settings window" for the ffmpeg path, and the agent started implementing the window right away (its contents, layout and behavior chosen by the agent) without writing them into `project-model.md` first. Partway through, the user asked whether it had been specced, since they had an idea to take into account. Before building a new window or panel, write its spec and get the user's go-ahead.
- Status: open

### workflow: a spec named an identifier the target language reserves
- Count: 1
- Seen: 2026-11-29 (`filters/core`)
- What happened: the filter layers spec (written in the design session the same day) named the shader filter's entry point `fn filter(uv)`. WGSL reserves `filter` as a keyword, so the first GPU test failed with naga's "name `filter` is a reserved keyword" when the built-in shader compiled. Nobody had checked the name against WGSL's reserved-word list while designing. Fix: the entry point is `fn filter_pixel(uv)`, the spec is updated, and a unit test parses every built-in filter's shader with naga, so a reserved name fails without a GPU. Lesson: a name in a spec that becomes code in another language (WGSL, Lua) gets checked against that language's keywords before the spec is settled.
- Status: open

### workflow: called a deferred tool without loading its schema
- Count: 1
- Seen: 2026-11-30 (`ui/project-settings-spec`)
- What happened: to wait for a background push, the agent called Monitor directly. It's a deferred tool in cloud sessions, so the call was refused until its schema is loaded with ToolSearch. It was also unneeded: a background command notifies on completion, so ending the turn was enough.
- Status: open

### environment: gnu.org refused by the cloud session's network proxy
- Count: 1
- Seen: 2026-11-30 (`build/release-prep`)
- What happened: fetching the GPL text from `www.gnu.org` failed with "CONNECT tunnel failed, response 403" (the cloud environment's allowlist doesn't include it). `curl -s` hid the error at first, so `LICENSE` simply wasn't written. The same text came from SPDX's repository on `raw.githubusercontent.com`, which is allowed. Use `curl -sS` so a refusal shows, and look for a GitHub-hosted copy of a document first.
- Status: open

## Resolved

The full entries are in [`LESSONS-archive.md`](LESSONS-archive.md). Match a new mistake against these too (step 5).

- guardrails: pattern-matching guard was too broad → guardrail #13 (the guard parses git's own arguments)
- workflow: retried an action the environment forbids → WORKFLOW merge flow (no remote branch deletion), CLAUDE.md "When something fails"
- workflow: pre-commit checks the working tree, not the staged commit → CLAUDE.md rule on interdependent changes and refused commits
- workflow: `git branch -d` refused after merging → WORKFLOW merge flow (ancestor check, then `git branch -D`)
- guardrails: GPU tests crashed on CI's software driver → guardrail #18 (`Gpu::shared_for_tests`)
- workflow: treated a background sleep as elapsed time → CLAUDE.md rule on background commands and measured durations
- workflow: explained away contradicting evidence → CLAUDE.md rule on contradicting evidence
- workflow: logged an unverified cause in LESSONS.md → CLAUDE.md "When something fails" step 1
- workflow: shell edit skipped rustfmt, commit refused → rustfmt hook after Bash calls
- workflow: force-pushed a rebased feature branch → WORKFLOW rule "Never force-push a rebased branch"
- guardrails: local clippy older than CI's → guardrail #19 (`rust-toolchain.toml`)
- workflow: merged onto a stale local `main` in a shallow clone → WORKFLOW merge flow (rebase onto `origin/main`)
- tooling: a scripted text replacement silently matched nothing → CLAUDE.md rule on the Edit tool and failing scripts
- environment: local desktop sandbox blocks pushes to GitHub → `sandbox.excludedCommands` in the user's local settings
- environment: desktop sandbox refuses writes to `.git/config` → WORKFLOW note on desktop sessions
- environment: auto mode refused installing a system package → `xdotool` in the environment's setup script
- workflow: a new layer type missed a path gated on another type → the declared-params refactor and the CLAUDE.md rule on generalizing
