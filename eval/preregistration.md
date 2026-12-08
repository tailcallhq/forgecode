# Preregistration: agent-doc ablation

Committed before any experiment run.

## Hypothesis
Rules that are mechanically enforced (inventory classes M/M-new) can be removed from the prose docs without hurting agent task outcomes.

## Variants (one branch each)
- `eval/docs-full`: current docs plus the fixes in this PR.
- `eval/docs-pruned`: prose for M/M-new claims removed; checks kept.
- `eval/docs-none`: AGENTS.md and docs/tool-guidelines.md removed.

## Protocol
Use the same fixed task set and the same model/settings for every variant. Each task runs N=5 times per variant. Graders are blinded to which variant produced a run; a separate sub-agent runs each variant.
Primary metric: task pass rate (tests pass AND `scripts/check-agent-rules.sh` exits 0).
Secondary metric: number of rule violations caught by the checks.

## Decision rule
- Adopt `docs-pruned` if its pass rate is >= `docs-full` minus 5 percentage points AND it has no more check violations than `docs-full`.
- Otherwise keep the full prose.
- If `docs-none` is within 5 pp of `docs-full`, flag the prose as low-value for follow-up.
Results that differ from these criteria are reported but do not change the decision.
