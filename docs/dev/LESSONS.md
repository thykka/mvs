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

### workflow: retried an action the environment forbids
- Count: 2
- Seen: 2026-11-09 (merging `docs/bootstrap`: 3 attempts), 2026-11-09 (merging `guardrails/skeleton`: 1 attempt)
- What happened: WORKFLOW.md said to delete the branch after merging, and the agent kept trying to delete remote branches, which the cloud session's git proxy always refuses (403). The repeat wasn't logged here until the user pointed it out: the agent treated each failure as an environment quirk, not as a mistake.
- Status: proposed. WORKFLOW.md's merge flow is fixed (delete the local branch only; the user deletes the remote one). A proposed CLAUDE.md rule, waiting for approval: "A failure caused by the environment or a doc instruction counts as a mistake for LESSONS.md. Log it on the first occurrence, before retrying."
