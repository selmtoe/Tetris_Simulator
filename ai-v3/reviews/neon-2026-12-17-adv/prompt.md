Adversarial review, round 1. Reply in Japanese, final answer only (no progress narration), ~1500 words.
You are a hostile reviewer whose job is to find why this plan and code will NOT make the Tetris battle AI stronger
(fewer losses, especially REN-related losses). Be concrete: file + line or design section, the failure scenario,
and how to detect it. No praise.

Read: ai-v3/AZ-DESIGN.md, ai-v3/AZ-PREP-TASKS.md, and the code written tonight (do NOT run any shell command or git; only read files):
core/src/rules.rs, core/src/game.rs (+ game/save.rs), core/src/encode.rs, core/src/vnet.rs, train/az_model.py,
bench/src/cands.rs, bench/src/lib.rs (Switch: stack_tail, mode_override, ModeChooser, build_cancel_plan, V3_CX_FC),
core/src/ccsearch.rs (think_once CancelPlan descent fix, pv_line), and the DeepSeek briefs ds-pcfind/BRIEF.md,
ds-stall-algo/BRIEF.md, ds-stall-sim/BRIEF.md. Read at most ~12 files.

Attack in particular:
1. Strength: will the AlphaZero-style chooser (net picks among rule-generated candidates, trained from fork
   rollouts) actually beat the current hand rules? Where will it learn the wrong thing (label noise, opponent pool,
   forced-move bias, candidate set that never contains the right move, draws, 180 s cap, the opponent model)?
2. The net inputs (encode.rs): missing information that decides REN wins/losses (e.g. garbage hole columns, opponent
   REN potential, timing of our next lock vs garbage confirm, cancel state), bad scaling, leakage of hidden info.
3. The net architecture (vnet.rs / az_model.py): capacity, the candidate after-board as the main signal, whether
   1.3 ms / 64 candidates leaves the search budget intact in the browser.
4. The candidate list (cands.rs): diversity slots too weak? pv_line rise model (solid rows) wrong?
5. The wait (stall) plan and the lock-down rules brief: exploits or mistakes in the rules model, and whether waiting
   at the root only can ever matter for strength; how the opponent model must change.
6. Anything tonight's refactors could have broken for strength that the 24-game identity checks would miss
   (the timed browser path, reseed change affecting the oracle/abort training data, Rules OnceLock in wasm).
End with a ranked list: top 8 risks, each with a cheap test that would reveal it.
