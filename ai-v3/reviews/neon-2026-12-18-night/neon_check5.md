## 敵対的レビューと判定（Check 5）

### 判定：**条件付き GO（近地平スコア `--score near` + ロールアウト専用コスト制御で G6 再検証へ）**

前サイクルの G6（`--score wdl` + $H = 15\text{ s}$ + 葉評価 `v1_best.az`）が破綻した根本原因は明確である。AI 自対戦の中央試合長は ~210 s・お邪魔残段差の自己相関は $+10\text{ s}$ で `0.05`・$+30\text{ s}$ で `0.01`（[RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-18-night/human-data/RESULTS.md#L7-L12)）であり、`v1_best.az` の `v_wdl` は終局 20 秒超前で `loss AUC = 0.53–0.60` かつ定数ベースラインより `WDL_CE` が悪い過信ノイズになっている（[check4.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-18-night/check4.md#L33-L35)）。94% のロールアウトがこの過信ノイズを葉評価に使っていたため、真の候補差より大きいノイズが注入されていた。

したがって **「試合最終勝敗を葉ネットに聞くのをやめ、REN の影響が完結する近地平 $[t, t+H]$ の実測アウトカムで直接採点する」方向性は妥当（GO）** である。ただし、敵対的に精査すると **4 つの重要な落とし穴** があり、これらを設計に織り込まないと再び破綻する：

1. **有限区間 $[t, t+H]$ での相殺ゼロサム保存則と二重計上の罠**
   [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L428-L445) のルールから、区間 $[t, t+H]$ の厳密な保存則は
   $$\Delta \text{attack}_{\text{me}} - \Delta \text{attack}_{\text{opp}} = (\Delta \text{received}_{\text{opp}} - \Delta \text{received}_{\text{me}}) + (\Delta \text{inc}_{\text{opp}} - \Delta \text{inc}_{\text{me}})$$
   （ここで $\text{inc} = \text{total\_incoming}()$ は `pending` を既に含む：[game.rs:131](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L131)。`pending + total_incoming()` は二重計上なので使わない）。
   つまり **`Δattack` 差を使うと、着弾済みお邪魔差に加えて $t+H$ 時点で飛来中/確定待ちのお邪魔も 950 ms 境界の不連続なしに自動計上される**。逆に終端危険度で `inc` を線形に足すと二重計上になるため、終端危険度は **窒息域（$h_{\text{proj}} = \text{height\_max} + \text{total\_incoming} > 12$）の非線形ペナルティのみ** に限定する必要がある。
2. **近視眼（Myopia）と `H` の選定**
   本シミュレータは 1 手 ~250 ms・ライン消去遅延 650 ms（[rules.rs:38](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L38)）なので、10–14 REN 発火だけで 9–13 秒、積み増し（2–4 秒）と発火後処理（5–8 秒）を合わせると **16–25 秒** かかる。$H = 15\text{ s}$ では `Stack` や `StartStack` が REN 消化途中で打ち切られ、`Fire` が不当に有利になる。一方 $H = 30\text{ s}$ 超では AI 優位が 10 秒で蒸発するため後半 10 秒が純ランダムウォークの分散源になる。よって **$H = 25\text{ s}$（`25_000 ms`）** を基準とする。
3. **REN 長ボーナスは既定重み `0.0` にすべき**
   `StartStack` vs `Normal` や `Stack` vs `Fire` で REN 長を直接加点すると、**生存も正味火力差も同等の局面で REN 側へ無条件に下駄を履かせる**ことになり、「REN は火力より勝利優先」「状況別バイアスを埋め込まない」固定ルールに反する。火力増は $\Delta A$ に、瞬間バーストの致死性は `killed` と相手終端危険度 $D(\text{opp})$ に既に反映される。よって `max_ren` は計測・ログ出力と CLI ノブ（`--near-ren-w`）だけ用意し、**既定値 `0.0`** とする。
4. **旧 G6 が 52–79 core-s/pos/pass も重かった真因と、安全な高速化経路**
   [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1236) と [lib.rs:3064](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L3064) を確認すると、本番環境（[env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh#L2)）では **`V3_PRED` が毎 Normal 手に `opp_forecast(15, 2) = 60,000` ノード**を回し、**`V3_SURV=2` が毎 Stack 手に 2 本の入れ子 10 秒ロールアウト（~420k ノード）**を回している。そのため `--rollout-nodes 6000` に絞っても 90% 以上の計算時間が削減されていなかった。
   しかも [cfg.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cfg.rs#L6-L20) はプロセスグローバル、`V3_OSIM_SPEC` は `OnceLock`（[lib.rs:603](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L603)）なので、ロールアウト中にグローバル設定を書き換えると並列スレッドの本戦が壊れ非決定になる。しかし `Switch.surv_off` は `pub` なインスタンスフィールド（[lib.rs:791](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L791)）であり、**`modefork.rs` 内のローカルラッパ `RolloutSwitch` で手番ごとに `surv_off` を一時制御すれば、`lib.rs` に一切触れず・スレッド安全・決定的なまま 3–4 倍高速化できる**。

---

### (a) 確定設計：スコア式 $S$・CRN・学習ターゲット・$V(s_T)$ の扱い

#### 1. 近地平スコア式 $S_{\text{near}}$

1 本のロールアウト $f \in \{0, \dots, K-1\}$（地平 $H = 25\_000\text{ ms}$）のスコア $s^{(f)}(a)$：

$$s^{(f)}(a) = \begin{cases}
+1.0 & \text{相手死亡（} r.\text{winner} = \text{Some}(\text{side}) \text{）} \\
-\lambda & \text{自分死亡（} r.\text{winner} = \text{Some}(1-\text{side}) \text{、既定 } \lambda = 3.0 \text{）} \\
0.0 & \text{同時死亡（双方 } \text{alive}=\text{false} \text{）} \\
w_{\text{atk}} \tanh\!\left(\dfrac{\Delta A}{A_0}\right) + w_{\text{od}} D(\text{opp}) - w_{\text{md}} D(\text{me}) + w_{\text{ren}} \dfrac{\text{clamp}(\text{max\_ren}_H, 0, 15)}{15.0} & \text{時刻 } t+H \text{ で双方生存}
\end{cases}$$

- **正味火力差（着弾＋飛来お邪魔差）**：
  $$\Delta A = \bigl(\text{attack}_{\text{me}}(t+H) - \text{attack}_{\text{me}}(t)\bigr) - \bigl(\text{attack}_{\text{opp}}(t+H) - \text{attack}_{\text{opp}}(t)\bigr)$$
- **終端窒息危険度 $D(p) \in [0, 1]$**：
  $$h_{\text{proj}}(p) = \text{board.height\_max}(p) + \text{total\_incoming}(p), \qquad D(p) = \left(\text{clamp}\!\left(\frac{h_{\text{proj}}(p) - 12.0}{10.0},\; 0.0,\; 1.0\right)\right)^2$$
  - $h_{\text{proj}} \le 12$ は $0$（安全帯の無意味な高低差ノイズを入れない）、$h_{\text{proj}} = 16$ で $0.16$、$20$ で $0.64$、$22+$ で $1.0$。$t+H$ 直後の死亡崖を滑らかに補間する。
- **区間内最大 REN**：クローン直後のロールアウト状態だけ `st.ps[side].max_ren = -1` にリセットして $[t, t+H]$ の正確なロック単位最大 REN を取得（`PlayerState::max_ren` は探索・エンコード未使用）。
- **既定パラメータ**：
  - $H = 25\_000\text{ ms}$、`--lambda 3.0`、`--tau 0.15`
  - `--near-atk-w 0.40`、`--near-atk-scale 20.0`（$A_0 = 20$ 行）
  - `--near-me-danger-w 0.60`、`--near-opp-danger-w 0.25`（負け重視の非対称設計）
  - `--near-ren-w 0.0`（既定オフ）
- **重要な不変条件**：既定パラメータで生存時スコアは必ず $[-1.00, +0.65]$ に収まるため、**いかなる生存状態も実キル（$+1.0$）を上回らず、いかなる実デス（$-3.0$）にも劣らない**。また 10% の死亡率増（$-0.30$）を補うには約 $+20$ 行の正味火力差が必要になり、敗数重視ルールと整合する。
- **候補スコア**：$K$ 未来の平均 $S(a) = \frac{1}{K}\sum_{f=0}^{K-1} s^{(f)}(a)$。

#### 2. CRN と地平公平性の保証

- **同一の隠れツモ列・お邪魔穴乱数**：現行 [modefork.rs:338-349](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L338-L349) の `redraw_now(&mut st, cs)`（選択枝非依存の `chance_seed(pb, seed, dec, f)`、先頭プレイヤーの残りバッグ再シャッフル＋追従側 `Bag::follower_of` 同期＋`st.rng` 共通初期化、`st.reseed = None`）をそのまま維持。
- **同一地平 $H$ の厳密保証**：`t_dec + horizon_ms > cfg.time_cap_ms` となる終盤局面はサンプリングをスキップし、全標本・全分岐が必ずちょうど $H$ ms（または途中決着まで）走るようにする。
- **PC の除外**：`--max-pc-per-game` の既定値を `0` に変更し、`max_pc_per_game == 0` のときは `build_sample` でも `CandMode::Pc` 分岐を追加しない（純粋な 2 択 `Normal` vs `StartStack` と 3 択 `Stack` vs `Fire` vs `Abort` に集中）。

#### 3. $V(s_T)$ は残すか？

- **`--score near` のスコア計算では完全に外す（重み `0`）**。理由：① `v_wdl` は >20 s 先で AUC 0.53–0.60・過信ノイズであり小さく混ぜても相関を下げる、② 葉ネットを外せば本番データ収集で葉の `encode_tools` + `VNet::eval_state` もゼロになる、③ 物理的な終端危険度 $D(\text{me}), D(\text{opp})$ は対称でゼロコストかつ方策分布シフトで劣化しない。
- **唯一の例外は `--agree` 時の比較コントロール**：`--score near --agree --vnet models/az/v1_best.az` が同時指定された場合だけ、同じロールアウト終端で `V(s_T)` も評価して `score=wdl` コントロール行を同時出力する（ロールアウト追加コスト 0%）。

#### 4. `.azd` v2 に保存する学習ターゲット（フォーマット変更なし）

- **`policy`（主ターゲット）**：分岐候補のみに対するボルツマンソフト方策 $\text{softmax}(S_{\text{near}}(a) / \tau)$（既定 $\tau = 0.15$、非分岐候補は `POLICY_MASK = -1.0`）。2 択・3 択ではソフト方策から相対優位差 $S(a_i) - S(a_j) = \tau \ln(p_i / p_j)$ が**情報損失なく復元できる**ため、独立のスカラー回帰ヘッド追加や `.azd` v3 変更は不要。
- **`cand_wdl`（補助ターゲット）**：各分岐候補の **区間 $[t, t+H]$ 内の実測 WDL 比率** `[killed_H / K, alive_H / K, died_H / K]`（全要素 $[0,1]$・和 1.0、非分岐候補は `[-1, -1, -1]`）。偽の疑似 WDL で確率の意味を壊さず、正直な「25 秒以内の生存/致死確率」として保存する。
- **`chosen`**：`argmax(S_near)` の候補インデックス。
- **後段（Phase 2 学習）への注意**：G6 通過後に [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L867-L868) で学習する際は、既定の `--pol-weight 0` ではなく **`--pol-weight 1.0 --pol-fork-only`** を主損失とし、推論（[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L68-L93)）でも `V3_VNET_POL_W > 0` で方策ヘッド `log_pi` を効かせる必要がある（`cand_wdl` は区間 WDL なので、旧試合 WDL の `V_wdl` とスケールが異なり、Phase 2 で使う場合は `pol` 主体＋`died_H` 安全ゲートとして分離設計する）。

#### 5. ロールアウト専用コスト制御（`RolloutSwitch`、本番無変更）

- **`--rollout-nodes` 既定値**：`6000` → **`3000`**（通常手・積み手・入れ子 `surv_fork` すべて半減、依然 5–6 ply 相当）。
- **`--rollout-pred-stride`（既定 `4`、`1` で無効）**：ロールアウト内 `Switch` の `Mode::Normal` で、① 強制分岐ターン `n == dec` と `skip_at` ウィンドウ内（結果が捨てられる無駄探索）は常に `surv_off = true`、② それ以外は `pred_stride` 手に 1 回（約 1 秒に 1 回）だけ `V3_PRED` を評価。`opp_forecast(15, 2)` 60k ノードを **4 倍以上削減**しつつ、`Normal` 枝・相手 `pool:switch` の REN 開始行動は維持する。
- **`--rollout-surv-min-h`（既定 `10`、`0` で無効）**：ロールアウト内 `Switch` の `Mode::Stack` で、① `me_proj_h >= surv_min_h + 4`（14 以上）または `me.total_incoming() >= 4` または `opp.ren >= 0` のときは **常に本番どおり `V3_SURV=2` を実行**、② 安全域（`me_proj_h < 10` かつ `opp.ren < 0` かつ `opp.height_max < 12`）ではスキップ、③ 中間域（`10..=13`・低お邪魔・相手非 REN）では偶数 `sp` のみ実行（0.5 秒間隔）。強制ターン `n == dec` も既決定のためスキップ。`--rollout-pred-stride 1 --rollout-surv-min-h 0` 指定時は `RolloutSwitch` を一切巻かず旧挙動と完全同一。

---

### (b) G6 再検証プロトコルと安価なコントロール

#### Step 1：コスト制御の安全性チェック（所要 ~3–5 分、10 試合）
同一 `seed0 = 900000`, `k = 4`, `H = 25000`, `--score near --agree --kinds both --max-pc-per-game 0 --opp mix` で 2 回実行し比較：
- **A（制御あり）**：`--rollout-nodes 3000 --rollout-pred-stride 4 --rollout-surv-min-h 10`
- **B（制御なし）**：`--rollout-nodes 6000 --rollout-pred-stride 1 --rollout-surv-min-h 0`
- **確認項目**：① A が B の **2.5 倍以上高速**であること、② `stack_step` の `die_pct` 乖離が **$\le 3\text{ pp}$**、かつ `Fire-Stack` / `Start-Normal` の `mean_d0`・`pos0_pct` が大きくズレないこと。もし `surv_min_h=10` で `Stack` 死亡率が跳ね上がれば `--rollout-surv-min-h 0` に戻して Step 2 へ進む。

#### Step 2：本 G6 再検証 ＋ 同一ロールアウト `wdl` コントロール（1 ランで同時測定、所要 ~12–20 分）
- **設定**：`games = 50`, `threads = 12`（8 スレッドなら ~20–25 分）, `seed0 = 900000`, `k = 4`, `--horizon-ms 25000`, `--kinds both`, `--max-per-game 4`, `--max-pc-per-game 0`, `--normal-skip-n 6`, `--opp mix`, `--score near`, `--agree`, `--vnet models/az/v1_best.az`（＋ Step 1 で安全確認したコスト制御フラグ）。
- **安価なコントロール**：`--score near --agree --vnet models/az/v1_best.az` により、**全く同じ局面・同じ CRN 未来・同じ $H=25\text{ s}$ ロールアウト** 上で `score=near` と `score=wdl` の両方の `AGREE` / `AGREE_PAIR` を 1 ランで同時出力する（追加ロールアウト CPU ゼロ）。

#### G6 合格基準（すべて満たすこと）
1. **選択ペア別再現性（`score=near`）**：
   - `Start-Normal`：**Spearman $\rho \ge 0.65$** かつ **`margin05_agree_pct` $\ge 75\%$**（`margin05_n` が有効局面の 40% 以上）
   - `Fire-Stack`：**Spearman $\rho \ge 0.60$** かつ **`margin05_agree_pct` $\ge 75\%$**
   - `Abort-Stack`：**Spearman $\rho \ge 0.60$**（または Abort がほぼ常に劣る場合の特例として **`sign_agree_pct` $\ge 85\%$ かつ $\rho \ge 0.50$**）
   - `stack_step` 全体 3 択 `top1_agree_pct` $\ge 75\%$（`margin05` $\ge 80\%$）
2. **旧 `wdl` コントロールへの明確な優位（同一ラン比較）**：
   - `Start-Normal` の $\rho$、`Fire-Stack` の $\rho$ がともに `score=wdl` より **+0.10 以上改善**していること。
3. **非崩壊・反近視眼チェック（`NEAR_STATS` / `AGREE_PAIR`）**：
   - `Start-Normal` の `pos0_pct`（Start 優位率）が **15%–85%**
   - `Fire-Stack` の `pos0_pct`（Fire 優位率）が **15%–85%**（>85% なら近視眼疑い）
   - `forced_miss == 0` かつ `forced_fallback == 0`
4. **コスト上限**：
   - `core_s_per_pos_pass` **$\le 35\text{ core-s}$**（目標 $\le 25\text{ core-s}$；12 スレッド一晩で 1.5–2 万局面を収集可能な水準）

#### 境界・不合格時の切り分け（次手）
- `k = 4` で $\rho \in [0.55, 0.64]$ の境界なら、同一 `seed0 = 900000`・30 試合で **`k = 8`** を追加測定し Spearman–Brown 則どおり伸びるか確認。
- `Start-Normal` だけ低く `Fire-Stack` が合格なら、`normal_skip_n = 6`（~1.5 秒）が短すぎて両枝が同じ REN を始めている可能性が高い → `--normal-skip-n 16` で再測定。
- `k = 8` でも `Start-Normal`・`Fire-Stack` ともに $\rho < 0.55$ なら、フォワード分岐ロールアウト自体の SNR 限界と判断し Phase-2A データ収集は NO-GO とする。

---

### (c) DeepSeek BRIEF（`bench/src/bin/modefork.rs` のみ変更）

````markdown
# BRIEF: Near-Horizon Scoring, Per-Choice Agreement, Dual-Score Control, and Rollout Cost Caps in `modefork.rs`

## 1. Goal

Upgrade `bench/src/bin/modefork.rs` (and ONLY `bench/src/bin/modefork.rs`, including its inline `#[cfg(test)] mod tests`) so that `modefork` can:
1. Score forked rollout branches directly from **near-horizon outcomes** over `[t, t + H]` (`--score near`) without needing a leaf value network, while keeping the existing leaf-bootstrapped WDL mode (`--score wdl`) intact for comparison and backwards compatibility.
2. Output **per-choice reproducibility statistics** (`Start-Normal`, `Fire-Stack`, `Abort-Stack`, and `Pc-Normal` when PCs are enabled) in `--agree`, plus **near-horizon outcome diagnostics** (`NEAR_STATS`).
3. Run an **apples-to-apples dual-score control in a single `--agree` run**: when `--score near --agree --vnet <path>` is passed (or `--score wdl --agree`), evaluate both `near` and `wdl` scores on the **exact same sampled positions and rollout trajectories**, printing `AGREE` and `AGREE_PAIR` blocks for both modes with zero extra rollouts.
4. Apply **rollout-only cost caps** (`RolloutSwitch` wrapper inside `modefork.rs`) that reduce `V3_PRED` (`opp_forecast`) and safe-height `V3_SURV=2` (`surv_fork`) overhead strictly inside rollouts—never touching the main sampling game, never mutating process-global `v3core::cfg`, and never touching any file outside `bench/src/bin/modefork.rs`.
5. Drop PC forks by default (`--max-pc-per-game` default `0`, and omit `CandMode::Pc` from forked options when `max_pc_per_game == 0`) and enforce a strict horizon guard (`t_dec + horizon_ms <= cfg.time_cap_ms`) so every branch of every sampled position runs the exact same horizon `H`.

**Strict scope constraint:** Do NOT modify any file other than `bench/src/bin/modefork.rs`. Production code (`core/`, `bench/src/lib.rs`, `bench/src/chooser.rs`, `bench/src/pool.rs`, `train/`, etc.) must remain completely untouched.

---

## 2. Files to Read First

Read these files (read-only except `modefork.rs`) to match all types, visibility, and conventions exactly:
- `bench/src/bin/modefork.rs` (full file — the ONLY file you will modify)
- `bench/src/lib.rs` (specifically `Switch` fields around lines 771–818, `surv_fork` lines 1116–1204, `choose_with_candidates` lines 2435–2961, `choose_impl_mode` lines 3035–3215)
- `core/src/game.rs` (`PlayerState`, `total_incoming()`, `max_ren`, `Bot` trait, `MatchState`, `MatchResult`, `match_run`)
- `core/src/azdata.rs` (`Record`, `POLICY_MASK`, `FLAG_HAS_CAND_WDL`, `FORMAT_VERSION`)
- `core/src/board.rs` (`Board::height_max`)

---

## 3. Exact Specification of Changes in `bench/src/bin/modefork.rs`

### 3.1. New Types and CLI Options

Add `ScoreMode`:
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScoreMode {
    Wdl,
    Near,
}
impl ScoreMode {
    fn parse(s: &str) -> Result<ScoreMode, String> {
        match s {
            "wdl" => Ok(ScoreMode::Wdl),
            "near" => Ok(ScoreMode::Near),
            _ => Err(format!("--score: expected wdl|near, got {s:?}")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            ScoreMode::Wdl => "wdl",
            ScoreMode::Near => "near",
        }
    }
}
```

Update `Args` fields and defaults in `parse_args()`:
- Change existing defaults:
  - `horizon_ms`: `25_000` (was `15_000`)
  - `rollout_nodes`: `3000` (was `6000`)
  - `max_pc_per_game`: `0` (was `1`)
- Add new fields to `Args`:
  - `score: ScoreMode` — CLI `--score <wdl|near>`, default `ScoreMode::Near`
  - `near_atk_w: f32` — CLI `--near-atk-w <f32>`, default `0.40`
  - `near_atk_scale: f32` — CLI `--near-atk-scale <f32>`, default `20.0`
  - `near_me_danger_w: f32` — CLI `--near-me-danger-w <f32>`, default `0.60`
  - `near_opp_danger_w: f32` — CLI `--near-opp-danger-w <f32>`, default `0.25`
  - `near_ren_w: f32` — CLI `--near-ren-w <f32>`, default `0.0`
  - `rollout_pred_stride: u32` — CLI `--rollout-pred-stride <u32>`, default `4`
  - `rollout_surv_min_h: u32` — CLI `--rollout-surv-min-h <u32>`, default `10`

Add validation in `parse_args()`:
- `near_atk_w`, `near_me_danger_w`, `near_opp_danger_w`, `near_ren_w`: must be finite and `>= 0.0`.
- `near_atk_scale`: must be finite and `> 0.0`.
- `rollout_pred_stride`: must be `>= 1` (`1` disables striding).
- (`rollout_surv_min_h == 0` is valid and disables Stack-mode `V3_SURV` gating.)

### 3.2. Near-Horizon Score Formula

Define a pure, unit-testable struct and functions:
```rust
#[derive(Clone, Copy, Debug)]
struct RolloutOutcome {
    /// Some(true) = opponent died (we killed), Some(false) = we died, None = both alive or simultaneous death.
    killed_or_died: Option<bool>,
    both_dead: bool,
    /// (me_atk_end - me_atk_0) - (opp_atk_end - opp_atk_0)
    d_atk: i32,
    /// me.board.height_max().max(0) as u32 + me.total_incoming()
    /// NOTE: PlayerState::total_incoming() ALREADY includes pending; do NOT add pending again!
    me_proj_h: u32,
    /// opp.board.height_max().max(0) as u32 + opp.total_incoming()
    opp_proj_h: u32,
    /// Max REN index achieved by `side` strictly inside [t, t+H] (-1 if no clear).
    max_ren: i32,
    /// Exact WDL if winner is Some; else leaf V(s_T) when evaluated, or [0, 1, 0] otherwise.
    wdl: [f32; 3],
    /// Empirical within-H WDL: [1,0,0] if kill, [0,0,1] if die, [0,1,0] otherwise.
    emp_wdl: [f32; 3],
    /// True iff both players survived to the horizon (neither died).
    leaf: bool,
    follow_hits: u64,
}
```

Danger function (quadratic above knee 12, saturated at 22):
```rust
fn terminal_danger(proj_h: u32) -> f32 {
    let x = ((proj_h as f32 - 12.0) / 10.0).clamp(0.0, 1.0);
    x * x
}
```

Near-horizon score for one rollout:
```rust
fn near_score_one(o: &RolloutOutcome, a: &Args) -> f32 {
    match o.killed_or_died {
        Some(true) => 1.0,
        Some(false) => -a.lambda,
        None if o.both_dead => 0.0,
        None => {
            let s_atk = a.near_atk_w * ((o.d_atk as f32) / a.near_atk_scale).tanh();
            let s_opp_d = a.near_opp_danger_w * terminal_danger(o.opp_proj_h);
            let s_me_d = a.near_me_danger_w * terminal_danger(o.me_proj_h);
            let s_ren = if a.near_ren_w > 0.0 {
                let r = o.max_ren.clamp(0, 15) as f32 / 15.0;
                a.near_ren_w * r
            } else {
                0.0
            };
            s_atk + s_opp_d - s_me_d + s_ren
        }
    }
}
```
Notice the invariants with default parameters (`lambda=3.0, atk_w=0.40, me_danger_w=0.60, opp_danger_w=0.25, ren_w=0.0`):
- Kill = `+1.0` strictly dominates any alive score (`<= +0.65`).
- Death = `-3.0` is strictly worse than any alive score (`>= -1.00`).

### 3.3. Tracking `max_ren` Inside `[t, t+H]` and Leaf Evaluation Gating

Inside `rollout_one`:
1. Right after `let mut st = pre.1.clone();`, reset `st.ps[sb.side].max_ren = -1;`. (`PlayerState::max_ren` is never read by search/encoding/Switch logic, and `apply_move_at` updates `st.max_ren = st.max_ren.max(st.ren)` on every clearing lock, so `st.ps[sb.side].max_ren` after `match_run` gives the exact lock-level max REN achieved within `[t, t+H]`.)
2. Compute `d_atk`:
   ```rust
   let d_atk = (st.ps[sb.side].attack_total as i32 - sb.base_attack.0 as i32)
       - (st.ps[1 - sb.side].attack_total as i32 - sb.base_attack.1 as i32);
   ```
3. Compute `me_proj_h` and `opp_proj_h` using `board.height_max().max(0) as u32 + total_incoming()` (again: `total_incoming()` already includes `pending`!).
4. Compute `killed_or_died`, `both_dead`, `emp_wdl`, and `leaf`:
   - If `r.winner == Some(sb.side)`: `killed_or_died = Some(true)`, `emp_wdl = [1.0, 0.0, 0.0]`, `wdl = [1.0, 0.0, 0.0]`, `leaf = false`.
   - Else if `r.winner == Some(1 - sb.side)`: `killed_or_died = Some(false)`, `emp_wdl = [0.0, 0.0, 1.0]`, `wdl = [0.0, 0.0, 1.0]`, `leaf = false`.
   - Else if `!st.ps[sb.side].alive && !st.ps[1 - sb.side].alive`: `killed_or_died = None`, `both_dead = true`, `emp_wdl = [0.0, 1.0, 0.0]`, `wdl = [0.0, 1.0, 0.0]`, `leaf = false`.
   - Else (both alive at `t + H`): `killed_or_died = None`, `both_dead = false`, `emp_wdl = [0.0, 1.0, 0.0]`, `leaf = true`.
5. **Leaf `VNet::eval_state` gating:** Only run `encode_tools` + `encode_state` + `net.eval_state` when `leaf == true` AND `net.is_some()` AND `(a.score == ScoreMode::Wdl || a.agree)`.
   - Thus `--score near` without `--agree` (or without `--vnet`) does **zero** leaf net evaluations and zero leaf `encode_tools` calls.
   - And `--score near --agree --vnet <path>` computes `wdl` via `VNet::eval_state` on the exact same leaf state for the cheap control.

### 3.4. Rollout-Only Cost Caps via `RolloutSwitch` Wrapper

Create a private wrapper `RolloutSwitch` inside `bench/src/bin/modefork.rs` (do NOT touch `bench/src/lib.rs` and do NOT call `v3core::cfg::set` inside `rollout_one`!):

```rust
struct NoopBot;
impl Bot for NoopBot {
    fn name(&self) -> String { "noop".into() }
    fn choose(&mut self, _v: &View) -> Option<Move> { None }
    fn box_clone(&self) -> Box<dyn Bot> { Box::new(NoopBot) }
}

struct RolloutSwitch {
    inner: Box<dyn Bot>, // always wraps a Switch
    forced_dec: Option<u32>,
    pred_allow_from: u32,
    pred_stride: u32,
    surv_min_h: u32,
}
```

Implement `RolloutSwitch::should_suppress(&self, sw: &Switch, v: &View) -> bool`:
1. If `sw.surv_off`: return `false` (already off; do not disturb).
2. If `self.forced_dec == Some(sw.n)`: return `true` (decision is already forced by `ForceCand::force_candidate`; avoids wasted 60k `opp_forecast` or 420k `surv_fork`).
3. Match `sw.mode`:
   - `Mode::Normal`:
     - If `sw.skip_at.contains(&sw.n)`: return `true` (`skip_at` forces `trig = false` anyway, so running `V3_PRED` is pure waste).
     - If `self.pred_stride > 1`:
       - If `sw.n < self.pred_allow_from` || `(sw.n - self.pred_allow_from) % self.pred_stride != 0`: return `true`.
     - Else `false`.
   - `Mode::Stack`:
     - If `self.surv_min_h == 0`: return `false`.
     - `let me_proj_h = v.me.board.height_max().max(0) as u32 + v.me.total_incoming();`
     - `let opp_h = v.opp.board.height_max().max(0) as u32;`
     - If `me_proj_h < self.surv_min_h && v.opp.ren < 0 && opp_h < 12`: return `true` (low safe stack, quiet opponent).
     - If `me_proj_h < self.surv_min_h.saturating_add(4) && v.me.total_incoming() < 4 && v.opp.ren < 0 && sw.sp % 2 == 1`: return `true` (moderate height, low incoming, opponent not RENing: check `V3_SURV=2` on even `sp` only).
     - Else `false` (`me_proj_h >= surv_min_h + 4`, or `total_incoming >= 4`, or `opp.ren >= 0`: ALWAYS run full `V3_SURV=2`).
   - `Mode::Ren | Mode::Done`: return `false`.

Implement `Bot` for `RolloutSwitch`:
- `choose(&mut self, v: &View)`: save `prev = sw.surv_off`; if `!prev && should_suppress` set `sw.surv_off = true`; call `self.inner.choose(v)`; restore `sw.surv_off = prev`; return result.
- `choose_action(&mut self, v: &View)`: same save/set/call `self.inner.choose_action(v)`/restore pattern! (Important: `match_run` calls `choose_action`, which delegates to `Switch::choose` internally.)
- `on_wake`, `name`, `reset`, `seed_game`, `box_clone`, `as_any`, `as_any_mut`: delegate properly (`as_any` / `as_any_mut` return `Some(self)`).

Update `sw_of(b: &mut Box<dyn Bot>) -> &mut Switch` so it unwraps `RolloutSwitch` transparently (needed at the end of `rollout_one` for `encode_tools` when leaf `V(s_T)` is evaluated).

In `rollout_one`:
- Only wrap a `Switch` in `RolloutSwitch` when `a.rollout_pred_stride > 1 || a.rollout_surv_min_h > 0`. (When `rollout_pred_stride == 1 && rollout_surv_min_h == 0`, do NOT wrap at all -> bit-identical to legacy uncapped rollouts.)
- Wrap BOTH `bots[sb.side]` and `bots[1 - sb.side]` if they downcast to `Switch` (after installing `ForceCand` and `push_normal_skip_window` on `bots[sb.side]` and running `cap_bot_nodes` on both):
  - For `bots[sb.side]`: `forced_dec = Some(sb.dec)`, `pred_allow_from = if sb.kind == Kind::NormalStart && opt.mode == CandMode::Normal { sb.dec.saturating_add(a.normal_skip_n) } else { sb.dec }`.
  - For `bots[1 - sb.side]`: `forced_dec = None`, `pred_allow_from = 0`.
- Remember to call `cap_bot_nodes` BEFORE wrapping (or make `cap_bot_nodes` unwrap `RolloutSwitch` too).

### 3.5. Target Arrays, PC Dropping, and Horizon Guard

1. Refactor target generation so Boltzmann policy takes explicit `(cand_idx, score)` pairs:
   - `boltzmann_policy(n_cands: usize, scored: &[(usize, f32)], tau: f32) -> Vec<f32>`
   - `target_arrays_with_scores(n_cands: usize, scored: &[(usize, f32)], cand_wdls: &[(usize, [f32; 3])], tau: f32) -> (Vec<f32>, Vec<f32>)`
   - Keep `advantage_scores` and `target_arrays` (delegating to the new helper) so existing unit test `boltzmann_policy_and_cand_wdl_masking` stays passing untouched.
   - Under `--score wdl`: `scores` = `advantage_scores(&mean_wdl, a.lambda)`, `cand_wdl` = `mean_wdl` (with leaf `V(s_T)`).
   - Under `--score near`: `scores` = mean of `near_score_one` over `k` futures, `cand_wdl` = mean of `emp_wdl` (`[p_kill_H, p_alive_H, p_die_H]`) over `k` futures. `chosen` = `argmax` of `scores`.
2. Drop PC when `max_pc_per_game == 0`:
   - Pass `include_pc: bool` (`a.max_pc_per_game > 0`) into `build_sample`; only push `CandMode::Pc` into `opts` when `include_pc` is `true`.
3. Horizon truncation guard in `run_game`:
   - Before evaluating a candidate sample moment at `t_dec`, check `t_dec.saturating_add(a.horizon_ms) <= cfg.time_cap_ms`. If `t_dec + horizon_ms > cfg.time_cap_ms`, skip sampling at this turn (so all sampled positions have full horizon `H`).

### 3.6. `--agree` Output: Per-Choice Stats, Dual-Score Control, and `NEAR_STATS`

1. Extend `PosStat` to carry:
   - `scores0: Vec<f32>`, `scores1: Vec<f32>` (active `--score` mode)
   - `ctrl_scores0: Vec<f32>`, `ctrl_scores1: Vec<f32>` (populated during `--agree` when a control mode is available: `wdl` when `a.score == ScoreMode::Near && a.vnet.is_some()`, or `near` when `a.score == ScoreMode::Wdl`; empty otherwise)
   - Near-horizon aggregate counts per position (across all rollouts evaluated for this position):
     `near_futures: u64`, `near_kills: u64`, `near_dies: u64`, `near_alive: u64`, `near_abs_datk_sum: f64`, `near_me_danger_sum: f64`, `near_opp_danger_sum: f64`, `near_max_ren_sum: f64`.
     (Accumulate `near_abs_datk_sum`, `near_me_danger_sum`, `near_opp_danger_sum` over `alive` futures; accumulate `near_max_ren_sum` over all futures using `o.max_ren.max(0) as f64`.)
2. Update the main `modefork` summary line to include `score={}` (`wdl` or `near`), keeping all existing fields intact.
3. Always print `NEAR_STATS` lines (for `kind=normal_start`, `kind=stack_step`, `kind=all` when `near_futures > 0`):
   ```text
   NEAR_STATS kind=<kind> futures=<N> kill_pct=<f:.1> die_pct=<f:.1> alive_pct=<f:.1> mean_abs_datk=<f:.2> mean_me_danger=<f:.3> mean_opp_danger=<f:.3> mean_max_ren=<f:.2>
   ```
4. Update `print_agree`:
   - Print `AGREE` lines prefixed with `score=<mode>`:
     ```text
     AGREE score=<mode> kind=<kind> positions=<N> leaf_eval_pct=<f:.1> core_s_per_pos=<f:.4> core_s_per_pos_pass=<f:.4> pearson_r=<r> spearman_rho=<rho> top1_agree_pct=<f:.1> top1_margin05_n=<M> top1_margin05_agree_pct=<f:.1> (lambda=<l> tau=<t>)
     ```
   - Print **per-choice** `AGREE_PAIR` lines for each pair:
     - `Start-Normal` on `normal_rows`: `d = scores[1] - scores[0]`
     - `Fire-Stack` on `stack_rows`: `d = scores[1] - scores[0]`
     - `Abort-Stack` on `stack_rows`: `d = scores[2] - scores[0]`
     - `Pc-Normal` on `pc_rows` (only if `!pc_rows.is_empty()`): `d = scores[2] - scores[0]`
     Exact format:
     ```text
     AGREE_PAIR score=<mode> pair=<name> n=<N> pearson_r=<r> spearman_rho=<rho> sign_agree_pct=<f:.1> pos0_pct=<f:.1> margin05_n=<M> margin05_agree_pct=<f:.1> mean_d0=<f:.4> std_d0=<f:.4>
     ```
     Definitions:
     - `sign_agree_pct`: `100.0 * count((d0 > 0 && d1 > 0) || (d0 < 0 && d1 < 0) || (d0 == 0 && d1 == 0)) / n`
     - `pos0_pct`: `100.0 * count(d0 > 0.0) / n`
     - `margin05_n`: `count(d0.abs() >= 0.05)`
     - `margin05_agree_pct`: `100.0 * count(d0.abs() >= 0.05 && ((d0 > 0 && d1 > 0) || (d0 < 0 && d1 < 0))) / margin05_n` (or `0.0` if `margin05_n == 0`)
     - `mean_d0`, `std_d0`: mean and population std of `d0` across the `n` positions.
   - If the control score mode is populated (`ctrl_scores0` non-empty on rows), print a second full block of `AGREE` and `AGREE_PAIR` lines for the control mode (`score=wdl` if active is `near`, or `score=near` if active is `wdl`).

---

## 4. Tests That Must Pass

1. **All existing unit tests in `bench/src/bin/modefork.rs`** must continue to pass without weakening any assertion:
   - `redraw_now_synchronizes_both_players_and_is_deterministic`
   - `boltzmann_policy_and_cand_wdl_masking`
   - `pearson_and_spearman_math`
   - `stratified_sampling_covers_midgame_and_varied_sp`
   - `normal_skip_n_populates_skip_at_window`
   - `force_cand_continues_multi_piece_pc`
   - `atomic_shard_resume_and_overwrite` (update its `Args` struct literal for the new fields)
   - `smoke_fork_with_random_vnet_writes_valid_azd_v2` (set `score: ScoreMode::Wdl`, `rollout_pred_stride: 1`, `rollout_surv_min_h: 0`, `max_pc_per_game: 1` so it tests backwards-compatible `wdl` mode)
2. **Add these 5 new unit tests in `bench/src/bin/modefork.rs`**:
   - `near_score_formula_bounds_and_asymmetry`:
     - Verify kill = `+1.0`, death = `-lambda` (`-3.0`), simultaneous death = `0.0`.
     - Verify alive extreme best (`d_atk = 1000, opp_proj_h = 30, me_proj_h = 0`) is strictly `< 1.0` and equals `near_atk_w + near_opp_danger_w` within `1e-5`.
     - Verify alive extreme worst (`d_atk = -1000, me_proj_h = 30, opp_proj_h = 0`) is strictly `> -lambda` and equals `-(near_atk_w + near_me_danger_w)` within `1e-5`.
     - Verify `terminal_danger(h) == 0.0` for `h <= 12`, `0.16` for `h = 16`, `1.0` for `h >= 22`.
     - Verify `near_ren_w == 0.0` ignores `max_ren`, while `near_ren_w = 0.1` adds `0.1 * clamp(max_ren, 0, 15) / 15.0`.
   - `pair_agree_stats_math`:
     - Test the helper computing `AGREE_PAIR` stats on hand-constructed `(d0, d1)` vectors (including ties, signs, `|d0| >= 0.05` filtering, `pos0_pct`, `mean_d0`, `std_d0`, `pearson_r`, `spearman_rho`).
   - `rollout_switch_gating_and_restore`:
     - Construct a `Switch` and wrap it in `RolloutSwitch`; verify `should_suppress` returns:
       - `true` on `forced_dec == Some(n)`,
       - `true` on `Mode::Normal` inside `skip_at`,
       - `false` on `Mode::Normal` at `n == pred_allow_from` and `pred_allow_from + 4`, `true` at `+1, +2, +3`,
       - `true` on `Mode::Stack` when `me_proj_h < 10 && opp.ren < 0 && opp_h < 12`,
       - `false` on `Mode::Stack` when `me_proj_h >= 14` (regardless of `sp % 2`),
       - `false` on `Mode::Stack` when `opp.ren >= 0` (even if `me_proj_h < 10`),
       - `true` on `Mode::Stack` when `me_proj_h == 11 && me.total_incoming() == 0 && opp.ren < 0 && sp == 3`, and `false` when `sp == 4`,
     - Call `choose` / `choose_action` through `RolloutSwitch` and verify `inner.surv_off` is restored to `false` afterwards.
   - `near_mode_smoke_no_vnet_and_dual_score_control`:
     - Run `modefork` with `ScoreMode::Near`, `vnet: None`, `agree: true`, `max_pc_per_game: 0`, `rollout_pred_stride: 4`, `rollout_surv_min_h: 10`, `games: 2, k: 2, horizon_ms: 2000, rollout_nodes: 400`.
     - Verify: `positions > 0`, `records == positions`, `pc_positions == 0`, `forced_miss == 0`, valid `.azd` v2 records (policy sums to 1 over forked options, `-1.0` elsewhere; `cand_wdl` in `[0, 1]` and sums to 1 over forked options, `-1.0` elsewhere), and bit-identical shards on a second run.
     - Run again with `ScoreMode::Near`, `vnet: Some(random_vnet)`, `agree: true`, and verify `leaf_rate > 0.0` (control leaf evals ran) and shards are still valid `.azd` v2 and bit-identical to the `vnet: None` shards (proving `--vnet` in `--score near --agree` only affects control statistics and NEVER alters the written `.azd` training records!).
   - `horizon_guard_skips_truncated_positions`:
     - Set `V3_TIMECAP = 2000`, `horizon_ms = 2500`, `normal_t_min = 0, normal_t_max = 0`; verify `positions == 0` (no truncated position sampled).

---

## 5. How to Build, Test, and Measure

Run inside your workspace copy:
1. Build and run all unit tests in `modefork`:
   - `cargo test --release -p bench --bin modefork`
   - (If `third_party/cold-clear-reference` is not present in the isolated worker copy, use `cargo test --release -p bench --no-default-features --bin modefork` and note this in `results.md`; do NOT leave any edits in `Cargo.toml`.)
2. Run a tiny CLI smoke benchmark (e.g., 4 games, `k=2`, `horizon-ms 5000`, `--allow-bare-env`, `--score near --agree`, comparing `--rollout-pred-stride 4 --rollout-surv-min-h 10 --rollout-nodes 3000` vs `--rollout-pred-stride 1 --rollout-surv-min-h 0 --rollout-nodes 6000`) to confirm the CLI flags, `NEAR_STATS`, `AGREE`, and `AGREE_PAIR` output format and speedup.

---

## 6. What to Write in `results.md`

Write a concise `results.md` containing:
1. **Changed files** (confirming ONLY `bench/src/bin/modefork.rs` was modified).
2. **Design summary**: exact CLI flags added, defaults, `RolloutSwitch` gating rules, and confirmation that `vnet: Some(...)` with `--score near --agree` produces bit-identical `.azd` shards to `vnet: None`.
3. **Test results**: exact command run and full test pass list (all 8 existing + 5 new tests).
4. **CLI smoke output**: verbatim `modefork`, `NEAR_STATS`, `AGREE`, and `AGREE_PAIR` lines (including dual-score control output with a random vnet) and wall/core-s timing comparison between capped and uncapped rollouts.
````
