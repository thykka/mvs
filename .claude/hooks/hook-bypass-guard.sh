#!/usr/bin/env bash
# PreToolUse (Bash), guardrail #13: blocks git invocations that skip the git
# hooks running the test tiers. The parsing is in hook-bypass-guard.awk, and
# hook-bypass-guard.test.sh (run by `cargo xtask check`) holds its cases.
exec awk -f "$(dirname "$0")/hook-bypass-guard.awk"
