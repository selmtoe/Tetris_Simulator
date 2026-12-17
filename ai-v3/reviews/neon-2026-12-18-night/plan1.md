以下、今夜（04:00–12:00）の実行計画を決定する。既存の致命傷（[neon1.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-18-loop/neon1.md)）をすべて根治したうえで、**「状態価値 $V(s)$ の確立 → $V(s_T)$ 葉評価つきの低分散分岐オペレータの再現性検証 → 段階的強化学習」**へ接続できる状態まで今夜中に仕上げる。

---

## 1. 方針

### 予測対象（Dueling $V(s) + Q(s,a)$ ＋ マスク付き方策 $\pi(a|s)$）
1 つのネットワークが **状態単体ヘッド** と **候補別ヘッド** を明確に分離して持つ **Dueling WDL + Policy** 構成を採用する（重みファイル形式 `FILE_VERSION = 3`）。
- **状態価値 $V(s)$（状態特徴 $h_s$ のみから出力、候補不要）**：
  - `v_wdl(h_s)` $\in \mathbb{R}^3$：勝・引・負ロジット $\to (P_V(W), P_V(D), P_V(L))$。
  - `v_aux(h_s)` $\in \mathbb{R}^3$：`died20` ロジット（BCE）、`attack_diff30 / 10`（SmoothL1）、`max_ren60 / 10`（SmoothL1）。
- **行動価値 $Q(s, a)$（Dueling 残差）**：
  - `q_wdl(s, a) = v_wdl(h_s) + dq_wdl(j(s, a))` $\in \mathbb{R}^3$。学習時は `v_wdl.detach() + dq_wdl(j)` とし、$V(s)$ を純粋なオンポリシー状態価値に保ったまま、`dq_wdl` に候補間アドバンテージだけを学ばせる。
- **方策ロジット $\pi(a|s)$**：
  - `pol(j(s, a))` $\in \mathbb{R}$。ターゲットが付いた候補集合（`policy >= 0`）**のみ**でマスク付き softmax を取り、対象外（待ち・異種モード混在など `policy = -1.0`）には勾配を一切流さない。

**なぜこの構造か**：
1. 既存の「全候補に同じ試合結果を貼る」バグと「待ちロジットを $-\infty$ に潰す」バグを構造的に根絶できる。
2. `VNet::eval_state(&state)` が候補探索ゼロ（$< 0.1\text{ ms}$）で $V(s)$ を返すため、**15〜20 秒ロールアウト＋終端葉評価 $V(s_T)$** が可能になり、「90 秒で 82% 引き分け」問題を解消して分岐コストを 15〜30 倍削減できる。
3. 自己対戦の両サイド記録（片側 `n_cands = 0` の状態専用レコード）がそのまま $V(s)$ の教師データになり、実質追加探索ゼロで $V(s)$ データが倍増する。

### 入力（`ENCODE_VERSION = 5`、`STATE = 780`, `CAND = 299`）
- [encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs) に `CandMode::Pc = 6`（`CAND_MODES = 7`）を追加し、PC 候補を第一級の候補にする。
- `Tools` 構造体へ推論・学習共通の `Switch::encode_tools` から以下を **常に実値で** 供給する（`Tools::default()` 全ゼロ渡しを廃止）：
  - `fc_lines`, `fc_early`（既存の共有キャッシュ `OppFc` から 2.5 s ネット予測を取得、追加探索ゼロ）
  - `ren_vis[2]`, `ren_exp[2]`, `opp_burst`（`renfeat::ren_feat_player` 1 回呼び出しで同時取得、`Tools.ren_filled` で二重計算を防止）
  - `pc_ok`, `pc_pieces`（`bench::pc::plan_now`、盤面高さ $>4$ や `pending > 0` で即リターンするため実質無料）
  - `mode`, `stacked`（現スタックの `self.sp`）, `well1`, `wake`（起床手番では実 `WakeFeat`）
  - ※ `fc10_mean/top`（20 欄）はコスト（~50 ms/手）が重いため v5 枠を残して今夜は 0.0 固定とする。
- 候補生成（[cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs)・[waitcand.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/waitcand.rs)）：
  - 多様性枠を `(hold, piece == T, clears_line)` の 8 区分に拡張し、「消す/消さない」「T 温存/使用」を必ず候補に入れる。
  - `V3_CAND_EQ` を既定 ON（`"0"` 明示時のみ OFF）にし、線長バイアスを除去。
  - モード別 `search_value` のクリップ崩れを修正（Normal `/600`、Stack/StartStack `/1800`、Fire/Ren `/10`、Pc `1/pieces`）。
  - `fill_plain` を全候補（モード・PC 含む）追加後に `horizon = max(max_lt - now, 1000)` で統一実行し、`horizon = 1 ms` リークを根絶。

### モデル形状（既定：`Conv2d`、約 157k パラメータ / 630 KB）
- **既定トランク**：`variant = "conv2d"`、`channels = (16, 24, 16)`、`strides = (2, 1, 1)`、`pool = (4, 5)`（出力 `tr = 320`）。盤面の 2 次元並進不変性（T スピン地形・井戸・穴）を活かしつつ、1 層目 stride 2 により推論を高速化。
- **全結合**：`hs = 128`、`hc = 64`、`hj = 64`、`naux = 3`（合計 **157,250 パラメータ**、旧 327k の半分未満）。
- **比較アブレーション**：同じ v3 ヘッダで `conv1d`（`c1=24, c2=24, hs=128, hc=64, hj=64`）も維持し、今夜の 11:00 に実データの検証損失で `conv2d` と直接比較する。

### 対局への入り方（安全装置と無劣化の保証）
- `V3_VNET` 未設定時：本番 [Switch](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs) の既存経路を 1 ビットも変えない（`fixed20` ハッシュ `f83d975e9f8678d9` および `swfixed` 20 試合完全一致）。
- `V3_VNET` 設定時：
  - `Mode::Normal` / `Mode::Stack` / `Mode::Ren` それぞれで **探索を 1 回だけ** 実行（木再利用 `cc.keep` を維持、二重・三重探索を撤廃）し、**真のルール手インデックス `rule`** を渡す（`rule = 0` 固定バグを修正）。`Mode::Stack` に `CandMode::Normal` を混ぜず `Stack / Fire / Abort` のみとする。
  - 選択式：`score(a) = P_Q(win|s,a) - lambda * P_Q(loss|s,a) + pol_w * log_pi(a|s)`（既定 `lambda=3.0`, `pol_w=0.0`、`V3_VNET_SCOPE=all|mode|normal`、`V3_VNET_WAIT=0`）。
  - **二重安全装置**：① `dies == true` 除外、② **敗率ガード**（`!cands[rule].dies` のとき `P_Q(loss|i) > P_Q(loss|rule) + V3_VNET_MAX_DLOSS`（既定 `0.02`）なら差し替え拒否）、③ **`V3_SURV=2` / `V3_DEADMAX` / `max_pieces` は決して迂回しない**（`Stack` 中に `V3_SURV=2` が発火した場合は `Stack` 候補を `dies = true` かつ `rule = Fire` とする）。
  - 起床手番 `wake_action` でも実 `WakeFeat` 入り `Tools` を渡す。

### ターゲットの作り方（2 段階、`.azd FORMAT_VERSION = 2` に統合）
- **Phase 1（今夜：$V(s)$ の確立＋初期 $Q$ カバレッジ）**：
  - 本番 `Switch` を `SelfPlay 40% / pool:prod 20% / pool:atk 25% / pool:openren 15%`（PC 相手 0%）で対局。ランダム起床の強制待ちは **OFF**（`--force-wait-prob 0.0`）、強制開始も **OFF**（`--force-prob 0.0`）にして純粋なオンポリシー軌跡を集める（`SelfPlay` の相手側も `n_cands = 0` で記録して $V(s)$ データ倍増）。
  - `v_wdl`：全有効局面の試合勝敗。`v_aux`：ロック単位の区間最大 REN（`Tick.tick_max_ren`）・非エイリアス `attack_diff30`・右打ち切りマスク（`FLAG_CENSORED_20S/30S`）付き `died20`（BCE）。
  - `q_wdl`：**実際に選ばれた `chosen` 候補のみ** に試合勝敗を適用。
  - `pol`：plain `Normal` 候補内のみマスク付き探索ソフトマックス（待ち・他モードは `-1.0` マスク）。Phase 1 の $V(s)$ 学習では `--pol-weight 0.0`（または `0.1`）とし、推論では `pol_w = 0.0`。
- **Phase 2（分岐オペレータ `modefork`、今夜 11:25 に再現性検証）**：
  - 高レバレッジ局面（`Normal vs StartStack`, `Stack vs Fire vs Abort`, `Pc vs Normal`）のみ `MatchState` クローン＋即座の CRN 再抽選で $K=4\text{--}8$ 回・15〜20 秒・5k–10k ノードのロールアウトを実行し、未決着葉は **$V(s_T)$** で評価。
  - 候補ごとの平均ソフト WDL 分布 $\hat{q}_{\text{wdl}}(s,a)$ を `.azd` v2 の `cand_wdl`（`FLAG_HAS_CAND_WDL`）に格納し、ソフト交差エントロピーで `q_wdl` を、Boltzmann 分布 $\text{softmax}(\hat{S}/\tau)$（分岐候補のみ非マスク）で `pol` を学習する。

---

## 2. Work packages（依存順）

全体スケジュール目安：**Wave 1 (04:05–05:00): P1‖P2‖P3** → **P4 (CLAUDE, 05:00–05:25)** → **Wave 2 (05:25–06:25): P5** → **P6 (CLAUDE, 06:25–06:50)** → **Wave 3 (06:50–07:45): P7‖P8** → **P9 (CLAUDE, 07:45–12:00)**。

---

### P1 — `core` 基盤刷新（`encode` v5 / `vnet` v3 Dueling / `azdata` v2 / `Tick` ピーク REN）＋ `azcheck`
- **depends-on**: なし
- **parallel-safe with**: P2, P3
- **worker**: DeepSeek（目安 45–60 分）

```text
BRIEF: P1 — Core v5/v3/v2 upgrade (encode.rs, vnet.rs, game.rs, azdata.rs) and azcheck.rs

1. GOAL
Upgrade the v3core AlphaZero data/model foundations to fix label/architecture bugs before any training data is collected:
- `encode.rs`: bump ENCODE_VERSION 4 -> 5, add CandMode::Pc = 6 (CAND_MODES = 7), add `Tools.ren_filled` and fill `opp_burst` from `ren_feat_player(opp).exp_attack` with zero extra compute.
- `vnet.rs`: implement FILE_VERSION = 3 Dueling architecture (state-only V(s) WDL + aux heads, plus candidate-level delta-Q WDL and policy logit; Q_wdl = V_wdl + delta_Q_wdl), plus fast `eval_state` without candidates and `random_v3_bytes(seed)`.
- `game.rs`: add lock-level peak REN tracking per timeline tick (`Tick.tick_max_ren`) without altering a single move, RNG draw, or timing of match simulation.
- `azdata.rs`: bump FORMAT_VERSION 1 -> 2 adding `game_id: u32`, censoring flags (`FLAG_CENSORED_20S`, `FLAG_CENSORED_30S`), `FLAG_HAS_CAND_WDL`, `FLAG_OPP_SIDE`, optional per-candidate soft WDL targets `cand_wdl`, `POLICY_MASK = -1.0`, `policy_target_masked`, and non-aliased `labels_from_timeline_at`.
- `bench/src/bin/azcheck.rs`: update `layout`, `check` (v3 `.io` format verifying BOTH `eval_state` and `cand_out`), `speed` (measure both `eval_state` and `eval` over K candidates), and `rand` (using `v3core::vnet::random_v3_bytes`).

2. FILES TO COPY INTO THE JOB FOLDER (paths relative to ai-v3/)
- Cargo.toml
- Cargo.lock (if present)
- core/ (entire directory)
- bench/Cargo.toml
- bench/src/bin/azcheck.rs
(Note: `bench/src/lib.rs` and `third_party/cold-clear-reference` are NOT needed for core tests. For testing `azcheck.rs` compilation inside this job folder, you may place a minimal stub `bench/src/lib.rs` ONLY locally during testing and remove it / exclude it from deliverables, OR test `v3core` directly and keep `azcheck.rs` strictly depending on `v3core` only — see section 3.5! Also remove `"ccbridge"`, `"ds-pcfind"`, `"ds-stall-algo"` from your local job folder's Cargo.toml if they are absent; do NOT include modified Cargo.toml in final patch.)

3. EXACT CHANGES

3.1 `core/src/encode.rs`
- Set `pub const ENCODE_VERSION: u32 = 5;`.
- Add `Pc = 6` to `pub enum CandMode { Normal = 0, StartStack = 1, Stack = 2, Fire = 3, Ren = 4, Abort = 5, Pc = 6 }` and set `pub const CAND_MODES: usize = 7;`.
  Verify resulting sizes: `ROWS=24, COLS=10, PLANE=240, COL_FEATS=3, COLSUM=30, SIDE_SCALARS=88, SIDE=358, WAKE=18, TOOLS=62, GLOBAL=2, STATE=780, CAND_MODES=7, WAIT_KINDS=5, CAND=299`.
- In `pub struct Tools`, add `/// true when the caller already populated ren_vis / ren_exp / opp_burst (not encoded)\npub ren_filled: bool,` (default `false`, NOT pushed into `out`).
- Add helper `pub fn ren_tools_full(me: &PlayerState, opp: &PlayerState) -> ([f32; 2], [f32; 2], f32)` calling `ren_feat_player(me)` and `ren_feat_player(opp)` once each and returning `([a.vis_len as f32, b.vis_len as f32], [a.exp_len, b.exp_len], b.exp_attack)`. Keep existing `pub fn ren_tools(me, opp)` delegating to `ren_tools_full` for compatibility.
- In `encode_state`: if `!t.ren_filled && (t.ren_vis == [0.0; 2] && t.ren_exp == [0.0; 2])`, call `ren_tools_full(me, opp)` to get `(cv, ce, burst)` and use `if t.opp_burst == 0.0 { burst } else { t.opp_burst }` for the `opp_burst` slot (before pushing `ren_vis`/`ren_exp`), keeping the exact slot order (`fc_lines, fc_early, fc10_mean[10], fc10_top[10], opp_burst, ren_vis[2], ren_exp[2], ...`).
- Update/add unit tests in `encode.rs`: verify `STATE == 780`, `CAND == 299`, `CandMode::Pc` encoding, `ren_filled` skipping recomputation, and `opp_burst` populated on a 4-wide opponent board.

