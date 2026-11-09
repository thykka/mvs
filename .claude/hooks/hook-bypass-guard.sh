#!/usr/bin/env bash
# PreToolUse (Bash): block attempts to skip the git hooks that run the test tiers.
# Only text that looks like a git invocation is inspected (up to the next
# quote, pipe, semicolon or ampersand), so commands that merely mention these
# flags, such as a docs edit, are not blocked.
input=$(cat)
seg='[^"|;&]*'
if printf '%s' "$input" | grep -qE -- "git${seg}--no-verify|git commit${seg} -n( |\\\\\"|$)|git${seg}core\.hooksPath"; then
  echo "Blocked: git hooks are guardrails (docs/dev/GUARDRAILS.md). Fix the failing check instead of bypassing it; ask the user if you think a bypass is warranted." >&2
  exit 2
fi
exit 0
