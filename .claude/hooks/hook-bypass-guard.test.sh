#!/usr/bin/env bash
# Self-test of the hook-bypass guard (guardrail #13), run by `cargo xtask check`.
# Each case is `block` or `allow`, a tab, and the Bash command as it appears
# inside the hook's JSON (so `\n` is a newline and `\"` a quote).
guard="$(dirname "$0")/hook-bypass-guard.sh"
fail=0
total=0
while IFS=$'\t' read -r want cmd; do
  [ -z "$want" ] && continue
  case "$want" in \#*) continue ;; esac
  total=$((total + 1))
  printf '{"tool_name":"Bash","tool_input":{"command":"%s","description":"x"}}' "$cmd" \
    | bash "$guard" 2>/dev/null
  code=$?
  if [ "$want" = block ] && [ "$code" -ne 2 ]; then
    echo "not blocked (exit $code): $cmd"; fail=1
  elif [ "$want" = allow ] && [ "$code" -ne 0 ]; then
    echo "blocked (exit $code): $cmd"; fail=1
  fi
done <<'CASES'
# Skipping the hooks.
block	git commit --no-verify -m wip
block	git push --no-verify origin main
block	git commit -n -m wip
block	git commit -anm wip
block	cd repo && git commit -qn -m \"x\"
block	git -C /repo commit --no-verify
block	FOO=1 git merge --no-verify topic
block	git -c core.hooksPath=/dev/null commit -m x
block	git -ccore.hooksPath=/dev/null commit -m x
block	git -c CORE.HOOKSPATH=x push
block	git config core.hooksPath /dev/null
block	git config --global core.hooksPath x
block	git config --unset core.hooksPath
block	git config set core.hooksPath x
block	git config unset core.hooksPath
block	ls; git commit --no-verify
block	echo a | git commit --no-verify -F -
block	(cd x && git push --no-verify)
block	echo $(git commit --no-verify)
block	bash -c \"git commit --no-verify\"
block	sh -lc 'git push --no-verify'
block	eval git commit --no-verify
block	git commit \\\n  --no-verify -m x
block	bash <<EOF\ngit commit --no-verify\nEOF
block	/usr/bin/git commit --no-verify
block	git.exe push --no-verify
# Mentions that skip nothing.
allow	git commit -m \"docs: never use --no-verify\"
allow	git commit -m \"git -c core.hooksPath=x is blocked\"
allow	git commit -mnote
allow	git commit -m -n
allow	git log --grep=no-verify
allow	grep -rn -- --no-verify docs
allow	echo git commit --no-verify
allow	cat > notes.md <<'EOF'\ngit commit --no-verify\ngit config core.hooksPath x\nEOF\ngit add notes.md && git commit -m notes
allow	python3 - <<'EOF'\ns = 'git config core.hooksPath'\nEOF\ngit commit -q -m x
allow	git config core.hooksPath
allow	git config --get core.hooksPath
allow	git config --local --get core.hooksPath
allow	git config get core.hooksPath
allow	git rev-parse --git-path hooks
allow	git config user.name x
allow	git push -u origin ui/x 2>&1 | tail -3
allow	git commit -m \"${MSG}\" && git push
allow	git status --short
allow	cargo xtask install-hooks
allow	ls -n
CASES
if [ "$fail" -ne 0 ]; then
  echo "hook-bypass guard: failing cases above"
  exit 1
fi
echo "hook-bypass guard: $total cases pass"