3.2 `core/src/vnet.rs`
- Set `pub const FILE_VERSION: u32 = 3;` (reject file versions != 3 with a clear error message, since ENCODE_VERSION bumped to 5).
- Exact binary weight file format (little-endian):
  - Magic: `b"V3AZ"` (4 bytes)
  - u32 header: `[file_version(=3), encode_version(=ENCODE_VERSION), STATE, CAND, hs, hc, hj, naux, variant]` (9 u32s)
  - Trunk shape u32s:
    - `variant == 0` (Conv1d): `c1, c2`
    - `variant == 1` (Conv2d): `nconv, channels[0..nconv], strides[0..nconv], pool_h, pool_w` (same validation as v2: `1 <= nconv <= 8`, channels > 0, strides in {1, 2}, pool divides out_h/out_w)
  - f32 tensors in PyTorch row-major `(weight, bias)` order:
    1. Trunk (`conv1, conv2` for variant 0; `convs[0..nconv]` for variant 1; Conv2d first layer `ic = 4`)
    2. `state`: `[hs][in_s]`, `[hs]`
    3. `v_wdl`: `[3][hs]`, `[3]`
    4. `v_aux`: `[naux][hs]`, `[naux]`
    5. `cand`: `[hc][in_c]`, `[hc]`
    6. `joint`: `[hj][hs + hc]`, `[hj]`
    7. `dq_wdl`: `[3][hj]`, `[3]`
    8. `pol`: `[1][hj]`, `[1]`
- Structs and public API:
  - `#[derive(Clone, Debug, PartialEq)] pub struct StateOut { pub hs: Vec<f32>, pub v_wdl: [f32; 3], pub v_aux: Vec<f32> }`
  - Keep `#[derive(Clone, Debug, PartialEq)] pub struct Out { pub wdl: [f32; 3], pub aux: Vec<f32>, pub logit: f32 }`
  - `VNet` fields: `trunk, state, v_wdl, v_aux, cand, joint, dq_wdl, pol, pub naux: usize`.
  - `pub fn eval_state(&self, state: &[f32], s: &mut Scratch) -> StateOut`: computes `hs = ReLU(state(...))`, `v_wdl = self.v_wdl(hs)`, `v_aux = self.v_aux(hs)` (no ReLU on heads).
  - `pub fn state_features(&self, x: &[f32], s: &mut Scratch) -> Vec<f32>`: returns `self.eval_state(x, s).hs` (kept for compatibility).
  - `pub fn cand_out(&self, so: &StateOut, c: &[f32], s: &mut Scratch) -> Out`: computes `h = ReLU(cand(...))`, `j = ReLU(joint([so.hs, h]))`, `dq = self.dq_wdl(j)`, `wdl = [so.v_wdl[0]+dq[0], so.v_wdl[1]+dq[1], so.v_wdl[2]+dq[2]]`, `logit = self.pol(j)[0]`, `aux = so.v_aux.clone()`.
  - `pub fn eval(&self, state: &[f32], cands: &[f32], s: &mut Scratch) -> Vec<Out>`: calls `eval_state` once, then `cand_out` for each `CAND`-sized chunk (if `cands.is_empty()` returns empty `Vec`).
  - `pub fn random_v3_bytes(seed: u32) -> Vec<u8>`: deterministic valid v3 **Conv2d** weight bytes matching the chosen default architecture: `channels = [16, 24, 16]`, `strides = [2, 1, 1]`, `pool = (4, 5)`, `hs = 128`, `hc = 64`, `hj = 64`, `naux = 3`, weights in `[-0.02, 0.02)` using the existing LCG.
  - Also `pub fn param_count(&self) -> usize` returning exact number of scalar parameters.
- Update unit tests in `vnet.rs`: test v3 Conv1d and v3 Conv2d loading, truncation/bad-version/bad-stride rejection, `eval_state` alone, `eval` with 0 and 2 candidates, Dueling identity (when `dq_wdl` weights/biases are 0, `cand_out.wdl == eval_state.v_wdl`), determinism, and `random_v3_bytes` load+eval+param_count check.

3.3 `core/src/game.rs`
- Add `pub tick_max_ren: i32` to `pub struct Tick` (with `Tick::of(p)` setting `tick_max_ren: p.ren`).
- Inside `match_run`: maintain `let mut ren_peak = [ps[0].ren, ps[1].ren];` (used ONLY when `tl.is_some()`).
  - Right after `apply_move_at(st, &mv, t, base)` (in section (4) locks), update `ren_peak[i] = ren_peak[i].max(st.ren);`.
  - Update `tick_until(tl, ps, &mut ren_peak, t, inclusive)`: on each tick pushed, set `tick_max_ren: ren_peak[k].max(ps[k].ren)`, then reset `ren_peak[k] = ps[k].ren`.
  - CRITICAL: Do NOT touch RNG, move logic, timing, or `MatchState` layout. `cargo run --release -p v3core --example fixed20` MUST still output exact hash `f83d975e9f8678d9`.
- Add a unit test in `game.rs` verifying a short REN that starts and breaks strictly between two 1000 ms ticks is captured in `tick_max_ren` even though `Tick.ren == -1` at the tick boundary.

3.4 `core/src/azdata.rs`
- Set `pub const FORMAT_VERSION: u32 = 2;`.
- Add flags:
  - `pub const FLAG_CENSORED_20S: u32 = 32;`
  - `pub const FLAG_CENSORED_30S: u32 = 64;`
  - `pub const FLAG_HAS_CAND_WDL: u32 = 128;`
  - `pub const FLAG_OPP_SIDE: u32 = 256;`
  - `pub const POLICY_MASK: f32 = -1.0;`
- Update `Record`:
  - Add `pub game_id: u32` (serialized right after `decision`, before `result`: prefix is `<6Ii` = 28 bytes: `n_cands, chosen, flags, t_ms, decision, game_id, result`).
  - Add `pub cand_wdl: Vec<f32>` (empty unless `flags & FLAG_HAS_CAND_WDL != 0`, in which case length MUST equal `n_cands * 3`, serialized right after `policy`).
- Add `pub fn policy_target_masked(search_values: &[f32], mask: &[bool]) -> Vec<f32>`:
  - Returns `POLICY_MASK` (`-1.0`) for all indices where `!mask[i]`.
  - If fewer than 2 indices have `mask[i] == true`, returns `vec![POLICY_MASK; search_values.len()]`.
  - Otherwise computes softmax (temperature 1) strictly over finite `search_values[i]` where `mask[i] == true` (non-finite masked entries become `POLICY_MASK`), summing to 1.0 over unmasked finite entries.
- Update `Labels`: add `pub censored_20s: bool, pub censored_30s: bool`.
- Add `pub fn labels_from_timeline_at(tl: &[[Tick; 2]], side: usize, t: u32, end_ms: u32, winner: Option<usize>, attack_at_t: Option<(u32, u32)>) -> Labels`:
  - Keep `labels_from_timeline(tl, side, t, end_ms, winner)` calling `labels_from_timeline_at(..., None)`.
  - `died20`: `let died = !tl[n - 1][side].alive; let died20 = died && end_ms >= t && end_ms <= t.saturating_add(20_000);`
  - `censored_20s = winner.is_none() && end_ms < t.saturating_add(20_000);`
  - `censored_30s = winner.is_none() && end_ms < t.saturating_add(30_000);`
  - `attack_diff30`: if `attack_at_t = Some((a0_me, a0_op))`, subtract those exact values from `tl[i30][side].attack` and `tl[i30][1-side].attack`; else use `tl[tick_index(t, n)]` as before.
  - `max_ren60`: use `i_start = ((t + TICK_MS - 1) / TICK_MS) as usize` clamped to `n - 1` (ceiling tick >= t so pre-t REN does not leak in, unless `t == 0` -> 0), scan `tick[side].ren.max(tick[side].tick_max_ren)` across `i_start..=i60.max(i_start)`.
- Update `azdata::tests`:
  - Update `expected_hash` for v2 (`game_id` after `decision`, and `cand_wdl` when `FLAG_HAS_CAND_WDL != 0`).
  - Include 3 records in `format_header_and_roundtrip_values` and `python_reads_same_numbers`: (1) trajectory record (`n_cands=2`), (2) state-only record (`n_cands=0, chosen=CHOSEN_NONE`), (3) fork record (`n_cands=2, FLAG_HAS_CAND_WDL` set with `cand_wdl` including a masked `[-1.0, -1.0, -1.0]` row and a soft `[0.6, 0.3, 0.1]` row).
  - Test `policy_target_masked`, `censored_20s/30s`, `attack_at_t`, and `tick_max_ren`.

3.5 `bench/src/bin/azcheck.rs`
- Remove dependency on `bench::chooser::random_weights_bytes`; use `v3core::vnet::random_v3_bytes(seed)` directly (so `azcheck.rs` only imports `v3core`).
- Update `check`: read `.io` header `<IIII`: `(io_ver, B, N, naux)` requiring `io_ver == 3`, then `st` (`B*STATE` f32), `ca` (`N*CAND` f32), `owner` (`N` u32), `want_state` (`B*(3+naux)` f32), `want_cand` (`N*4` f32). Verify BOTH `eval_state` against `want_state` AND `cand_out` against `want_cand` to `<= 1e-5`, printing `state_max_diff` and `cand_max_diff`.
- Update `speed`: print `param_count`, `eval_state` ms/pos (averaged over 500 reps), and `eval` ms/pos over K candidates (default 32 and 64, averaged over 200 reps).
- Keep `layout` JSON keys identical (now reflecting ENCODE_VERSION=5, STATE=780, CAND=299, CAND_MODES=7).

