#!/usr/bin/env bash
# PostToolUse: format the workspace after Rust files change.
# - Edit|Write: when the edited file is a .rs file.
# - Bash: when git sees a changed or new .rs file, since shell edits (sed,
#   heredocs, scripts) bypass the Edit|Write branch (LESSONS.md, "shell edit
#   skipped rustfmt").
input=$(cat)
if printf '%s' "$input" | grep -qE '"tool_name" *: *"Bash"'; then
  cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
  if { git diff --name-only HEAD; git ls-files --others --exclude-standard; } 2>/dev/null \
    | grep -q '\.rs$'; then
    cargo fmt --all >/dev/null 2>&1 || true
  fi
elif printf '%s' "$input" | grep -qE '"file_path" *: *"[^"]*\.rs"'; then
  cargo fmt --all >/dev/null 2>&1 || true
fi
exit 0
