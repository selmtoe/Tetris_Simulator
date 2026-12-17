# Adversarial review round 3: WAIT-THEORY.md v3

Rounds 1 and 2 are in neon1.clean.md and neon2.clean.md; v1/v2 are WAIT-THEORY-v1.md / WAIT-THEORY-v2.md. v3 is
WAIT-THEORY.md (its last section maps findings to fixes). Code is in CODE.md. Read only these files with your
file-reading tool; do not run shell commands (they are refused).

v3 separates "strict" (proved from match_run) from "design decisions" (explicit approximations, each with a test that
measures the loss). Judge it on that basis: a design decision is acceptable if it is stated, consistent and measured.
1. For each round-2 finding (both parts): fixed, or what is still wrong.
2. New holes in v3. Especially: Theorem 1 (table b1-b6) and its proof; Theorem 2 and states A/B/C; the action set
   L(p) / W(p, deadline) and what it gives up; 6.1 (children for L and W at the same depth); 6.2 value and the
   equal-candidate-count argument; 6.3 safety (is L* always safe? can the rule be gamed?); 7 execution; tests.
3. At the end, a verdict: is there anything left that is fatal (wrong, contradictory or not implementable as
   written)? List only those as "残る致命的な問題".
Same format: numbered list, claim, why wrong (code reference), severity (fatal/important/minor), fix. Japanese.