4. TESTS THAT MUST PASS
- `cargo test --release -p v3core -- --skip python_reads_same_numbers` (note: `python_reads_same_numbers` requires P2's updated `train/az_data.py` and will be run at integration; verify the Rust test code itself compiles cleanly!).
- `cargo run --release -p v3core --example fixed20` -> MUST print exact hash `f83d975e9f8678d9`.
- Compile and run `azcheck` (`azcheck layout`, `azcheck rand /tmp/t.az 1`, `azcheck speed /tmp/t.az 32`, `azcheck speed /tmp/t.az 64`).

5. MEASUREMENTS
- Exact `azcheck layout` output JSON.
- `azcheck speed` on `random_v3_bytes(1)` (Conv2d 16-24-16 pool 4x5 hs=128 hc=64 hj=64): param count, `eval_state` ms/pos, `eval(32 cands)` ms/pos, `eval(64 cands)` ms/pos.
- `fixed20` output line verbatim.

6. WHAT `results.md` MUST CONTAIN
- List of modified files and summary of every API/format constant (`ENCODE_VERSION`, `STATE`, `CAND`, `FILE_VERSION`, `FORMAT_VERSION`).
- Exact `azcheck layout` JSON.
- Test pass counts and verbatim `fixed20` hash line.
- `azcheck speed` timings table (eval_state, 32 cands, 64 cands, param count).
- Any edge cases or caveats discovered.
```

---

### P2 — `train/` 刷新（`az_model.py` v3 / `az_data.py` v2 mmap / `az_train.py` CUDA・Dueling・マスク方策）
- **depends-on**: なし（P1 と同一のバイナリ仕様を厳密共有）
- **parallel-safe with**: P1, P3
- **worker**: DeepSeek（目安 50–65 分）

```text
BRIEF: P2 — PyTorch CUDA training pipeline (az_model.py v3, az_data.py v2 mmap, az_train.py Dueling V/Q + masked policy)

1. GOAL
Fix all critical training bugs in `train/` and make training fast, memory-safe, and leak-free on RTX 5060 (8 GB VRAM, 31 GB RAM, Python 3.11, torch 2.11 + CUDA 12.8):
1. Replace all-candidates-same-label bug with Dueling V(s) (state-only) + Q(s,a) (trained ONLY on `chosen` for trajectory records, or soft `cand_wdl` for fork records).
2. Fix negative-gradient wait bug with vectorized masked policy cross-entropy (`policy[i] < 0` excluded BEFORE softmax).
3. Replace 38 GB OOM RAM loader with an mmap + LRU file-handle indexed dataset (`AzDataset`) supporting FORMAT_VERSION = 2 (with `game_id`, state-only records `n_cands == 0`, and optional `cand_wdl`).
4. Add CUDA GPU training, game-level deterministic train/val split (`game_id % val_mod == 0`), BCEWithLogitsLoss (masked on `FLAG_CENSORED_20S`) for `died20`, SmoothL1 (masked on `FLAG_CENSORED_30S`) for `attack_diff30`, SmoothL1 for `max_ren60`, AdamW + cosine LR + grad clip + best-val checkpoint export, and candidate ranking diagnostics.

2. FILES TO COPY INTO THE JOB FOLDER (paths relative to ai-v3/)
- train/az_model.py
- train/az_data.py
- train/az_train.py
- models/az/layout.json (NOTE: this copy is stale v3; create a v5 test layout fixture in your tests with exact sizes below!)

3. EXACT BINARY SPECIFICATIONS (MUST MATCH P1 BYTE-FOR-BYTE)

3.1 Layout v5 (test fixture / expected `models/az/layout.json`):
`{"ENCODE_VERSION": 5, "ROWS": 24, "COLS": 10, "PLANE": 240, "COL_FEATS": 3, "COLSUM": 30, "SIDE": 358, "STATE": 780, "CAND": 299, "CAND_MODES": 7, "TOOLS": 62, "GLOBAL": 2}`

3.2 Weight file `FILE_VERSION = 3` (little-endian, `train/az_model.py`):
- Magic: `b"V3AZ"`
- 9 u32s: `[3, ENCODE_VERSION, STATE, CAND, hs, hc, hj, naux, variant]` (`variant`: 0=conv1d, 1=conv2d)
- Trunk shape u32s:
  - `variant == 0`: `c1, c2`
  - `variant == 1`: `nconv, *channels, *strides, pool_h, pool_w`
- f32 tensors in exact `(weight, bias)` order:
  1. Trunk (`conv1, conv2` for conv1d; `convs[0..nconv]` for conv2d, first layer `ic = 4`)
  2. `state` (`Linear(2*tr + 2*side_scalars + state_rest, hs)`)
  3. `v_wdl` (`Linear(hs, 3)`)
  4. `v_aux` (`Linear(hs, naux)`)
  5. `cand` (`Linear(tr + cand_pre + cand_post, hc)`)
  6. `joint` (`Linear(hs + hc, hj)`)
  7. `dq_wdl` (`Linear(hj, 3)`)
  8. `pol` (`Linear(hj, 1)`)
- Default `AzNet` hyperparameters: `variant="conv2d", channels=(16, 24, 16), strides=(2, 1, 1), pool=(4, 5), hs=128, hc=64, hj=64, naux=3` (and `c1=24, c2=24` for `conv1d`).
- Initialize `dq_wdl.weight` with `nn.init.normal_(..., std=0.01)` and `dq_wdl.bias` with zeros so initial $Q(s,a) \approx V(s)$.
- Forward math:
  - `eval_state(st)` -> `(hs, v_wdl, v_aux)` where `hs = F.relu(self.state(...))`.
  - `cand_out(hs_rep, v_wdl_rep, ca, detach_v=False)` -> `(q_wdl, pol)` where `q_wdl = (v_wdl_rep.detach() if detach_v else v_wdl_rep) + self.dq_wdl(j)`.
  - `forward(st, ca, owner, detach_v=False)` -> `(v_wdl, v_aux, q_wdl, pol)` (handle empty `ca.shape[0] == 0` gracefully returning empty `(0, 3)` and `(0,)` tensors on the right device!).
- `.io` file format (for `azcheck check`, written by `selftest` and `az_train.py`):
  - Header `<IIII`: `(3, B, N, naux)`
  - `st` (`B*STATE` `<f4`), `ca` (`N*CAND` `<f4`), `owner` (`N` `<u4`)
  - `want_state` (`B*(3+naux)` `<f4`: `cat([v_wdl, v_aux], 1)`)
  - `want_cand` (`N*4` `<f4`: `cat([q_wdl, pol.unsqueeze(1)], 1)`)
- `selftest` generates both `selftest.az`/`.io` (conv1d v3) and `selftest2d.az`/`.io` (conv2d v3), with `B=4` including one position with `0` candidates (e.g. `owner = [0, 0, 1, 1, 1, 3, 3]`, position 2 has 0 candidates!).

3.3 Data file `FORMAT_VERSION = 2` (little-endian, `train/az_data.py`):
- Header (28 bytes, `<4s6I`): `MAGIC=b"V3AD"`, `format_version=2`, `encode_version`, `state_size`, `cand_size`, `n_aux`, `reserved`.
- Flags:
  `FLAG_LABEL_VALID=1, FLAG_BEFORE_FORCE=2, FLAG_OPENING_BAN=4, FLAG_WAKE=8, FLAG_FORCED=16, FLAG_CENSORED_20S=32, FLAG_CENSORED_30S=64, FLAG_HAS_CAND_WDL=128, FLAG_OPP_SIDE=256`.
- Record:
  - Prefix (28 bytes, `<6Ii`): `n_cands, chosen, flags, t_ms, decision, game_id, result`
  - `aux`: `n_aux` `<f4`
  - `state`: `state_size` `<f4`
  - `cands`: `n_cands * cand_size` `<f4`
  - `policy`: `n_cands` `<f4` (`< 0.0` = masked)
  - If `flags & FLAG_HAS_CAND_WDL != 0`: `cand_wdl`: `n_cands * 3` `<f4` (`cand_wdl[3*i] < 0.0` = masked)
- `check_file(path)` FNV-1a 64-bit hash order (MUST match Rust `azdata.rs`):
  - Header u32s: `format_version, encode_version, state_size, cand_size, n_aux, reserved`
  - Per record: `n_cands, chosen, flags, t_ms, decision, game_id` (`<I`), `result` (`<i`), `aux` (`<f`), raw `state` bytes, raw `cands` bytes, `policy` (`<f`), and if `FLAG_HAS_CAND_WDL`: `cand_wdl` (`<f`).
- `AzDataset` (memory-safe mmap/indexed reader):
  - Scans all matched `.azd` files once, validating identical layout headers, recording per-record compact numpy metadata arrays (`file_idx: int32`, `offset: int64`, `n_cands: int32`, `chosen: int32`, `flags: uint32`, `t_ms: int32`, `decision: int32`, `game_id: int32`, `result: int8`, `aux: float32[N, n_aux]`). Memory for 300k records < 25 MB.
  - Maintains an `OrderedDict` LRU cache (max 64 open `(file_obj, mmap_obj)`) so Windows never exceeds file handle limits; supports `close()` / context manager.
  - `fetch_batch(indices)` reads `state [B, STATE]`, `cands [M, CAND]`, `owner [M]`, `policy [M]`, `cand_wdl [M, 3]` (all `-1.0` where record lacks `FLAG_HAS_CAND_WDL`), `chosen_row [B]` (global row index in `0..M`, or `-1` if `n_cands==0` or `chosen >= n_cands`), `flags [B]`, `result [B]`, `aux [B, n_aux]`, `game_id [B]`.
  - Keep `load(patterns, valid_only=False)` working (for small test sets) AND expose `open_dataset(patterns, valid_only=True) -> AzDataset`.
  - CLI summary (`python train/az_data.py <paths>`): prints files, unique games, total/valid/state-only/wake/forced/fork records, W/D/L share, censored_20s share, candidate count min/mean/max, and candidate mode counts (by reading first 7 floats of each candidate row).

3.4 Trainer (`train/az_train.py`):
- CLI args:
  `--data <paths...> --out <model.az> [--epochs 12] [--steps 0] [--batch 256] [--lr 1e-3] [--weight-decay 1e-4] [--device auto|cuda|cpu] [--variant conv2d|conv1d] [--channels 16,24,16] [--strides 2,1,1] [--pool 4,5] [--c1 24] [--c2 24] [--hs 128] [--hc 64] [--hj 64] [--val-mod 10] [--seed 0] [--layout ...] [--io ...] [--include-invalid] [--wdl-weight 1.0] [--aux-weight 0.5] [--q-weight 1.0] [--pol-weight 0.0] [--dq-reg 1e-4] [--grad-clip 1.0] [--eval-every 1] [--save-ckpt <path.pt>]`
  (If `--steps > 0`, run exact step count; else run `--epochs` full shuffled passes over train indices.)
- Split strictly by `game_id`: `val_mask = (game_id % val_mod == 0)` when `val_mod > 0` and at least 2 unique games exist; assert zero overlap between train and val `game_id` sets!
- Losses (all vectorized on GPU/CPU, zero Python loops over batch items, safe when any mask is all-false):
  1. `l_v`: `F.cross_entropy(v_wdl, cls)` over all B positions (`win=0, draw=1, loss=2`).
  2. `l_aux`:
     - `m20 = (flags & FLAG_CENSORED_20S) == 0`: `F.binary_cross_entropy_with_logits(v_aux[m20, 0], aux_t[m20, 0])`
     - `m30 = (flags & FLAG_CENSORED_30S) == 0`: `F.smooth_l1_loss(v_aux[m30, 1], aux_t[m30, 1] / 10.0)`
     - `F.smooth_l1_loss(v_aux[:, 2], aux_t[:, 2] / 10.0)`
     - `l_aux = l_d20 + l_a30 + l_r60`.
  3. `l_q` (using `q_wdl` with `detach_v=True`):
     - Fork rows: `m_fork = cand_wdl[:, 0] >= 0.0` -> soft CE `-(cand_wdl[m_fork] * F.log_softmax(q_wdl[m_fork], dim=-1)).sum(-1)`.
     - Trajectory chosen rows: for non-fork positions with `chosen_row >= 0`, standard CE `F.cross_entropy(q_wdl[chosen_rows], cls[traj_pos], reduction="none")`.
     - Combine both (mean over all supervised Q rows, 0 if none) + `dq_reg * ((q_wdl - v_wdl.detach()[owner]) ** 2).mean()`.
     - CRITICAL: Unchosen candidates of non-fork records MUST NOT enter `l_q`.
  4. `l_pol` (vectorized segmented masked softmax, NO Python loop):
     - `vm = policy >= 0.0`.
     - Count valid rows per position `cnt[b]`, sum of `policy` per position `psum[b]`; position `b` is active iff `cnt[b] >= 2 and psum[b] > 0.5`.
     - Compute per-position max of `pol[active_rows]` using `scatter_reduce` (or `index_reduce_` / `scatter` compatible with PyTorch 2.11), subtract max, exp, `scatter_add_` denominator per position, compute `logp = pol - max - log(denom)`, loss = `-(policy[active_rows] * logp).sum() / n_active_positions`.
     - CRITICAL: Masked rows (`policy < 0`) MUST receive EXACTLY 0.0 gradient from `l_pol`!
- Optimizer: `AdamW`, cosine annealing LR (`eta_min = lr * 0.05`), `clip_grad_norm_(..., grad_clip)`.
- Validation metrics per epoch: `val_v_ce`, `val_v_brier` (mean squared error between WDL probs and 1-hot), `val_loss_auc` (pure numpy Mann-Whitney U ROC-AUC for `result == -1`, no sklearn dependency!), `val_died20_auc`, `val_q_ce`, `val_pol_ce`, plus within-position `q_score` std (`P(W) - 3*P(L)`) and mean rank of `chosen`.
- Track best checkpoint by `val_v_ce` (or `val_v_ce + val_q_ce` when `q_weight > 0` and fork rows exist); export best weights to `--out` and `.io` via `write_io`.

4. TESTS THAT MUST PASS (create `train/test_az_pipeline.py` and run with `py -3.11` / `python`)
Note: DeepSeek worker has CPU only (no GPU); test on `--device cpu` (and verify `--device auto` cleanly falls back to cpu when CUDA unavailable and selects cuda when available).
Mandatory unit tests:
1. `test_v2_roundtrip_and_fnv_hash`: write synthetic v2 `.azd` with trajectory, state-only (`n_cands=0`), and fork (`FLAG_HAS_CAND_WDL`) records; verify `check_file`, `AzDataset` mmap batching, LRU handle limit with 80 tiny files, and exact values.
2. `test_masked_policy_zero_grad`: construct a batch containing plain candidates (`policy >= 0`) and wait candidates (`policy = -1.0`); run backward on `l_pol` alone; ASSERT `pol.grad[wait_rows].abs().max() == 0.0` AND `l_pol` matches naive reference loop to `< 1e-6`.
3. `test_chosen_only_q_loss_zero_grad_unchosen`: construct a trajectory batch with 5 candidates/position; run backward on `l_q` alone (with `dq_reg=0`); ASSERT `q_wdl.grad` on ALL unchosen candidate rows is EXACTLY `0.0`, while chosen rows have nonzero gradient.
4. `test_fork_soft_q_loss`: verify `FLAG_HAS_CAND_WDL` records train all unmasked fork candidates against soft `[pW, pD, pL]` targets and give 0 grad to `[-1, -1, -1]` rows.
5. `test_censored_aux_mask`: verify `FLAG_CENSORED_20S` positions get 0 grad on `v_aux[:, 0]` and `FLAG_CENSORED_30S` gets 0 grad on `v_aux[:, 1]`.
6. `test_game_level_split_no_leak`: verify zero overlap of `game_id` between train and val splits.
7. `test_model_export_v3_and_selftest`: verify both `conv2d` and `conv1d` export exact expected byte lengths matching the v3 header+tensor spec, and `az_train.py` runs end-to-end on synthetic v2 shards producing `.az` + `.io` with decreasing loss on a learnable synthetic signal (state feature correlated with win/loss, candidate feature correlated with chosen outcome).

5. MEASUREMENTS
- Parameter count of default `conv2d (16,24,16) pool=(4,5) hs=128 hc=64 hj=64` vs `conv1d (24,24) hs=128 hc=64 hj=64`.
- Peak RSS and batch fetch time (ms/batch of 256) of `AzDataset` on a synthetic 5,000-record dataset across 50 shard files.
- Synthetic end-to-end training test: initial vs final `val_v_ce`, `val_loss_auc`, `val_q_ce`.

6. WHAT `results.md` MUST CONTAIN
- Confirmation of all 7 unit tests passing (exact pytest/unittest output).
- Exact byte-size verification table for v3 weight files (`conv2d` and `conv1d`) and v2 `.azd` records.
- Parameter counts and `AzDataset` memory/throughput measurements.
- CLI usage examples for Phase 1 (`V(s)+Q`) and Phase 2 (fork soft-Q + policy) training.
```

---

### P3 — 統計的ペアシードゲート（`gate.sh` + `gate_stats.py`）＆ オフライン評価器（`train/az_eval.py`）
- **depends-on**: なし
- **parallel-safe with**: P1, P2
- **worker**: DeepSeek（目安 35–50 分）

```text
BRIEF: P3 — Paired-seed McNemar gate (runs/az/gate.sh + gate_stats.py) and offline V/Q evaluator (train/az_eval.py)

1. GOAL
Fix the statistically broken gate (`neon1`: unpaired 400 games had SE = 6.2 losses and passed degraded nets 30% of the time) and build a dedicated offline evaluator `train/az_eval.py` so we can rigorously verify Phase 1 `V(s)` models against baselines BEFORE putting any net into live matches.

2. FILES TO COPY INTO THE JOB FOLDER (paths relative to ai-v3/)
- runs/az/gate.sh
- runs/long1/env.sh
- train/az_model.py
- train/az_data.py
(Note: P2 updates `az_model.py` and `az_data.py` in parallel; `train/az_eval.py` must be written against the exact P1/P2 v3 `.az` / v2 `.azd` APIs specified below and tested with a small self-contained unit test fixture!)

3. EXACT CHANGES

3.1 `runs/az/gate_stats.py` (new Python 3 standard-library-only script — NO scipy/numpy required!)
- Input: `python runs/az/gate_stats.py <base_games.csv> <cand_games.csv> [--max-draw-delta 0.08] [--min-ren-ratio 0.50]`
- Reads `abortfork`'s `games.csv` format:
  `seed(0),side(1),result(2),sent_diff(3),mode_end(4),starts(5),aborts(6),max_ren(7),time_ms(8),div(9),last_ren_end_ms(10),last_ren_len(11),vetoes(12)`
- Pairs rows strictly by `(seed, side)`. Fails with exit code 2 if unpaired rows exist or fewer than 1 paired game.
- Computes:
  - Baseline and candidate: `W / D / L`, `win_rate`, `draw_rate`, `loss_rate`, `REN-related losses` (`mode_end == 2` OR `last_ren_end_ms > 0 && time_ms - last_ren_end_ms <= 20000`), `REN starts/game`, `avg time_ms`.
  - **Paired loss contingency table** (`loss = (result == -1)`):
    - `both_ok`, `both_loss`, `b` (base lost, cand did NOT lose = saved loss), `c` (base did NOT lose, cand lost = added loss).
    - Exact binomial McNemar two-sided p-value (`sum_{k <= min(b,c)} C(b+c, k) * 0.5^(b+c) * 2`, capped at 1.0, computed with `math.comb` / log-space for large `b+c`), plus exact one-sided p-value for improvement (`P(Bin(b+c, 0.5) >= b)`).
    - Wilson / paired Wald 95% CI on `delta_loss_rate = (c - b) / N`.
  - Same paired `(b, c, p_two_sided)` for **REN-related losses** and for **wins** (`result == +1`).
- Decision verdict (following user's fixed rule: judge strength by LOSSES only; draws are not worse; guard against draw-dodging and REN-abandonment):
  - `FAIL` if: `cand_losses > base_losses` OR `cand_ren_losses > base_ren_losses` OR `cand_draw_rate > base_draw_rate + max_draw_delta` OR (`base_ren_starts > 0.1` and `cand_ren_starts < min_ren_ratio * base_ren_starts`).
  - `PASS_STRONG` if: not FAIL and `cand_losses < base_losses` and `one_sided_p < 0.05`.
  - `PASS_TIE_OR_TREND` if: not FAIL and `cand_losses <= base_losses` (notes sample size needed for p<0.05 if `b+c` small).
- Prints a clean, readable report table and exits `0` on `PASS_*`, `1` on `FAIL`.

3.2 `runs/az/gate.sh` (upgrade to paired-seed evaluation)
- Usage: `runs/az/gate.sh [games=400] [nodes=120000] [weights] [opp=pool:switch]`
  (Keep backward compatibility: if 4th arg omitted, use `GATE_OPP` env or default `pool:switch` when `nodes == 30000`, or `own${K}${TH};pc=0`? Better: default `GATE_OPP="${4:-${GATE_OPP:-pool:switch}}"`, and document `pool:switch`, `pool:openren`, `pool:atk`, `pool:pc`, `pool:prod` in the header!)
- Runs TWO `abortfork` passes on the **EXACT SAME `SEED0`** (`games` games each):
  1. Baseline (`base_games.csv`): `V3_VNET` **unset** (or optional `--base-weights <prev.az>` via `GATE_BASE_VNET` env for round-over-round comparison!).
  2. Candidate (`cand_games.csv`): `V3_VNET="$WEIGHTS"` (requires non-empty `WEIGHTS` unless `GATE_BASE_ONLY=1`).
- If `SEED` is unset, picks fresh `SEED0` ONCE and uses it for BOTH passes so every seed is paired!
- Invokes `py -3.11 runs/az/gate_stats.py "$OUT/base_games.csv" "$OUT/cand_games.csv"` (fallback `python3`/`python`), saves to `$OUT/summary.txt`, prints it, and propagates exit code.
- Also support `GATE_SUITE=1`: runs paired evaluation across `pool:switch`, `pool:openren`, `pool:atk`, `pool:pc` (splitting or repeating `GAMES` per opponent) and prints a combined summary table!

3.3 `train/az_eval.py` (offline evaluation & baseline comparison)
- Usage: `python train/az_eval.py --model <net.az> --data <val_or_all_azd...> [--layout models/az/layout.json] [--val-mod 10] [--all-records] [--batch 256] [--device auto|cuda|cpu] [--out <report.json>]`
- Loads `.az` v3 weights directly in pure PyTorch (implement a clean `load_vnet_az(path, layout) -> AzNet` helper so `az_eval.py` can evaluate ANY exported `.az` file without needing a `.pt` checkpoint!).
- Evaluates on validation split (`game_id % val_mod == 0`, or all valid records if `--all-records`) using `az_data.open_dataset`:
  1. **State Value $V(s)$ metrics** (overall AND broken down by `mode`: Normal=0, Stack=1, Ren=2 decoded from `Tools.mode` one-hot in `state` at exact offset `2*SIDE + 2 + 20 + 1 + 4 + 2` = `716 + 29 = 745..748`!):
     - WDL Cross-Entropy, WDL Brier score, Win/Draw/Loss predicted mean vs empirical mean.
     - ROC-AUC for predicting actual Loss (`result == -1`) and actual Win (`result == +1`).
     - 10-bin reliability / calibration table for `P_V(loss)` (bin count, mean predicted `P(loss)`, empirical loss rate, ECE).
  2. **Auxiliary head metrics**:
     - `died20` (unmasked `FLAG_CENSORED_20S == 0`): BCE, Brier, ROC-AUC.
     - `attack_diff30` (unmasked `FLAG_CENSORED_30S == 0`): MAE (in lines), Pearson r.
     - `max_ren60`: MAE (in REN), Pearson r.
  3. **Baselines on the EXACT SAME validation set** (so we immediately see whether the net actually learned beyond trivial heuristics!):
     - Constant prior baseline (empirical train/val W/D/L class frequencies): WDL CE & Brier.
     - Simple Ridge/Logistic heuristic baseline on `[me_height_max, opp_height_max, me_pending+inc, opp_pending+inc, me_holes_sum, opp_holes_sum, me_ren_exp, opp_ren_exp, fc_lines, now]` extracted directly from `state` (fit on `game_id % val_mod != 0` if `--all-records` is false, evaluated on `game_id % val_mod == 0` using simple closed-form numpy/torch L2 logistic regression — zero sklearn dependency!): WDL CE, Brier, Loss ROC-AUC, `died20` ROC-AUC.
  4. **Candidate $Q(s,a)$ & Policy metrics** (on positions with `n_cands >= 2`):
     - Mean within-position std of `Q_score = P_Q(W) - 3*P_Q(L)`.
     - On trajectory records (`chosen < n_cands`): mean rank of `chosen`, top-1 match rate, Q CE on `chosen` vs V CE.
     - On fork records (`FLAG_HAS_CAND_WDL`): Q soft-CE, Pearson r between predicted `Q_score` and target `cand_wdl` score, top-1 agreement.
- Prints a compact formatted report to stdout and optionally writes JSON to `--out`.

4. TESTS THAT MUST PASS (create `runs/az/test_gate_and_eval.py`)
1. `test_gate_stats_mcnemar_and_guards`:
   - Exact McNemar p-values on known `(b, c)` pairs: `(10, 0) -> p_two = 0.001953`, `(6, 6) -> p_two = 1.0`, `(15, 5) -> PASS_STRONG`, `(5, 15) -> FAIL`.
   - Guard test: fewer losses (`b=12, c=2`) BUT draw rate jumps `+0.15` -> MUST return `FAIL`.
   - Guard test: fewer losses BUT REN starts drop below 50% -> MUST return `FAIL`.
   - Guard test: mismatched seeds -> exit code 2.
2. `test_gate_sh_syntax`: `bash -n runs/az/gate.sh` exits 0 (if bash is available; verify clean POSIX/bash syntax).
3. `test_load_vnet_az_and_eval_metrics`: build a synthetic v3 `.az` file (using the exact v3 binary layout) and synthetic v2 `.azd` dataset, run `load_vnet_az` (verify exact match with forward pass `< 1e-6`), and run `az_eval.py` end-to-end verifying mode breakdown, calibration ECE, baseline comparison table, and zero crashes on state-only + trajectory + fork records.

5. MEASUREMENTS
- Verify exact state offset of `Tools.mode` (`745..748`), `height_max`, `holes`, `pending+inc`, `ren_exp`, `fc_lines`, `now` against `core/src/encode.rs` v5 (write the exact index table in `results.md`!).
- Runtime of `az_eval.py` on 5,000 synthetic validation records on CPU.

6. WHAT `results.md` MUST CONTAIN
- Unit test results for `gate_stats.py` and `az_eval.py`.
- Exact v5 `state` feature offset table used by `az_eval.py` (mode, height_max, pending/inc, ren_exp, fc_lines, now).
- Sample formatted output of `gate_stats.py` and `az_eval.py`.
- Note confirming `gate.sh` uses paired seeds and defaults to `pool:switch`.
```

---

### P4 — Integration 1 ＋ Gate G1（`CLAUDE`）
- **depends-on**: P1, P2, P3
- **parallel-safe with**: なし
- **worker**: **CLAUDE**（目安 25 分）
- **実施内容**：
  1. P1（`core/src/{encode,vnet,game,azdata}.rs`, `bench/src/bin/azcheck.rs`）、P2（`train/{az_model,az_data,az_train,test_az_pipeline}.py`）、P3（`runs/az/{gate.sh,gate_stats.py,test_gate_and_eval.py}`, `train/az_eval.py`）をリポジトリへ統合。
  2. P5 統合前の暫定ビルドを通すため、`bench/src/lib.rs` の `apply_candidate` に 1 行 `CandMode::Pc => { self.mode = Mode::Normal; }`、`bench/src/bin/actor.rs` の `Record` 初期化に `game_id: 0, cand_wdl: Vec::new()` だけ一時追加して `bench --bin azcheck` をビルド可能にする（すぐ P5/P7 で正式置換）。
  3. `azcheck layout > models/az/layout.json` を実行して v3 → v5 に更新。
  4. **Gate G1（下記 §3）をすべて実行・検証**し、RTX 5060 GPU で `az_train.py --device cuda` のスモーク学習も確認してコミット。

---

### P5 — `bench` 本体修正（`Switch`・`chooser.rs`・`cands.rs`・`waitcand.rs`・`pool.rs`）
- **depends-on**: P4
- **parallel-safe with**: なし
- **worker**: DeepSeek（目安 60–75 分）

```text
BRIEF: P5 — Fix Switch/chooser/cands/waitcand/pool bugs without changing production behavior

1. GOAL
Fix all inference/candidate bugs in `bench/` identified in audit while keeping production (`V3_VNET` unset) 100% bit-identical (`swfixed` exact move-hash match):
1. Provide ONE shared `Switch::encode_tools(&self, v: &View, wake: WakeFeat) -> Tools` populating real `fc_lines`, `fc_early` (from cached `OppFc`), `ren_vis/ren_exp/opp_burst` (one `ren_tools_full` call, `ren_filled=true`), `pc_ok/pc_pieces` (`pc::plan_now`), `mode`, `stacked = self.sp`, `well1`, and `wake`. Pass real `Tools` into `ModeChooser::choose_candidate` at BOTH normal turns and `wake_action`.
2. Fix `Switch::choose_impl_mode` when `chooser.wants_candidates() == true`:
   - Pass the TRUE `rule` index per mode (Normal: `StartStack` if rule starts else `Normal[0]`; Stack: `Stack`/`Fire`/`Abort` matching production rule; Ren: `Ren` or `Normal` matching `V3_REND`).
   - NEVER include `CandMode::Normal` in `Mode::Stack` (only `Stack`, `Fire`, `Abort`).
   - NEVER bypass `V3_DEADMAX`, `max_pieces`, or `V3_SURV=2` (when `V3_SURV=2` triggers, `rule = Fire` and all `CandMode::Stack` candidates get `dies = true`).
   - Eliminate 2–3x redundant search and tree-reuse loss: run the active mode's primary search ONCE directly on `self.normal` / `self.stack` (keeping `cc.keep`), use lightweight budget `V3_CAND_STACK_NODES` (default 6000) for non-rule `StartStack` and `V3_CAND_ABORT_NODES` (default 6000) for non-rule `Abort`/`Ren-exit`, and do NOT fall back to re-searching when the chooser keeps `rule`.
   - Wire `Mode::Stack` in `choose_paced` when `wants_candidates()` is true.
   - Add `CandMode::Pc` candidate in `Mode::Normal` when `pc::plan_now` returns `Some(pl)`.
3. Fix `cands.rs` and `waitcand.rs`:
   - Diversity groups in `search_cands`: `(hold, piece == Piece::T, clears_line)` (8 groups).
   - Default `V3_CAND_EQ` to ON (`!= "0"`).
   - Mode-appropriate `search_value` scales so values stay unclipped in `[-5, 5]`: Normal `/600.0`, StartStack & Stack `/1800.0`, Fire & Ren `/10.0`, Pc `1.0 / pl.pieces.max(1) as f32`.
   - Fix `waitcand.rs` `horizon = 1 ms` leak (`horizon = max(max_wait_lt - now, max_plain_ms).max(1000)`) and run `fill_plain` AFTER all candidates (including mode & PC) are added.
4. Upgrade `VNetChooser` (`chooser.rs`): use real `Tools`, add `pol_w` (`V3_VNET_POL_W`, default `0.0`), loss-rate safety guard (`V3_VNET_MAX_DLOSS`, default `0.02`: refuse candidate `i` if `!cands[rule].1.dies && p_loss[i] > p_loss[rule] + max_dloss`), `V3_VNET_SCOPE` (`all`|`mode`|`normal`, default `all`), `V3_VNET_WAIT` (`0`|`1`, default `0`), and update `random_weights_bytes` to delegate to `v3core::vnet::random_v3_bytes`.
5. Add `Switch::record_candidates` helper (for `actor.rs` and `modefork.rs`) that builds the EXACT same candidate list + `chosen` index without mutating `Switch`.
6. Add `pool:switch` in `bench/src/pool.rs` (production `Switch` with `chooser = None` so `V3_VNET` never leaks onto the benchmark opponent!).

2. FILES TO COPY INTO THE JOB FOLDER (paths relative to ai-v3/)
- Cargo.toml
- Cargo.lock (if present)
- core/ (entire directory, post-P4)
- ds-pcfind/ (entire directory)
- ds-stall-algo/ (entire directory)
- bench/ (entire directory, post-P4)
- runs/tune5/theta_snap_0850.json
- models/oracle_pred_r1.txt
- models/abort_a1.txt
- runs/long1/env.sh
(If `ccbridge` / `third_party/cold-clear-reference` is absent in your job folder, temporarily remove `"ccbridge"` from the local `Cargo.toml` workspace members and build/test with `cargo test --release -p bench --no-default-features`. Do NOT commit/return the temporary Cargo.toml edit.)

3. EXACT CHANGES

3.1 `bench/src/cands.rs`
- Set `pub const CAND_STACK_SCALE: f32 = 1800.0;` and `pub const CAND_REN_SCALE: f32 = 10.0;`.
- In `info_from_parts`: change `V3_CAND_EQ` check to default ON: `let eq = v3core::cfg::var("V3_CAND_EQ").map_or(true, |x| x != "0");`.
- Update `equalise_lines_to_visible_queue` test to test `Some("0")` vs `Some("1")`.
- In `search_cands`: expand diversity group from `(m.hold, m.pl.piece == Piece::T)` to `(m.hold, m.pl.piece == Piece::T, clears)` where `clears = { let mut b = s.root().board; b.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) > 0 }`.
- Add `deterministic_and_diverse` assertion verifying clearing/non-clearing diversity when both exist on a non-empty board.

3.2 `bench/src/waitcand.rs`
- In `add_turn_waits_impl` and `add_wake_waits`: compute `let max_plain_ms = out.iter().map(|c| c.1.time_ms).max().unwrap_or(0);` and `let horizon = made_or_waits_max_lt.saturating_sub(v.now).max(max_plain_ms).max(1000);`.
- Export `pub fn fill_all_plain(v: &View, out: &mut [(Move, CandInfo)])`: computes `horizon = out.iter().map(|c| c.1.time_ms).max().unwrap_or(0).max(1000); let fc = crate::switch::forecast_gross_cached(v, horizon); fill_plain(v, out, &fc);`.
- Add a unit test verifying `fill_plain` populates nonzero `opp_wait_attack` on plain Normal candidates EVEN WHEN zero wait candidates are generated (fixing the `horizon=1` leak).

3.3 `bench/src/lib.rs` (`mod switch`)
- Add `pub fn forecast_net_cached(v: &View, horizon_ms: u32) -> Vec<(u32, u32)>` using the exact same thread-local `FC` cache as `forecast_gross_cached`, calling `fc.forecast(v, horizon_ms)`.
- Update `ModeChooser` trait:
  `fn choose_candidate(&mut self, _v: &View, _tools: &v3core::encode::Tools, _n: u32, _cands: &[Cand], _rule: usize) -> Option<usize> { None }`
  Update `ForcedCandidates`, `VNetChooser`, etc. to match.
- Add `Switch::encode_tools_with_pc(&self, v: &View, wake: v3core::encode::WakeFeat, pc: Option<&crate::pc::PcPlan>) -> v3core::encode::Tools` and public `pub fn encode_tools(&self, v: &View, wake: v3core::encode::WakeFeat) -> v3core::encode::Tools`:
  - `fc_net = forecast_net_cached(v, 2500)`:
    - `fc_lines`: sum of `lines` in `fc_net`.
    - `my_ms = if v.me.last_base_ms.is_empty() { 250 } else { v.me.last_base_ms.iter().sum::<u32>() / v.me.last_base_ms.len() as u32 }`.
    - `fc_early`: sum of `lines` in `fc_net` where `confirm_at <= v.now.saturating_add(my_ms)`.
  - `(ren_vis, ren_exp, opp_burst) = v3core::encode::ren_tools_full(v.me, v.opp);` with `ren_filled: true`.
  - `pc_ok = pc.is_some()`, `pc_pieces = pc.map_or(0.0, |p| p.pieces as f32)`.
  - `mode = match self.mode { Mode::Normal | Mode::Done => 0, Mode::Stack => 1, Mode::Ren => 2 }`.
  - `stacked = self.sp as f32`.
  - `well1 = if self.mode != Mode::Normal && self.mode != Mode::Done && (0..10).contains(&self.stack.w.st_well) { (self.stack.w.st_well + 1) as u8 } else { 0 }`.
  - `wake`.
- In `Switch::apply_candidate`: handle `CandMode::Pc` cleanly (same mode transition as `CandMode::Normal`, returning `Some(mv)` and incrementing `self.n += 1`).
- In `Switch::wake_action`: compute `feat = crate::waitcand::wake_feat(v, w, &crate::waitcand::stall_rules()); let tools = self.encode_tools(v, feat);` and pass `&tools` into `choose_candidate`.
- Refactor `choose_impl_mode` when `self.chooser.as_ref().map_or(false, |c| c.wants_candidates())`:
  - CRITICAL: When `wants_candidates() == false` (production!), execute the EXACT untouched original code path!
  - When `wants_candidates() == true`, call a dedicated `self.choose_with_candidates(v, precomputed_ofc, &mut spec, timed)`:
    - Helper env knobs:
      - `V3_CAND_STACK_NODES` (default `6000`): node cap for non-rule `StartStack` candidates.
      - `V3_CAND_ABORT_NODES` (default `6000`): node cap for non-rule `Abort` / `Ren-exit` Normal candidates.
      - `V3_CAND_STACK_K` (default `2` for StartStack, `4` for Stack).
      - `V3_VNET_WAIT` (default `0`): `"1"` enables `add_turn_waits` on normal turns.
      - `V3_VNET_SCOPE` (default `"all"`): `"normal"` (only Normal candidates), `"mode"` (only rule move + mode/PC alternatives), `"all"` (everything).
    - **In `Mode::Ren`**: first run the existing REN-end / restart check (`ren_started && me.ren < 0` or `!ren_started && ren_wait >= 6` -> transition to `Mode::Normal` if `V3_RETRIG` else `Mode::Done`). If still `Mode::Ren`: build `CandMode::Ren` (`cand_ren_move`, `search_value = val / CAND_REN_SCALE`), determine if `V3_REND` says exit to Normal, add 1 `CandMode::Normal` (from `normal` at full nodes if exiting else `V3_CAND_ABORT_NODES`), call `fill_all_plain`, set `rule` to `Ren` (or `Normal` if `V3_REND` exited).
    - **In `Mode::Stack`**: first check `V3_DEADMAX` (if broken -> transition to `Mode::Normal` and fall into Normal branch) and `self.sp >= self.max_pieces` (if reached -> transition to `Mode::Ren` and run `ren_move`). Otherwise:
      - Run `self.stack` search ONCE (updating `st_h0/st_hc/st_g0/plan/fire_now/pdiag/strict_fail/seed` just like production; reuse `bg_stack` if available). Extract top `K_stack` (4) `CandMode::Stack` candidates with `CAND_STACK_SCALE`.
      - Evaluate production rule decision (`V3_SABORT`, `V3_SURV=2` / `V3_SURV=1`, `V3_ABORT`, `plan.fire_now`, `V3_STRICT`):
        - If `V3_SURV=2` triggers (`surv_fire == true`), mark EVERY `CandMode::Stack` candidate's `dies = true` so the safety gate NEVER overrides a survival fire, and set `rule_mode = CandMode::Fire`!
      - Append `CandMode::Fire` (`cand_ren_move`, `CAND_REN_SCALE`) and `CandMode::Abort` (1 Normal move: full nodes if `rule_mode == Abort`, else `V3_CAND_ABORT_NODES`). Do NOT append `CandMode::Normal`!
      - Call `fill_all_plain`, set `rule` to the first candidate matching `rule_mode`.
    - **In `Mode::Normal` or `Mode::Done`**:
      - Evaluate `rule_start` (using the exact `V3_TRIG` / `V3_TMODEL` / `V3_PRED` / `V3_SVETO` logic; `Mode::Done` never starts).
      - Run `self.normal` ONCE directly (NO clone of `CcStyleBot`! Keep `cc.keep` updated! Use `spec` if provided, respecting `timed` and `self.wake_allow`). Extract `normal_cands` from `cc.keep` with `m_prod` at index 0. (If `scope == "mode"`, keep only `normal_cands[0]`!)
      - If `self.mode == Mode::Normal && scope != "normal"`:
        - Compute `StartStack` search (full `self.stack.nodes` if `rule_start`, else `V3_CAND_STACK_NODES`), append top 2 `CandMode::StartStack` with `CAND_STACK_SCALE`.
        - Call `pc_plan = crate::pc::plan_now(v.me, v.now)`. If `Some(pl)`, append 1 `CandMode::Pc` via `move_cand` (`search_value = 1.0 / pl.pieces.max(1) as f32`).
      - If `V3_VNET_WAIT == "1"` or `self.wake_ctx.is_some()`: run turn/wake waits.
      - Call `fill_all_plain` over all candidates (preserving wait candidates' own `confirm_by_lock`/`opp_wait_attack`).
      - `rule` = index of first `CandMode::StartStack` if `rule_start` else `0`.
    - Build `tools = self.encode_tools_with_pc(v, wake_feat, pc_plan.as_ref())`.
    - Call `let idx = self.chooser.as_mut().and_then(|c| c.choose_candidate(v, &tools, self.n, &cands, rule)).unwrap_or(rule);`.
    - Apply `cands[idx]` via `apply_candidate` (setting `self.picked_wait = cands[idx].1.plan.clone()`). Return directly — NEVER fall through to re-search!
- In `choose_paced`: for `Mode::Stack`, if `self.chooser.as_ref().map_or(false, |c| c.wants_candidates())`, route through `self.choose_impl_mode(v, None, None, true)` so paced/native are consistent.
- Add `pub fn record_candidates(&self, v: &View, mode_before: Mode, well_before: i32, chosen_mv: &Move, chosen_mode: CandMode, k_normal: usize, include_waits: bool) -> (Vec<Cand>, u32)` (does NOT mutate `self`!):
  - Builds the exact same candidate list as `choose_with_candidates` for `mode_before`:
    - `Mode::Normal` / `Mode::Done`: reuses `self.normal`'s retained `cc.keep` tree if its root board & current piece match `v.me` (ZERO duplicate Normal search!), else runs a fresh Normal search at `V3_CAND_ABORT_NODES` (6000); appends top 2 `StartStack` (`V3_CAND_STACK_NODES`, 6000) and `Pc` (`pc::plan_now`) and optional waits; calls `fill_all_plain`.
    - `Mode::Stack`: builds top 4 `Stack` (`V3_CAND_STACK_NODES`, 6000) + `Fire` + `Abort` (`V3_CAND_ABORT_NODES`, 6000) + `fill_all_plain`.
    - `Mode::Ren`: builds `Ren` + 1 `Normal` (`cc.keep` if matching else `V3_CAND_ABORT_NODES`, 6000) + `fill_all_plain`.
  - Finds `chosen` matching `c.0 == *chosen_mv && c.1.mode == chosen_mode && c.1.plan.is_none()`. If not found (e.g. light stack search picked slightly different move than 30k), inserts `move_cand` for `(chosen_mv, chosen_mode)` and runs `fill_all_plain`, returning its index so `chosen` is always valid (`< cands.len()`).
- Keep `Switch::candidates(&mut self, v: &View)` updated to use the clean mode-appropriate logic (no `CandMode::Normal` in `Mode::Stack`, `fill_all_plain` called, `CandMode::Pc` included, scaled `search_value`).

3.4 `bench/src/chooser.rs`
- `random_weights_bytes(seed)` delegates to `v3core::vnet::random_v3_bytes(seed)`.
- Add fields to `VNetChooser`: `pol_w: f32` (`V3_VNET_POL_W`, default `0.0`), `max_dloss: f32` (`V3_VNET_MAX_DLOSS`, default `0.02`).
- `pub struct CandEval { pub score: f32, pub wdl: [f32; 3], pub log_pi: f32 }`
- `pub fn eval_cands(&mut self, v: &View, tools: &Tools, cands: &[Cand]) -> Vec<CandEval>`:
  - Calls `encode_state(v.me, v.opp, v.now, tools, &mut st)` (REAL `tools`!).
  - Computes `log_softmax` over `o.logit` for all candidates.
  - `score = p[0] - self.lambda * p[2] + self.pol_w * log_pi[i]`.
- Keep `pub fn scores(&mut self, v: &View, tools: &Tools, cands: &[Cand]) -> Vec<f32>` returning `eval_cands(...).iter().map(|e| e.score)`.
- In `pick(&mut self, v: &View, tools: &Tools, _n: u32, cands: &[Cand], rule: usize) -> usize`:
  - Safety gate 1: if any candidate has `!dies`, disqualify all `dies` candidates.
  - Safety gate 2: if `!cands[rule].1.dies`, disqualify any candidate `i != rule` with `evals[i].wdl[2] > evals[rule].wdl[2] + self.max_dloss`.
  - Pick highest `score` among eligible; override `rule` only if `b != rule && evals[b].score > evals[rule].score + self.eps`.

3.5 `bench/src/pool.rs`
- Add `"switch"` arm in `pool::make(tail)` (and add `make_prod_switch()`): builds production `Switch` (`make_switch(&prod_spec(), 600, 99, None, max_h)`) and explicitly sets `sw.chooser = None;` so `V3_VNET` NEVER leaks onto the benchmark opponent!

4. TESTS THAT MUST PASS
Run `cargo test --release -p bench --lib --no-default-features` and `cargo test --release -p v3core`.
Mandatory new/updated unit tests:
1. `chooser::tests::safety_gate_and_eps`: covers `dies`, `eps`, `max_dloss` loss-rate guard, and `pol_w` contribution.
2. `chooser::tests::switch_vnet_eps_huge_matches_production_and_picks_legal`: covers Normal AND Stack AND Ren turns with `eps=1e6` matching production, AND checks that in `Mode::Ren` with `eps=1e6` it NEVER drops to `Mode::Normal`.
3. `chooser::tests::wake_action_passes_real_wake_feat`: spy `ModeChooser` captures `Tools` inside `Switch::wake_action` and asserts `tools.wake.woken == true` and `tools.ren_filled == true`.
4. `chooser::tests::surv2_is_not_bypassed_by_vnet`: constructs a high Stack position where `V3_SURV=2` triggers and a chooser that tries to force `CandMode::Stack` — verifies `Stack` candidates have `dies == true` and `VNetChooser` selects `Fire` instead.
5. `chooser::tests::tools_populated_with_fc_and_pc`: verifies `Switch::encode_tools` fills nonzero `fc_lines` on a threatened position, `opp_burst > 0` on a 4-wide opponent, and `pc_ok == true, pc_pieces > 0` + `CandMode::Pc` candidate on a PC-able board.
6. `waitcand::tests::fill_plain_runs_without_waits`: verifies `opp_wait_attack > 0` on plain Normal candidates when no waits exist.
7. `pool::tests::pool_switch_ignores_vnet_env`: sets `V3_VNET` to a temp random `.az` file, constructs `pool:switch`, asserts `sw.chooser.is_none()`.
8. `cands::tests::record_candidates_covers_all_modes_without_mutating`: verifies `Switch::record_candidates` works for Normal, StartStack, Stack, Fire, Abort, Ren without mutating `Switch` and returns valid `chosen < cands.len()`.

5. MEASUREMENTS
- Measure wall-clock time of 10 games of `Switch` (30k nodes, production env) WITHOUT `V3_VNET` vs WITH `V3_VNET=<random v3 .az>` (`V3_VNET_EPS=1e6`, `V3_VNET_WAIT=0`) to verify overhead is <= 25% (no 2–3x redundant search!).
- Verify `swfixed` (run 5 fixed games before and after on production env) produces identical move hashes.

6. WHAT `results.md` MUST CONTAIN
- All test results (`v3core` and `bench --lib --no-default-features`).
- Exact timing comparison (production vs `V3_VNET` with `eps=1e6`, overhead %).
- Confirmation of `swfixed` move-hash identity.
- Exact public signatures of `Switch::encode_tools`, `Switch::record_candidates`, and `ModeChooser::choose_candidate` (for P7/P8).
```

---

### P6 — Integration 2 ＋ Gate G2（`CLAUDE`）
- **depends-on**: P5
- **parallel-safe with**: なし
- **worker**: **CLAUDE**（目安 25 分）
- **実施内容**：
  1. P5 をリポジトリへ統合（`bench/src/{lib,chooser,cands,waitcand,pool}.rs`、および `modeplay.rs` / `actor.rs` に `ModeChooser` シグネチャ変更の影響があれば 1 行調整）。
  2. **Gate G2（下記 §3）を実行**：`cargo test --release -p bench --lib --no-default-features`、本番 `swfixed 20 2000 8` の全 20 試合ハッシュ完全一致、`V3_VNET` オン時のオーバーヘッド実測（$\le 25\%$）、`pool:switch` 隔離確認。コミットして Wave 3（P7‖P8）を起動。

---

### P7 — `bench/src/bin/actor.rs` 刷新（Phase 1 高品質シャード収集器）
- **depends-on**: P6
- **parallel-safe with**: P8
- **worker**: DeepSeek（目安 45–60 分）

```text
BRIEF: P7 — Rewrite bench/src/bin/actor.rs for clean sharded Phase-1 data collection (azd v2)

1. GOAL
Fix every data-collection bug in `bench/src/bin/actor.rs` (`neon1` #5/#6/#7):
1. Record ALL modes (`Normal`, `Stack`, `Ren`) using `Switch::encode_tools` and `Switch::record_candidates` — exact train/inference parity, zero empty stubs, zero dropped StartStack turns.
2. Record BOTH sides in `SelfPlay` games (side 0 full candidates; side 1 state-only `n_cands = 0` with `FLAG_OPP_SIDE` — doubles $V(s)$ data at ~0% extra search cost and balances W/L).
3. Disable destructive random-wake forced waits by default (`--force-wait-prob 0.0`) and disable forced starts by default (`--force-prob 0.0`) for pure on-policy Phase-1 $V(s)$ collection; when forcing IS enabled, fix the `ban_until` collision (draw `forced_n` strictly AFTER `ban_until` expires, and never double-increment `sw.n`).
4. Write sharded `.azd` FORMAT_VERSION = 2 files (`shard_0000.azd`, default `--shard-games 100`, deterministic game order inside each shard, resumable by skipping already-written complete shards!) with `game_id`, `FLAG_CENSORED_20S/30S`, exact `attack_at_t`, and `policy_target_masked` (ONLY plain `CandMode::Normal && WaitKind::None` candidates share search-value softmax; waits and non-Normal modes get `POLICY_MASK = -1.0`).
5. Opponent mix (respecting Fixed Rule 5: ZERO PC opponents!): `SelfPlay 40%` (`Switch`), `ProdOpp 20%` (`pool:prod`), `Attack 25%` (`pool:atk`), `OpenRen 15%` (`pool:openren`).
6. Production-env safety guard: fail fast unless `V3_PLAN=1`, `V3_RETRIG=1`, `V3_PRED`, `V3_SURV=2`, `V3_TIMECAP` are set (overrideable only via `--allow-bare-env` for unit/smoke tests).

2. FILES TO COPY INTO THE JOB FOLDER (paths relative to ai-v3/)
- Cargo.toml
- Cargo.lock (if present)
- core/ (post-P6)
- ds-pcfind/
- ds-stall-algo/
- bench/ (post-P6)
- runs/tune5/theta_snap_0850.json
- models/oracle_pred_r1.txt
- models/abort_a1.txt
- runs/long1/env.sh

3. EXACT CHANGES (`bench/src/bin/actor.rs`)
- CLI:
  `actor <games> <threads> <seed0> <out_dir> [options]`
  Options:
  - `--me <spec>` (default env `ME` or `own30#theta=runs/tune5/theta_snap_0850.json;ren=20`)
  - `--opp-prod <spec>` (default `pool:prod`)
  - `--opp-attack <spec>` (default `pool:atk`)
  - `--shard-games <N>` (default `100`): write `<out_dir>/shard_<idx:04>.azd` per chunk of `N` games (atomic write via `.tmp` + rename so interrupted runs leave no corrupt shards; skip shard if final `.azd` already exists unless `--overwrite`).
  - `--normal-stride <N>` (default `4`), `--stack-stride <N>` (default `2`), `--ren-stride <N>` (default `3`), `--opp-stride <N>` (default `4`, state-only on SelfPlay side 1; `0` disables side-1 recording).
  - `--cands <K>` (default `8`, matching `CAND_K` in inference!).
  - `--ban-prob <f32>` (default `0.30`), `--ban-min-ms <u32>` (default `0`), `--ban-max-ms <u32>` (default `20000`).
  - `--force-prob <f32>` (default `0.0`), `--force-wait-prob <f32>` (default `0.0`), `--force-min <u32>` (default `6`), `--force-max <u32>` (default `60`).
  - `--wait-cands` (bool flag, default `false` — keeps Phase 1 fast without `stall_routes`).
  - `--allow-bare-env` (bool flag, default `false`).
- Environment guard: when `!a.allow_bare_env`, verify `V3_PLAN == "1"`, `V3_RETRIG` is set, `V3_PRED` is set, `V3_SURV == "2"`, and `V3_TIMECAP` is set; if any is missing, print exact missing vars to stderr and exit 2.
- Recording flow in `ActorBot` (Side 0):
  - Per-game deterministic random phase `phase = rng.below(stride)` so stride sampling does not alias onto bag parity.
  - Before `self.sw.choose(v)`: capture `dec = self.sw.n`, `mode_before = self.sw.mode`, `well_before = self.sw.stack.w.st_well as i32`, `sp_before = self.sw.sp`, `tools_before = self.sw.encode_tools(v, Default::default())`, `atk_before = (v.me.attack_total, v.opp.attack_total)`.
  - Call `let m = self.sw.choose(v)?;` (100% untouched production Switch; NEVER install `VNetChooser` on actor when `V3_VNET` is unset, and explicitly ensure `actor` runs the specified policy!).
  - Determine `mode_after = self.sw.mode` and `chosen_cmode` from `(mode_before, mode_after)`:
    - `(Normal | Done, Normal | Done)` -> `CandMode::Normal`
    - `(Normal, Stack)` -> `CandMode::StartStack`
    - `(Stack, Stack)` -> `CandMode::Stack`
    - `(Stack, Ren)` -> `CandMode::Fire`
    - `(Stack, Normal | Done)` -> `CandMode::Abort`
    - `(Ren, Ren)` -> `CandMode::Ren`
    - `(Ren, Normal | Done)` -> `CandMode::Normal`
  - Record decision if:
    - `mode_before != mode_after` (ALWAYS record every mode transition: `StartStack`, `Fire`, `Abort`, `Ren-end`! High-value sparse events!), OR
    - `mode_before == Mode::Normal && (dec + phase) % normal_stride == 0`, OR
    - `mode_before == Mode::Stack && (sp_before + phase) % stack_stride == 0`, OR
    - `mode_before == Mode::Ren && (dec + phase) % ren_stride == 0`.
  - When recording:
    - Encode `state` with `tools_before`.
    - Call `self.sw.record_candidates(v, mode_before, well_before, &m, chosen_cmode, self.k_cands, self.wait_cands)` -> `(list, chosen_idx)`.
    - Compute `policy = azdata::policy_target_masked(&sv, &mask)` where `mask[i] = list[i].1.mode == CandMode::Normal && list[i].1.wait == WaitKind::None`.
    - Push pending `(Record { game_id, ..., cand_wdl: Vec::new() }, atk_before)`.
- Recording flow in `OppStateRecorder` (Side 1, used on `Mix::SelfPlay` when `opp_stride > 0`):
  - Wraps the side-1 `Switch`, before `sw.choose(v)` captures `tools = sw.encode_tools(v, Default::default())` and `atk_before = (v.me.attack_total, v.opp.attack_total)` every `opp_stride` decisions (with random phase), pushes a state-only `Record { n_cands: 0, chosen: CHOSEN_NONE, flags: FLAG_OPP_SIDE, game_id, cands: vec![], policy: vec![], cand_wdl: vec![], ... }`.
- Post-game labeling:
  - For every side-0 and side-1 record, call `azdata::labels_from_timeline_at(tl, side, rec.t_ms, r.time_ms, r.winner, Some(atk_before))`.
  - Set `rec.result = lab.result; rec.aux = lab.aux;`.
  - Set `FLAG_CENSORED_20S` if `lab.censored_20s`, `FLAG_CENSORED_30S` if `lab.censored_30s`.
  - Set `FLAG_OPENING_BAN`, `FLAG_BEFORE_FORCE`, `FLAG_LABEL_VALID` cleanly.
- Sharded execution:
  - Process games in shard blocks (`shard_id = 0..(games + shard_games - 1) / shard_games`). Within each shard, run the shard's games in parallel across `--threads`, collect per-game `Vec<Record>` in deterministic `game_id` order, write atomically to `shard_{shard_id:04}.azd` via `.tmp` + `rename`.
- End-of-run summary printed to stdout:
  - Games, W/L/D, avg game time (s), wall time (s), games/min, records total / valid / side0 / side1(state-only), mode counts (Normal / StartStack / Stack / Fire / Abort / Ren), valid rate %, `CHOSEN_NONE` count (MUST be 0 on side0!), `censored_20s` %, mix counts (`self/prod/attack/openren`).

4. TESTS THAT MUST PASS
Run `cargo test --release -p bench --bin actor --no-default-features`:
1. `game_setup_is_deterministic_and_matches_mix`: checks 40/20/25/15 mix proportions over 1000 games, ban_prob, zero PC opponents.
2. `env_guard_rejects_missing_vars`: verifies production env guard catches missing vars.
3. `smoke_2_games_records_all_modes_and_both_sides`: runs 2 tiny games (`own1`, `--allow-bare-env`, `V3_TIMECAP=15000`, `V3_RETRIG=1`, forced start on game 1) writing a shard `.azd`, reads it back and verifies: header is `FORMAT_VERSION=2, ENCODE_VERSION=5`, zero `CHOSEN_NONE` among `n_cands > 0` records, state-only `FLAG_OPP_SIDE` records present, all non-Normal candidates have `policy == -1.0`, plain Normal policies sum to `1.0` (when >= 2 plain Normal), and `game_id` matches.
4. `shard_resume_skips_existing_and_is_deterministic`: verifies re-running skips existing shards and identical seeds produce byte-identical shard files.

5. MEASUREMENTS
- Run a 10-game timing check under production `runs/long1/env.sh` (`own30`, 4 threads, `--shard-games 10`, `--force-prob 0.0`, `--force-wait-prob 0.0`) to measure wall seconds/game, records/game, mode breakdown, shard size (MB/10 games), and verify zero `CHOSEN_NONE`.

6. WHAT `results.md` MUST CONTAIN
- All 4 unit test results.
- 10-game production-env measurement table: wall time, sec/game, MB/1000 games projection, records/game, valid %, mode counts, W/D/L, `CHOSEN_NONE` count.
- Exact CLI command verified.
```

---

### P8 — `bench/src/bin/modefork.rs`（$V(s_T)$ 葉評価つき分岐オペレータ＋再現性ベンチマーク）
- **depends-on**: P6
- **parallel-safe with**: P7
- **worker**: DeepSeek（目安 55–70 分）

```text
BRIEF: P8 — Leaf-bootstrapped fork operator (bench/src/bin/modefork.rs) with V(s_T) leaf eval & reproducibility check

1. GOAL
Build the Phase-2 improvement operator (`bench/src/bin/modefork.rs`, superseding `modeplay.rs`) that fixes every flaw in `neon1` §2:
1. Clones `MatchState` (never replays from `t=0`) and performs an IMMEDIATE synchronized CRN redraw on the cloned `MatchState` BEFORE candidates diverge (eliminating the `seen.len()` / empty-hold CRN desync bug in `game.rs:343`).
2. Evaluates ONLY high-leverage decisions (NO top-4 Normal move rollouts!):
   - `normal_start`: `Normal` (top move) vs `StartStack` (top move) [and `Pc` if `pc::plan_now` exists!]
   - `stack_step`: `Stack` (keep stacking) vs `Fire` (start REN) vs `Abort` (back to Normal)
3. Uses short horizon (default `--horizon-ms 15000`) and fast rollout node budget (`--rollout-nodes 6000`) with **leaf evaluation $V(s_T)$** (`VNet::eval_state` on the terminal `View` + `Switch::encode_tools` when neither player died before `t + horizon_ms`!). When `--vnet` is omitted, falls back to draw `(0, 1, 0)` for smoke tests.
4. Produces continuous soft WDL targets `cand_wdl[i] = mean_k y^(k)(s, a_i)` (`[pW, pD, pL]`) and soft Boltzmann policy targets `softmax(S / tau)` (where `S = pW - lambda * pL`, default `lambda=3.0, tau=0.15`, masked `-1.0` for non-forked candidates) — NO winner's-curse 1-hot argmax!
5. Writes `.azd` FORMAT_VERSION = 2 shards with `FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL`, AND supports `--agree` 2-pass reproducibility testing printing **Pearson r**, **Spearman rho**, **top-1 agreement %** (overall and on margin `|dS| > 0.05`), leaf-eval %, and core-seconds/position!

2. FILES TO COPY INTO THE JOB FOLDER (paths relative to ai-v3/)
- Cargo.toml
- Cargo.lock (if present)
- core/ (post-P6)
- ds-pcfind/
- ds-stall-algo/
- bench/ (post-P6)
- runs/tune5/theta_snap_0850.json
- models/oracle_pred_r1.txt
- models/abort_a1.txt
- runs/long1/env.sh

3. EXACT DESIGN (`bench/src/bin/modefork.rs`)
- CLI:
  `modefork <games> <threads> <seed0> <out_dir> [options]`
  Options:
  - `--me <spec>` (default env `ME` or `own30#theta=runs/tune5/theta_snap_0850.json;ren=20`)
  - `--opp <spec>` (default `pool:switch`, also supports `mix` cycling `pool:switch` 40% / `pool:prod` 20% / `pool:atk` 25% / `pool:openren` 15%)
  - `--vnet <path.az>` (optional; when given, loaded ONCE into `Arc<VNet>` and shared across threads for leaf evaluation `eval_state`!)
  - `--k <u32>` (default `4`: common-random-number futures per option)
  - `--horizon-ms <u32>` (default `15000`)
  - `--rollout-nodes <usize>` (default `6000`: node cap applied to both bots inside forked rollouts for 4-5x speedup)
  - `--max-per-game <usize>` (default `4`: up to 2 `normal_start` + 2 `stack_step` positions sampled per game)
  - `--kinds <both|normal|stack>` (default `both`)
  - `--lambda <f32>` (default `3.0`), `--tau <f32>` (default `0.15`)
  - `--agree` (flag: run 2 independent chance passes `pass 0` and `pass 1` on every sampled position and print full reproducibility statistics!)
  - `--shard-games <usize>` (default `50`)
  - `--allow-bare-env` (flag, default `false`, same env guard as `actor.rs`)
- Synchronized CRN redraw function `redraw_now(st: &mut MatchState, chance_seed: u64)`:
  - Immediately runs the exact synchronized bag redraw from `game.rs:343-349` (leader = side with larger `seen.len()`, `redraw` with `chance_seed ^ 0x51AF_F1E0` and `chance_seed ^ 0x9E37_79B9`, copy leader's bag + `pre` to follower, reset `st.rng = Rng::new(chance_seed ^ 0x5EED_6A5B)`, set `st.reseed = None`).
  - Called on the cloned `MatchState` BEFORE the forced candidate move is played, guaranteeing 100% synchronized hidden pieces & garbage holes across ALL options regardless of empty-hold!
- Position sampling from a game:
  - Play the main game step-by-step (pausing at decision windows, reusing prefix `Pre = (bots, MatchState)` as in `abortfork.rs` so prefix is NEVER replayed from `t=0`!).
  - Sample up to `max_per_game` high-leverage decisions of side 0 (or alternating side `g % 2`):
    - `normal_start`: in `Mode::Normal` at `t >= 5000` (spaced >= 12 decisions apart), where a valid `StartStack` candidate exists (and include `Pc` if `pc::plan_now` returns `Some`).
    - `stack_step`: in `Mode::Stack` at `sp >= 2` (spaced >= 3 stack pieces apart), forking `Stack` vs `Fire` vs `Abort`.
- Forking each option at a sampled position `(pre, dec, t, side)`:
  - Build the EXACT candidate list `cands` using `sw.candidates(&v)` (matching inference, with `V3_VNET_WAIT=0`) and `tools = sw.encode_tools(&v, Default::default())`, `state = encode_state(...)`.
  - Select the representative candidate index for each forked option:
    - `normal_start`: first `CandMode::Normal`, first `CandMode::StartStack`, and (if present) first `CandMode::Pc`.
    - `stack_step`: first `CandMode::Stack`, first `CandMode::Fire`, first `CandMode::Abort`.
  - For each future `f in 0..K`:
    - `cs = chance_seed(pass_base, game_seed, dec, f)` (independent of option!).
    - For each forked candidate index `ci`:
      - Clone `bots` and `st`; call `redraw_now(&mut st, cs)`.
      - Cap rollout node budgets of both bots to `--rollout-nodes` (normal/stack/renner nodes on `Switch`, `nodes` on `CcStyleBot`).
      - Install a one-shot `ForceCand { dec, cand_idx: ci }` (or force `(mv, cmode)` via `ModeChooser` `choose_candidate` at exact decision `dec` ONLY, reverting to production rules immediately afterward!).
        - IMPORTANT: on the forked `Switch`, ensure `V3_VNET` is NOT overriding rules during the rollout (unless explicitly requested later), so `ForceCand` returns `Some(ci)` at `n == dec` and `None` (production rules) at all `n > dec`!
        - For `normal_start` / `Normal` option: also temporarily add `dec` to `skip_at` (or suppress `StartStack` at `dec` and `dec+1`? Only at `dec` so "keep Normal here" actually plays Normal at `dec`!).
      - Run `match_run(&mut bots, &cfg_cap, &mut st, None)` with `time_cap_ms = cfg.time_cap_ms.min(t + horizon_ms)`.
      - Compute rollout WDL `y = [pW, pD, pL]`:
        - If `r.winner == Some(side)` -> `[1.0, 0.0, 0.0]`
        - Else if `r.winner == Some(1 - side)` -> `[0.0, 0.0, 1.0]`
        - Else (reached horizon alive — leaf!):
          - If `vnet` is `Some(net)`: build leaf `View` at `t_leaf = r.time_ms`, build `leaf_tools = sw.encode_tools(&leaf_view, Default::default())`, encode `leaf_state`, call `so = net.eval_state(&leaf_state, &mut scratch)`, `y = v3core::vnet::wdl_probs(&so.v_wdl)`!
          - Else: `[0.0, 1.0, 0.0]`.
  - Average `y` over `K` futures -> `cand_wdl[3*ci..3*ci+3]`; set all non-forked candidates' `cand_wdl` to `[-1.0, -1.0, -1.0]`.
  - Compute `S_ci = pW - lambda * pL` for forked candidates, Boltzmann `policy[ci] = softmax(S / tau)` over forked candidates ONLY, and `POLICY_MASK = -1.0` for all non-forked candidates.
  - Write `Record` with `flags = FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL`, `chosen = argmax(S)` (for diagnostics only; trainer uses `cand_wdl`), `result = 0`, `aux = [0.0; 3]` (or actual main-game labels from `tl` if available, better: set `FLAG_CENSORED_20S | FLAG_CENSORED_30S` if main-game aux not attached, OR attach main-game labels from the main game timeline! Attaching `result` & `aux` from the main game isn't needed if `modefork` records have a dedicated flag or we keep `result` valid by finishing main game; simplest & cleanest: finish the main game with `tl = Some(Vec::new())` OR simply run prefix-only and add `FLAG_FORK_ONLY`? Wait: `az_train.py` trains `v_wdl` on ALL `FLAG_LABEL_VALID` records! So if we finish the main game (we already play it anyway to collect multiple positions!) and attach exact `labels_from_timeline_at` to `result` & `aux`, then EVERY fork record ALSO has exact unbiased `result` & `aux`!).
- `--agree` mode output:
  - For each kind (`normal_start`, `stack_step`, `pc`):
    - Number of positions, leaf-eval fraction %, core-seconds/position.
    - **Pearson r** and **Spearman rho** of pairwise advantage `dS = S(opt_1) - S(opt_0)` (and for 3-way `stack_step`: flattened `[S(fire)-S(stack), S(abort)-S(stack)]`) between pass 0 and pass 1.
    - **Top-1 agreement %** (all positions AND filtered to `|max S - second S| >= 0.05` on pass 0).

4. TESTS THAT MUST PASS
Run `cargo test --release -p bench --bin modefork --no-default-features`:
1. `redraw_now_synchronizes_both_players_and_is_deterministic`: verifies two cloned states with different moves get identical piece streams after `redraw_now`.
2. `boltzmann_policy_and_cand_wdl_masking`: verifies non-forked candidates get `policy == -1.0` and `cand_wdl == [-1,-1,-1]`, forked candidates sum to `1.0` in `policy` and each `cand_wdl` sums to `1.0`.
3. `pearson_and_spearman_math`: checks exact correlation formulas on known vectors.
4. `smoke_fork_with_random_vnet_writes_valid_azd_v2`: runs 2 tiny games (`own1`, `--rollout-nodes 500`, `--horizon-ms 2000`, `--k 2`, `--agree`, `--allow-bare-env`, temp `random_v3_bytes(1)` `.az` file), verifies leaf evaluations ran (`leaf_rate > 0`), `.azd` v2 shard passes format checks, and re-running gives bit-identical results.

5. MEASUREMENTS
- Run a 6-position timing smoke test with `random_v3_bytes(1)` under production `runs/long1/env.sh` (`--me own30...`, `--rollout-nodes 6000`, `--horizon-ms 15000`, `--k 4`, `--agree`, 4 threads) and report exact core-seconds/position and leaf-eval %.

6. WHAT `results.md` MUST CONTAIN
- All 4 unit test results.
- 6-position production-env timing measurement (core-s/position, wall time, leaf-eval %, memory).
- Exact CLI command for the 11:25 reproducibility test (60–100 positions with trained Phase-1 `V(s)` model).
```

---

### P9 — Integration 3 → 200 試合パイロット → Phase 1 収集（4,000 試合）→ 初回 $V(s)$ 学習＆検証 → `modefork --agree` 再現性検証（`CLAUDE`）
- **depends-on**: P7, P8
- **parallel-safe with**: なし
- **worker**: **CLAUDE**（目安 07:45 – 12:00）
- **実施手順（厳密順守）**：
  1. **07:45–08:10（Integration 3 ＋ Gate G3）**：P7・P8 を統合、ビルド・単体テスト・20 試合スモーク収集 → `az_data.py` 監査 → RTX 5060 で 1 epoch エンドツーエンド学習 → `azcheck check` → `modefork` 4 局面スモークを確認しコミット。
  2. **08:10–08:20（200 試合パイロット ＋ Gate G4）**：§4 のコマンドで 200 試合を収集し、§4 の全チェック項目を機械検証。**1 項目でも落ちたら即停止して Neon に報告**。
  3. **08:20–10:50（Phase 1 本収集、4,000 試合）**：200 試合パイロットが全項目通過したら、同じ出力ディレクトリで 4,000 試合（40 シャード × 100 試合、16 スレッドで約 2.5 時間）まで継続収集。
  4. **10:50–11:25（RTX 5060 GPU 学習＆オフライン比較）**：
     - 既定 **`conv2d`**（`(16,24,16)`, `pool=(4,5)`, `hs=128, hc=64, hj=64`）を 15 epoch 学習（`--batch 256 --lr 1e-3 --wdl-weight 1.0 --aux-weight 0.5 --q-weight 1.0 --pol-weight 0.0 --val-mod 10`）→ `models/az/v1_conv2d.az`。
     - アブレーション **`conv1d`**（`c1=24, c2=24, hs=128, hc=64, hj=64`）を同一データ・同一分割で 15 epoch 学習 → `models/az/v1_conv1d.az`。
     - 両方を `train/az_eval.py` と `azcheck check` / `azcheck speed` で評価し、**定数ベースライン・線形特徴ベースライン・`conv2d` vs `conv1d`** を比較表にする。
  5. **11:25–11:55（`modefork --agree` 再現性検証）**：
     - 上記で検証損失が最良だった `.az` モデルを `--vnet` に渡し、`modefork` で **100 局面目標（50 試合 × `--max-per-game 4`, `--k 4`, `--horizon-ms 15000`, `--rollout-nodes 6000`, `--agree`, 16 スレッド）** を実行し、`normal_start`・`stack_step` の Pearson $r$・Spearman $\rho$・トップ 1 一致率・局面あたりコア秒を計測（**注意**：マッチ A/B ベンチは今夜回さない。802 試合セットは絶対禁止）。
  6. **11:55–12:00**：全結果をまとめて Neon の最終レビューへ提出。

---

## 3. Acceptance gates（パッケージ間の具体的な合否基準）

### Gate G1（P4 後、Wave 2 着手前）
- [ ] `cargo test --release -p v3core` **全テスト通過**（`azdata::tests::python_reads_same_numbers` の v2 Rust↔Python FNV-1a ハッシュ完全一致を含む）。
- [ ] `cargo run --release -p v3core --example fixed20` のハッシュが **`f83d975e9f8678d9`** と 1 文字違わず一致。
- [ ] `models/az/layout.json` が `ENCODE_VERSION: 5, STATE: 780, CAND: 299, CAND_MODES: 7` に更新済み。
- [ ] `azcheck check models/az/selftest.az models/az/selftest.io models/az/selftest2d.az models/az/selftest2d.io` が `state_max_diff <= 1e-5` かつ `cand_max_diff <= 1e-5` で通過。
- [ ] `azcheck speed models/az/selftest2d.az 32` が **`eval_state <= 0.20 ms`** かつ **`eval(32 cands) <= 4.0 ms`**、`64 cands <= 8.0 ms`、パラメータ数 `<= 170,000`。
- [ ] `py -3.11 -m unittest train/test_az_pipeline.py` および `runs/az/test_gate_and_eval.py` が **全件通過**（特に `test_masked_policy_zero_grad == 0.0` と `test_chosen_only_q_loss_zero_grad_unchosen == 0.0`）。
- [ ] RTX 5060 GPU で `py -3.11 train/az_train.py --device cuda` スモーク学習が完走し、エクスポートした `.az` が `azcheck check` を `<= 1e-5` で通過。

### Gate G2（P6 後、Wave 3 着手前）
- [ ] `cargo test --release -p bench --lib --no-default-features` **全テスト通過**（P5 の新設 8 テスト含む）。
- [ ] 本番環境（`runs/long1/env.sh`、`V3_VNET` 未設定）で `swfixed 20 2000 8` を P5 適用前後で比較し、**20/20 試合のムーブハッシュが完全一致**。
- [ ] `V3_VNET=<random v3 .az> V3_VNET_EPS=1000000 V3_VNET_WAIT=0` での 10 試合実行時間が、本番単独比 **オーバーヘッド $+25\%$ 以内**（旧バグの 2〜3 倍増が消滅していること）。
- [ ] `V3_SURV=2` 非迂回テスト・`wake_action` 実 `WakeFeat` テスト・`pool:switch` の `V3_VNET` 隔離テストがすべて PASS。

### Gate G3（P9 冒頭、200 試合パイロット着手前）
- [ ] `cargo test --release -p bench --bin actor --bin modefork --no-default-features` 全通過。
- [ ] 20 試合スモーク収集（本番 env）→ `py -3.11 train/az_data.py` 監査で `CHOSEN_NONE == 0`（side 0）、`Normal / StartStack / Stack / Fire / Abort / Ren` がすべて非ゼロ、全非 Normal 候補の `policy == -1.0` を確認。
- [ ] その 20 試合データで `az_train.py --device cuda --epochs 2` → `azcheck check` $\le 10^{-5}$ → `az_eval.py` 完走 → `modefork --vnet <smoke.az> --agree` 4 局面完走。

### Gate G4（200 試合パイロット後、4,000 試合本収集への継続可否）
- §4 の全 8 項目を満たすこと（1 項目でも未達なら本収集を止めて Neon へ相談）。

### Gate G5（11:25 学習後・11:55 再現性テスト後の翌朝判定基準）
- **オフライン $V(s)$ 合格条件**：検証セット（400 試合分）で、最良モデルが **定数ベースライン・線形特徴ベースラインの双方**を `val_v_ce`（対数損失）・`val_v_brier`・`val_loss_auc`・`val_died20_auc` の全 4 指標で明確に上回り、`val_loss_auc >= 0.72`（理想 $\ge 0.78$）、キャリブレーション `ECE <= 0.03` であること。
- **分岐オペレータ合格条件（Phase 2 移行基準）**：`modefork --agree`（`K=4`, `15 s`, `6k` ノード）で、`normal_start`・`stack_step` それぞれ **Pearson $r \ge 0.65$**（マージン $|\Delta S| \ge 0.05$ の局面でトップ 1 一致率 $\ge 75\%$）、かつ局面あたり **$\le 15$ コア秒**。$r < 0.65$ の判断軸は Phase 2 投入前に $K$ または horizon を調整して再検証する（盲目投入しない）。

---

## 4. Data collection（今夜の actor 収集の承認条件・コマンド・200 試合チェック）

### 収集開始を承認する条件（すべて必須）
1. **Gate G1・G2・G3 が 100% 通過**し、そのコミットが切られていること。
2. 同時に走る重い CPU ジョブ（他の試合ベンチや `modefork`）が **0 本** であること。
3. 本番環境 [runs/long1/env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh) を必ず source した状態で起動すること（`actor` の env ガードを `--allow-bare-env` で外さないこと）。
4. まず **200 試合パイロット（2 シャード）** だけを実行し、下記 8 項目をすべて通過した場合のみ 4,000 試合まで継続すること。

### 正確な環境設定とコマンド
```bash
# ai-v3/ 直下で実行（Git Bash）
source runs/long1/env.sh
unset V3_VNET
export V3_CAND_EQ=1
export V3_CAND_STACK_NODES=6000
export V3_CAND_ABORT_NODES=6000

# Step A: 200 試合パイロット（約 6〜8 分）
./target/release/actor.exe 200 16 100000 data/az/r1_v5 \
  --me "$ME" \
  --opp-prod pool:prod \
  --opp-attack pool:atk \
  --shard-games 100 \
  --normal-stride 4 \
  --stack-stride 2 \
  --ren-stride 3 \
  --opp-stride 4 \
  --cands 8 \
  --ban-prob 0.30 --ban-min-ms 0 --ban-max-ms 20000 \
  --force-prob 0.0 --force-wait-prob 0.0

# パイロット監査（ここで下記 8 項目を全確認）
py -3.11 train/az_data.py data/az/r1_v5

# Step B: 8 項目すべて PASS した場合のみ 4,000 試合まで継続（既存 shard_0000..0001 は自動スキップ、約 2.3〜2.7 時間）
./target/release/actor.exe 4000 16 100000 data/az/r1_v5 \
  --me "$ME" \
  --opp-prod pool:prod \
  --opp-attack pool:atk \
  --shard-games 100 \
  --normal-stride 4 \
  --stack-stride 2 \
  --ren-stride 3 \
  --opp-stride 4 \
  --cands 8 \
  --ban-prob 0.30 --ban-min-ms 0 --ban-max-ms 20000 \
  --force-prob 0.0 --force-wait-prob 0.0
```
- **試合数**：今夜は **4,000 試合**（40 シャード × 100 試合、約 14 万〜18 万有効局面、ディスク容量 ~1.0–1.5 GB）。これで RTX 5060 での初回 $V(s)$ 学習・`conv2d vs conv1d` 比較・`modefork --agree` 検証までを 12:00 前に確実に完了させる（15,000 試合への拡張は 12:00 レビュー合格後）。

### 最初の 200 試合で継続前に必ずチェックする 8 項目（Gate G4）
1. **フォーマットと整合性**：`shard_0000.azd`, `shard_0001.azd` が `FORMAT_VERSION=2, ENCODE_VERSION=5, STATE=780, CAND=299, N_AUX=3` で、NaN/Inf が 0 件であること。
2. **有効ラベル率**：`FLAG_LABEL_VALID` の割合が **$\ge 80\%$**（強制なし・`ban-prob 0.30` なので大半が有効のはず。50% を切っていたら env か ban バグ）。
3. **モード網羅性**：`Normal`・`StartStack`・`Stack`・`Fire`・`Abort`・`Ren` がすべて記録されており、1 試合あたりの REN 開始回数（`StartStack` 記録数 / 200）が **0.5〜2.5 回/試合** の本番レンジに入っていること（0 回なら `V3_PRED` / `V3_RETRIG` 不発）。
4. **`chosen` と方策マスクの健全性**：`n_cands > 0` の全レコードで `CHOSEN_NONE == 0` であること。非 Normal 候補の `policy` が 100% `-1.0`（マスク済み）であり、有効な plain `Normal` 候補の `policy` 和が `1.0 ± 1e-4` であること。
5. **`Tools` 非ゼロ検証**：ランダム抽出した 500 局面で、`fc_lines > 0`、`ren_exp > 0`、`opp_burst > 0`、および `mode == 1/2` かつ `well1 > 0` のレコードが実際に非ゼロで入っていること（`Tools::default()` 再発防止）。
6. **両サイド記録と勝敗バランス**：`SelfPlay`（約 80 試合）で `FLAG_OPP_SIDE`（`n_cands == 0`）が記録されており、全体の勝敗が異常に偏っていないこと（本番対相手プールで極端な敗率 $> 35\%$ や引き分け率 $> 50\%$ がないこと）。
7. **`died20` 打ち切りと `max_ren60` の妥当性**：`FLAG_CENSORED_20S` が引き分け終盤のみに立っていること、`max_ren60 >= 5` のレコードが明確に存在すること（1 秒スナップショット取りこぼし修正の確認）。
8. **スループットとディスク見積り**：200 試合の wall 時間が **$\le 12$ 分**（4,000 試合が 11:00 までに確実に終わる速度、目安 $\le 2.5\text{ s/試合}$）、かつディスク消費が **$\le 120\text{ MB / 200 試合}$**（4,000 試合 $\le 2.4\text{ GB}$）であること。

---

## 5. Claude が Neon へ持ち帰ってレビューを受けるタイミングと資料

| タイミング | トリガー | Claude が持ち帰るべき資料（必須） | Neon の判断 |
|---|---|---|---|
| **Check 1（即時・異常時のみ）** | Gate G1 / G2 / G3 のいずれかが **1 回修正しても通らない**、または `swfixed` / `fixed20` ハッシュが 1 試合でもズレた場合 | 失敗ログ・該当 diff・原因仮説 | 設計変更または修正方針の指示 |
| **Check 2（~08:20、必須ゲート）** | **200 試合パイロット完了直後**（Gate G4 で 1 項目でも異常値・境界値が出た場合は必ず停止して相談。全 8 項目が余裕で PASS なら 4,000 試合へ自動継続してよいが、8 項目の数値サマリは必ずログに残す） | `az_data.py` サマリ、8 項目チェック表、200 試合の wall 時間と容量 | 4,000 試合本収集の Go / 調整指示 |
| **Check 3（~11:25、推奨中間報告）** | **4,000 試合の初回 $V(s)$ 学習（`conv2d` vs `conv1d`）＋ `az_eval.py` 完了直後**（`val_loss_auc < 0.72` またはベースライン未達なら `modefork` 前に必ず停止して相談） | `conv2d` / `conv1d` / 定数 / 線形ベースラインの比較表（CE, Brier, Loss AUC, died20 AUC, ECE, モード別精度）、`azcheck check` & `speed` 結果 | `conv2d` vs `conv1d` の採択、および `modefork --agree` に渡すモデルの確定 |
| **Check 4（~11:55、最終レビュー）** | **`modefork --agree` 再現性検証の完了時（または 12:00 到達時）** | ① 今夜の全コミット一覧と各ゲート結果、② 4,000 試合データ品質レポート、③ `V(s)` オフライン評価＆キャリブレーション表、④ `modefork --agree` の種類別 Pearson $r$・Spearman $\rho$・トップ 1 一致率・コア秒/局面 | 昼以降の **Phase 2（15k 試合拡張 ＋ Mode/PC 分岐 RL ループ ＋ ペアシードゲート投入）** の Go / No-Go と次ラウンド計画の決定 |
