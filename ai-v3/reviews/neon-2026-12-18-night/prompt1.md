You are the LEAD for an overnight engineering run. Read reviews/neon-2026-12-18-night/LEAD.md first (roles, goal,
machine, fixed rules), then your earlier review reviews/neon-2026-12-18-loop/neon1.md, then whatever code/doc you need
in ai-v3/ (AZ-DESIGN.md, WAIT-THEORY.md, ROADMAP.md, train/, core/src/encode.rs, core/src/azdata.rs, bench/src/lib.rs,
bench/src/chooser.rs, bench/src/cands.rs, bench/src/waitcand.rs, bench/src/bin/actor.rs, abortfork.rs, modeplay.rs,
runs/*/RESULTS.md). Do NOT run shell commands or git; only read. Reply in Japanese for prose, English for briefs.

Decide tonight's plan (04:00-12:00). Output exactly these sections:
1. 方針: the architecture you choose (what the net predicts: V(s) and/or Q(s,a) and/or policy; inputs; model shape;
   where it enters play; how targets are made) and why, briefly. Be decisive.
2. Work packages, in dependency order. For each: id (P1, P2...), depends-on, parallel-safe with, and a COMPLETE
   self-contained English DeepSeek BRIEF (as a fenced block) — files to copy into the job folder (paths relative to
   ai-v3/), exact changes, tests that must pass, measurements, and what results.md must contain. Keep each package to
   one 20-90 minute job. Packages Claude should do itself (integration, GPU training runs, long CPU runs) mark as CLAUDE.
3. Acceptance gates between packages (concrete numbers/checks).
4. Data collection: the exact conditions under which you approve starting actor data collection tonight, the exact
   command-line/env settings, how many games, and what must be checked in the first 200 games before continuing.
5. What Claude must bring back to you for review, and when.
