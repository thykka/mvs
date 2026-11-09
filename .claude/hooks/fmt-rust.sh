#!/usr/bin/env bash
# PostToolUse (Edit|Write): format the workspace after a Rust file is edited.
if grep -qE '"file_path" *: *"[^"]*\.rs"'; then
  cargo fmt --all >/dev/null 2>&1 || true
fi
exit 0
