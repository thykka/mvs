//! Project automation. All check logic lives here so it runs the same way
//! locally, in git hooks and in any CI. See docs/dev/WORKFLOW.md.

// Tooling measures real elapsed time for test budgets (guardrail #11).
#![allow(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// Guardrail #17: the only files allowed to contain `#[allow(unsafe_code)]`,
/// relative to the workspace root, with `/` separators. Each entry needs a
/// `// SAFETY:` comment at its unsafe code.
const UNSAFE_ALLOWLIST: &[&str] = &[
    // Pixel mode's buffer and the `ffi`-enabled Lua state
    // (features/script-drawing.md → Pixel mode).
    "crates/mvs-script/src/pixel_buffer.rs",
];

/// Guardrail #11: test execution time budgets. Compilation is excluded.
const TIER0_TEST_BUDGET: Duration = Duration::from_secs(30);
const TIER1_TEST_BUDGET: Duration = Duration::from_secs(120);

type Result<T = ()> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("check") if docs_only_skip(&args, Changes::Staged) => Ok(()),
        Some("check") => check(),
        Some("ci") if docs_only_skip(&args, Changes::Branch) => Ok(()),
        Some("ci") => ci(),
        Some("dist") => dist(args.get(1).map(String::as_str)),
        Some("notices") => notices(),
        Some("licenses") => licenses(),
        Some("install-hooks") => install_hooks(),
        _ => {
            eprintln!(
                "usage: cargo xtask <command>\n\n\
                 check          Tier 0: fmt, clippy, unit tests (pre-commit)\n\
                 ci             Tier 1: integration and determinism tests (pre-push, CI)\n\
                 dist [TARGET]  release build of the app into dist/ (mvs.app on macOS;\n\
                                TARGET universal-apple-darwin builds for both Mac CPUs)\n\
                 notices        regenerate THIRD-PARTY-LICENSES.txt (needs cargo-about)\n\
                 licenses       check dependency licenses and the notices (needs cargo-deny, cargo-about)\n\
                 install-hooks  point git at .githooks/\n\n\
                 check and ci take --skip-if-docs-only (the hooks pass it)"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("\nxtask: FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}

fn check() -> Result {
    check_unsafe_contained()?;
    check_hook_guard()?;
    step("fmt", &["fmt", "--all", "--check"])?;
    step(
        "clippy",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--quiet",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    step(
        "build unit tests",
        &["test", "--workspace", "--lib", "--no-run", "--quiet"],
    )?;
    timed_step(
        "unit tests",
        &["test", "--workspace", "--lib", "--quiet"],
        TIER0_TEST_BUDGET,
    )?;
    report_todos();
    Ok(())
}

fn ci() -> Result {
    step(
        "build integration tests",
        &["test", "--workspace", "--tests", "--no-run", "--quiet"],
    )?;
    timed_step(
        "integration tests",
        &["test", "--workspace", "--test", "*", "--quiet"],
        TIER1_TEST_BUDGET,
    )?;
    warn_if_status_stale();
    Ok(())
}

/// Not a Rust target: `dist` builds both macOS targets and joins them into
/// one universal binary with `lipo`.
const UNIVERSAL: &str = "universal-apple-darwin";
const MAC_TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

/// A release build into `dist/`: `mvs.exe` or `mvs`, or on macOS an
/// `mvs.app` bundle, with `LICENSE` and the notices next to it.
fn dist(target: Option<&str>) -> Result {
    let windows = target.map_or(cfg!(windows), |t| t.contains("windows"));
    let mac = target.map_or(cfg!(target_os = "macos"), |t| t.contains("apple-darwin"));
    let exe_name = if windows { "mvs.exe" } else { "mvs" };
    let exe = if target == Some(UNIVERSAL) {
        let mut slices = Vec::new();
        for t in MAC_TARGETS {
            slices.push(release_build(Some(t), exe_name)?);
        }
        let out = root().join("target").join(UNIVERSAL).join("release");
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let joined = out.join(exe_name);
        let mut args = vec![
            "-create".into(),
            "-output".into(),
            joined.clone().into_os_string(),
        ];
        args.extend(slices.into_iter().map(PathBuf::into_os_string));
        run_tool("lipo", &args)?;
        joined
    } else {
        release_build(target, exe_name)?
    };
    let out_dir = root().join("dist");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let built = if mac {
        bundle_app(&exe, &out_dir)?;
        "mvs.app"
    } else {
        std::fs::copy(&exe, out_dir.join(exe_name))
            .map_err(|e| format!("copy {}: {e}", exe.display()))?;
        exe_name
    };
    // The license and notices ship next to the app.
    for file in ["LICENSE", NOTICES] {
        let from = root().join(file);
        std::fs::copy(&from, out_dir.join(file))
            .map_err(|e| format!("copy {}: {e}", from.display()))?;
    }
    println!("xtask: built dist/{built}");
    Ok(())
}

/// Builds the app for `target` (the host's when `None`) and returns the
/// executable's path.
fn release_build(target: Option<&str>, exe_name: &str) -> Result<PathBuf> {
    let mut args = vec!["build", "--release", "-p", "mvs-app"];
    let mut exe = root().join("target");
    if let Some(t) = target {
        args.extend(["--target", t]);
        exe.push(t);
    }
    let name = format!(
        "release build{}",
        target.map_or(String::new(), |t| format!(" {t}"))
    );
    step(&name, &args)?;
    exe.push("release");
    exe.push(exe_name);
    Ok(exe)
}

/// `out_dir/mvs.app`: the executable, an `Info.plist`, and on macOS an
/// ad-hoc signature over the bundle (Apple Silicon runs only signed code;
/// this isn't a Developer ID signature, so Gatekeeper still asks).
fn bundle_app(exe: &Path, out_dir: &Path) -> Result {
    let app = out_dir.join("mvs.app");
    if app.exists() {
        std::fs::remove_dir_all(&app).map_err(|e| format!("remove {}: {e}", app.display()))?;
    }
    let contents = app.join("Contents");
    let bin_dir = contents.join("MacOS");
    std::fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    std::fs::copy(exe, bin_dir.join("mvs")).map_err(|e| format!("copy {}: {e}", exe.display()))?;
    std::fs::write(
        contents.join("Info.plist"),
        info_plist(env!("CARGO_PKG_VERSION")),
    )
    .map_err(|e| e.to_string())?;
    if cfg!(target_os = "macos") {
        run_tool(
            "codesign",
            &[
                "--force".into(),
                "--sign".into(),
                "-".into(),
                app.into_os_string(),
            ],
        )?;
    }
    Ok(())
}

fn info_plist(version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>mvs</string>
	<key>CFBundleExecutable</key>
	<string>mvs</string>
	<key>CFBundleIdentifier</key>
	<string>io.github.thykka.mvs</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>mvs</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>CFBundleVersion</key>
	<string>{version}</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.video</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
"#
    )
}

/// Runs a non-cargo tool, failing on a non-zero exit.
fn run_tool(program: &str, args: &[std::ffi::OsString]) -> Result {
    println!("xtask: {program}");
    let ok = Command::new(program)
        .args(args)
        .current_dir(root())
        .status()
        .map_err(|e| format!("{program}: {e}"))?
        .success();
    if ok {
        Ok(())
    } else {
        Err(format!("{program} failed"))
    }
}

/// The third-party notices, generated by `cargo xtask notices` and committed.
const NOTICES: &str = "THIRD-PARTY-LICENSES.txt";

/// Regenerates the third-party notices from `about.toml` and `about.hbs`.
/// Run after dependencies change.
fn notices() -> Result {
    generate_notices(NOTICES)?;
    println!("xtask: wrote {NOTICES}");
    Ok(())
}

fn generate_notices(out: &str) -> Result {
    step(
        "cargo about",
        &["about", "generate", "about.hbs", "--output-file", out],
    )
    .map_err(|e| format!("{e} (install with `cargo install --locked cargo-about --features cli`)"))
}

/// Dependency licenses: `cargo deny` against `deny.toml`, and the committed
/// notices matching a fresh `cargo xtask notices`. Runs in CI, not the hooks,
/// since both tools are installed separately.
fn licenses() -> Result {
    step(
        "cargo deny",
        &["deny", "check", "licenses", "bans", "sources"],
    )
    .map_err(|e| format!("{e} (install with `cargo install --locked cargo-deny`)"))?;
    let fresh = root().join("target").join("xtask").join(NOTICES);
    std::fs::create_dir_all(fresh.parent().expect("has a parent")).map_err(|e| e.to_string())?;
    generate_notices(fresh.to_str().ok_or("non-UTF-8 target path")?)?;
    // Some license texts have CRLF endings, which git may normalize.
    let read = |path: &Path| {
        std::fs::read_to_string(path)
            .map(|s| s.replace("\r\n", "\n"))
            .map_err(|e| format!("read {}: {e}", path.display()))
    };
    if read(&fresh)? != read(&root().join(NOTICES))? {
        return Err(format!(
            "{NOTICES} is out of date: run `cargo xtask notices` and commit it"
        ));
    }
    println!("xtask: {NOTICES} is up to date");
    Ok(())
}

fn install_hooks() -> Result {
    let ok = Command::new("git")
        .args(["config", "core.hooksPath", ".githooks"])
        .current_dir(root())
        .status()
        .map_err(|e| e.to_string())?
        .success();
    if !ok {
        return Err("git config failed".into());
    }
    println!("xtask: git hooks installed (core.hooksPath = .githooks)");
    Ok(())
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace root")
        .to_path_buf()
}

fn cargo(args: &[&str]) -> Command {
    let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cmd.args(args).current_dir(root());
    cmd
}

fn step(name: &str, args: &[&str]) -> Result {
    timed_step(name, args, Duration::MAX)
}

/// Runs a cargo step with its output captured to a log file, which is printed
/// only if the step fails. This keeps hook output short (token-friendly).
/// The step is stopped if it exceeds `budget`. Exceeding the budget means the
/// suite must be slimmed down, not the budget raised (see WORKFLOW.md).
fn timed_step(name: &str, args: &[&str], budget: Duration) -> Result {
    if budget == Duration::MAX {
        println!("xtask: {name}");
    } else {
        println!("xtask: {name} (budget {}s)", budget.as_secs());
    }
    let log_dir = root().join("target").join("xtask");
    std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
    let log_path = log_dir.join(format!("{}.log", name.replace(' ', "-")));
    let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;
    let fail = |msg: String| -> Result {
        if let Ok(text) = std::fs::read_to_string(&log_path) {
            eprintln!("{text}");
        }
        Err(msg)
    };
    let start = Instant::now();
    let mut child = cargo(args)
        .stdout(log)
        .stderr(log_err)
        .spawn()
        .map_err(|e| e.to_string())?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let took = start.elapsed();
            if budget != Duration::MAX {
                println!("xtask: {name} took {:.1}s", took.as_secs_f64());
            }
            if !status.success() {
                return fail(format!("{name} failed"));
            }
            if took > budget {
                return Err(format!("{name} exceeded its {}s budget", budget.as_secs()));
            }
            return Ok(());
        }
        if start.elapsed() > budget {
            let _ = child.kill();
            return fail(format!(
                "{name} exceeded its {}s budget and was stopped",
                budget.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Guardrail #13: the hook-bypass guard's self-test. Skipped on Windows,
/// where `bash` on PATH may be WSL's rather than Git's; CI runs it on Linux.
fn check_hook_guard() -> Result {
    if cfg!(windows) {
        println!("xtask: hook-bypass guard (skipped on Windows; CI runs it)");
        return Ok(());
    }
    println!("xtask: hook-bypass guard");
    let out = Command::new("bash")
        .arg(".claude/hooks/hook-bypass-guard.test.sh")
        .current_dir(root())
        .output()
        .map_err(|e| format!("couldn't run bash for the hook-bypass guard test: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    print!("{}", String::from_utf8_lossy(&out.stdout));
    eprint!("{}", String::from_utf8_lossy(&out.stderr));
    Err("the hook-bypass guard test failed".into())
}

/// Guardrail #17: `unsafe_code` is denied workspace-wide (#14), and may be
/// re-allowed only in allowlisted files. Fails on any non-comment mention of
/// `unsafe_code` in crate sources, crate manifests or `.cargo/config.toml`
/// outside the allowlist, on crates that opt out of the workspace lints, and on
/// stale allowlist entries.
fn check_unsafe_contained() -> Result {
    println!("xtask: contained unsafe");
    let root = root();
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let rel = |path: &Path| {
        path.strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut errors = Vec::new();

    if !read(&root.join("Cargo.toml")).contains("unsafe_code = \"deny\"") {
        errors.push("Cargo.toml: workspace lints must keep `unsafe_code = \"deny\"`".into());
    }
    let mut files = vec![root.join(".cargo").join("config.toml")];
    let mut stack = vec![root.join("crates")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            } else if path.file_name().is_some_and(|n| n == "Cargo.toml") {
                let text = read(&path);
                let opted_in = text
                    .split_once("[lints]")
                    .is_some_and(|(_, rest)| rest.trim_start().starts_with("workspace = true"));
                if !opted_in {
                    errors.push(format!(
                        "{}: needs `[lints]` with `workspace = true`",
                        rel(&path)
                    ));
                }
                files.push(path);
            }
        }
    }
    files.sort();
    for path in &files {
        let name = rel(path);
        if UNSAFE_ALLOWLIST.contains(&name.as_str()) {
            continue;
        }
        for (i, line) in read(path).lines().enumerate() {
            let code = line.trim_start();
            let comment = code.starts_with("//")
                || code.starts_with('#') && !code.starts_with("#[") && !code.starts_with("#!");
            if line.contains("unsafe_code") && !comment {
                errors.push(format!(
                    "{name}:{}: `unsafe_code` outside the allowlist",
                    i + 1
                ));
            }
        }
    }
    for entry in UNSAFE_ALLOWLIST {
        if !root.join(entry).is_file() {
            errors.push(format!("allowlist entry {entry} doesn't exist"));
        }
    }
    if errors.is_empty() {
        return Ok(());
    }
    for e in &errors {
        eprintln!("  {e}");
    }
    Err("unsafe code outside the allowlist in xtask/src/main.rs (guardrail #17)".into())
}

/// Counts `TODO(scope):` markers and lists malformed `TODO`s. Never fails.
fn report_todos() {
    let mut scoped = 0;
    let mut malformed = Vec::new();
    let mut stack = vec![root().join("crates")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs" || e == "lua") {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for (i, line) in text.lines().enumerate() {
                    for (pos, _) in line.match_indices("TODO") {
                        if line[pos + 4..].starts_with('(') {
                            scoped += 1;
                        } else {
                            malformed.push(format!("{}:{}", path.display(), i + 1));
                        }
                    }
                }
            }
        }
    }
    println!("xtask: {scoped} TODO(scope) markers");
    for m in malformed {
        println!("xtask: warning: TODO without (scope) at {m}");
    }
}

/// Runs git in the workspace root and returns its trimmed stdout, or `None`
/// if git couldn't run or failed.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Which set of changed files `docs_only_skip` looks at.
#[derive(Clone, Copy)]
enum Changes {
    /// Files staged for the commit being made (pre-commit).
    Staged,
    /// Files changed on this branch since it left `main` (pre-push).
    Branch,
}

/// Files changed on this branch since its merge-base with `main`, or `None`
/// if there's no merge-base or HEAD is at it.
fn branch_changes() -> Option<String> {
    let base = git(&["merge-base", "HEAD", "origin/main"])
        .or_else(|| git(&["merge-base", "HEAD", "main"]))?;
    let head = git(&["rev-parse", "HEAD"])?;
    if base == head {
        return None;
    }
    git(&["diff", "--name-only", &base, "HEAD"])
}

/// With `--skip-if-docs-only`, returns true (and says so) when every changed
/// file is markdown, since no check reads markdown. Without the flag, or when
/// the changes are unknown or empty, returns false so the tier runs.
fn docs_only_skip(args: &[String], changes: Changes) -> bool {
    if !args.iter().any(|a| a == "--skip-if-docs-only") {
        return false;
    }
    let changed = match changes {
        Changes::Staged => git(&["diff", "--cached", "--name-only"]),
        Changes::Branch => branch_changes(),
    };
    let Some(changed) = changed else {
        return false;
    };
    let mut files = changed.lines().filter(|f| !f.is_empty()).peekable();
    if files.peek().is_none() || !files.all(|f| f.ends_with(".md")) {
        return false;
    }
    // Names its tier and hook, so a commit's line isn't read as a push's
    // (LESSONS.md → "read one command's output as another's").
    let what = match changes {
        Changes::Staged => "Tier 0 (pre-commit): only markdown staged",
        Changes::Branch => "Tier 1 (pre-push): only markdown changed on the branch",
    };
    println!("xtask: {what}, skipping");
    true
}

/// Guardrail #12: warns when code changed on this branch but STATUS.md didn't.
fn warn_if_status_stale() {
    let Some(changed) = branch_changes() else {
        return;
    };
    let code_changed = changed
        .lines()
        .any(|f| f.starts_with("crates/") || f.starts_with("xtask/"));
    let status_changed = changed.lines().any(|f| f == "docs/STATUS.md");
    if code_changed && !status_changed {
        println!("xtask: warning: code changed on this branch but docs/STATUS.md did not");
    }
}
