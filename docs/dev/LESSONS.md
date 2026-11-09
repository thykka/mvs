# Lessons

A log of mistakes made during development, so that recurring ones can be prevented.

## The loop

1. When a mistake happens (one the agent notices itself, or one the user points out), log it here. If an entry in the same category already exists, increment its count.
2. When a category's count reaches **2**, the agent proposes a fix to the user. If the fix can be checked mechanically, propose a **guardrail** (see `GUARDRAILS.md`); otherwise propose a `CLAUDE.md` rule.
3. **`CLAUDE.md` is only changed after the user explicitly approves.**
4. Once the fix is in place, mark the entry `resolved →` with a link to the guardrail or rule.

## Entry format

```
### <category>: <short title>
- Count: N
- Seen: YYYY-MM-DD (<branch or context>), …
- What happened: …
- Status: open | proposed | resolved → <guardrail # / CLAUDE.md rule>
```

## Entries

### guardrails: pattern-matching guard was too broad
- Count: 1
- Seen: 2026-11-09 (`guardrails/skeleton`)
- What happened: the first version of the hook-bypass guard grepped the whole Bash command text, so it blocked a docs edit that only mentioned `--no-verify`. It was narrowed to inspect only git invocations.
- Status: open
