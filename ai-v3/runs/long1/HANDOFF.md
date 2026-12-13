# HANDOFF — long run "long1" (started 2026-12-12 ~04:00 JST, owner: Claude)

If you are NEON or DeepSeek (dsh) taking over: read this whole file first, then `runs/long1/STATUS.md` (latest state,
updated after every step), then `reviews/neon-2026-12-12-long/PLAN-ja.md` (the plan the user approved).

## Goal (the user's words, summarised)
Keep the win rate, cut the death rate of the REN AI (ai-v3 Switch bot, V3_PLAN stacker).
1. **Compromise** = abort the REN stack and hand the game to the normal attack AI immediately when losing becomes
   likely. Labels: fork the game at stacking moments, A = abort, B = continue, same redraw, both to game end.
2. **Do not start stacks that are likely to lose** (loss risk of starting, with abort available). Not starting =
   survives, so only the start branch is played.
3. (Not now) normal play that shapes terrain for strong starts.

## Rules (must follow)
- Reply to the user in Japanese. One heavy CPU job at a time (24 threads). Never run the 802-match test.
- Never touch PPT Lab data, `frozen/*.jsonl`, `tools/ppt-lab/*`, other people's uncommitted files.
- Commit source before building; freeze each exe as `run/<bin>-<sha12>.exe`; cargo needs `export PATH="$HOME/.cargo/bin:$PATH"`.
- Root-cause fixes only. No hand-written rule filters for start/abort decisions (learned models + threshold only).
- Ship to the simulator (selmtoe/Tetris_Simulator, `ds-v3wasm` + `simulator/workers/ren-ai*`) ONLY if the final gate
  passes (see PLAN-ja.md phase 4). Otherwise write the report and stop.
- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` (or your own model name).

## Tools built for this run
- `bench/src/bin/abortfork.rs` → `run/abortfork-<sha>.exe`:
  `abortfork <me> <opp> <seeds> <seed0> <K> <threads> <stride> <max_per_stack> <rows.csv> <games.csv>`
  K=0 → full-match bench only (games.csv: seed,side,result,sent_diff,mode_end,starts,aborts,max_ren,time_ms,div;
  death in stack/REN = result -1 and mode_end in {1,2}). Resumable (skips seeds already in games.csv).
  Env: V3_AF_CAP (90000), V3_AF_DIV=1 (40% of seeds start with V3_PRED_THR 0), V3_AF_CHECK=1 (fork==replay assert).
- Switch (bench/src/lib.rs): `abort_at`, `pred_thr`, `abort_feats()`, `V3_ABORT=<model.txt>` + `V3_ABORT_THR`
  (abort when 12*(pA-pB) >= thr). BranchInfo: `sdec`, `starts`, `aborts`.
- `train/abort_pred.py rows.csv ... [--save models/abort_XXX]` (never overwrite models: the script opens with "x").
- `runs/long1/env.sh`: the production environment (source it).

## Seed blocks (never reuse across purposes)
230000+ phase-0 bench | 2_000_000+ abort data R1 | 3_000_000+ start data | 4_000_000+ abort data R2 |
7_000_000+ val A (threshold sweeps) | 8_000_000+ val B (phase gates) | 9_000_000+ final gate (120k nodes) |
5_000_100+ paired start data S2 (start now vs skip this candidate, V3_AF_PAIR)

## How to hand off further
NEON: `~/.gemini/bin/agy.exe --model gemini-4-neon-xhigh --settings '{"permissions":{"allow":["read_file","list_dir","grep_search"]}}' -p "<task file>"` (plan mode = read only).
dsh: write a BRIEF.md in a fresh folder, then PowerShell
`Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','"C:\Users\hirom\Documents\tetris ai\scratch\research\ds-run.ps1"','-Dir','"<folder>"'`.
- Seeds 9,000,300–9,000,599: P5a think-ahead gate (120k, untimed vs V3_PACE bg100k/fg30k). Next free in the 9M block: 9,000,600.

## 2026-12-14 04:50 overnight
- Production now V3_PRED_THR_RE=6 (env.sh + simulator, commit 9bae900).
- Running: runs/shape1/overnight.sh (SPSA on normal theta with Switch on, 45 iters x 44 paired seeds from 10,000,000, then val A). See runs/shape1/PLAN-OVERNIGHT.md.
- Seeds 10,000,000-10,001,979 are used by shape1.
