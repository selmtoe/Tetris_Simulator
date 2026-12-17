# Adversarial review round 4: WAIT-THEORY.md v4

Earlier rounds: neon1.clean.md, neon2.clean.md, neon3.clean.md (and WAIT-THEORY-v1..v3.md). v4 is WAIT-THEORY.md.
Code is in CODE.md. Read only these files with your file-reading tool; do not run shell commands.

v4 changes the architecture: waiting is an ordinary candidate valued directly by the net (no 2-ply value tree); the
tree is used only to prepare replies (real time) and the wake decision is an ordinary decision node. Theorems 1-2
decide which waiting candidates are needed. Judge strictly but on that basis: design decisions are acceptable if
stated, consistent and measured (appendix).
1. For each of round 3's eight "残る致命的な問題": fixed, or what is still wrong.
2. New holes in v4 (fatal / important / minor), with code references and fixes.
3. Verdict: list only what is still fatal (wrong, contradictory or not implementable as written) as
   "残る致命的な問題". If none, say so explicitly.
Japanese, numbered list.
