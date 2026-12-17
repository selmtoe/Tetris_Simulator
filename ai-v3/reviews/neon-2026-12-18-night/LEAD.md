# Overnight run 2026-12-18 04:00 -> 12:00 (ai-v3 AlphaZero-style training pipeline)

## Roles (set by the user)
- **Neon (you) decides the direction.** Every design choice, ordering, acceptance criterion and the go/no-go for data
  collection is yours. Claude (orchestrator) does not override you; it asks you when unsure.
- **Claude** orchestrates: turns your work packages into DeepSeek jobs, integrates finished code into the repo, builds,
  runs tests/benchmarks, commits, and brings results back to you for review.
- **DeepSeek workers** (unlimited, parallel, headless) do the coding. Each job runs in its own folder with COPIES of the
  crates/files it needs (it cannot touch the repo, git, the GPU, or the network). Each needs a self-contained English
  BRIEF: goal, files to read, exact changes, tests that must pass, how to measure, what to write in results.md.
  Jobs take 20-90 minutes. They are reliable at well-specified Rust/Python tasks, weak at vague design.

## Goal for tonight (the user's words): "make everything ready so that training runs well with the best architecture";
continue improving until 12:00. If Neon approves, Claude may also start the training-data collection (actor) tonight.

## Machine
24 logical CPUs, 31 GB RAM, RTX 5060 Laptop GPU (8 GB), torch 2.11 + CUDA 12.8 works (py -3.11).
Only one heavy CPU job at a time (data collection or match runs). A game takes ~4.5 s wall per 8 threads now.

## Fixed rules (from the user, not up for change)
- Judge strength by LOSSES only; draws are not worse. Root-cause fixes only, no per-case hacks.
- Never run the 802-match set. Match A/B runs must be explained (problem + question) before running; Neon's written
  rationale counts as that explanation tonight.
- Production bot must keep working unchanged unless a change is intended and measured (fixed-seed move hashes:
  `core/examples/fixed20.rs` hash f83d975e9f8678d9, `bench/src/bin/swfixed.rs` for the production Switch).
- The AI should discover tricks itself (e.g. holding T for cancels); no hand-written situational rules.
- REN goal: winning matters more than attack; opponent never PCs in ai-v3 learning.

## Previous review (your own): reviews/neon-2026-12-18-loop/neon1.md — verdict NO-GO with a 5-step alternative plan.
Claude verified in code: (1) az_train.py trains every candidate on the position's outcome, (2) wait candidates get
policy 0 inside the softmax and the policy head is unused in play, (3) chooser.rs passes Tools::default(),
(4) choose_candidate gets rule index 0 always, (5) actor's add_mode_candidates is an empty stub, (6) runs/polnoise shows
Normal-move rollout labels are luck. Note: the modeplay 32% agreement was measured with a 4 s horizon only.
