## 0. Claude の事実報告の検証・補足（先に押さえるべき前提と3つの致命的バグ）

Claude の事実整理はおおむね正確だが、戦略判断を左右する**重要な補足が3点**と、このまま `mf_p2a_r1` を学習すると結果を壊す**実装・数理上のバグが3点**ある。

### 事実の検証・補足
1. **「天井ではない」ことの実証データ**:
   - [v1_h25_eval.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/v1_h25_eval.log)（1,800局）のモード別25秒勝敗：
     - `Normal`（全手数の **74.5%**）：`kill_25 = 3.71%` / `alive_25 = 91.83%` / `die_25 = 4.45%`（**期待値マイナス**）
     - `Stack`（16.2%）：`kill_25 = 34.52%` / `alive_25 = 61.53%` / `die_25 = 3.95%`（**kill/die 比 8.7倍**）
     - `Ren`（9.3%）：`kill_25 = 34.83%` / `alive_25 = 60.98%` / `die_25 = 4.19%`（**kill/die 比 8.3倍**）
   - [runs/pc/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/pc/RESULTS.md)（prod vs `own30;pc=0`, 800局, 41敗）の敗因内訳：**Stack中 0敗(0%)、REN中 3敗(7%)、REN終了後20秒以内 15敗(37%)、Normal 23敗(56%)**。
   - 本番 `Normal` 探索（[theta_snap_0850.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/tune5/theta_snap_0850.json), [env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh)）は `st_hf = -2.33`、`well_depth = +80.2`、`kill = -9.03`、`cx_rise = false`、`cx_* = 0`、待ち OFF。つまり**全手数の74.5%・全敗戦の93%を占める Normal/REN後局面を「1人用・おじゃませり上がり無視・相殺無視・4列成形マイナス評価・待ち無し」の探索で打っている**。天井にはほど遠い。
2. **G6-B の「rule=Normal で Start が29%良い」の解釈補正**:
   - [mf_emp_g6a.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_emp_g6a.log) では `rule=Normal` で `Start` は `kill=8.9% / die=13.9%` vs `Normal` `kill=5.1% / die=5.7%`。`K=1` では `Start` の分散が2.4倍大きいため、期待値が明確に悪くても単発ロールアウトの偶然で非引き分けの25〜30%は `Start > Normal` になる。Phase-2A 単体の伸び代が小さいという見立ては正しい（本質はモード切替ではなく**配置と待ちが凍結されていること**）。
3. **盤面2D入力が読まれていない警告（最重要）**:
   - [REPORT-2026-12-18.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-18-night/REPORT-2026-12-18.md) の通り、Phase 1 では **24×10 盤面プレーンをゼロにしても `V(s)` が劣化しなかった**。また `v1_h25.az` の `Stack` 時 `die_25 AUC` は **0.733**（`Normal 0.838` / `Ren 0.920`）と低い。ネットがスカラー特徴量にショートカットしている疑いが強い。
   - なお [mf_p2a_r1.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_p2a_r1.log) が現在空なのは、[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L2200) が全対局終了時にのみ集計を出力する仕様のため。15.5 core-s/pos × ~4.8 pos/局 × 1,500局 ≈ 112k core-s ≒ 16〜20スレッドで **2〜2.5時間**であり、500局の進捗と完全に整合する。

### 放置すると Phase-2A を破壊する3つのバグ
1. **`K=1` Boltzmann policy による $\lambda=3$ 消失（Jensen 飽和バグ）**:
   - [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L968-L993) で `--score emp --k 1 --lambda 3 --tau 0.15` とすると、単発の $S \in \{-3, 0, +1\}$ に対し $\sigma(+1/0.15)=0.999,\ \sigma(-3/0.15)=0.000$ と飽和する。結果、危険な手（`kill=10%, die=10%`, 真の $S=-0.20$）vs 安全な手（`alive=100%`, $S=0$）でも policy ターゲットの期待値が $0.10\times 1 + 0.10\times 0 + 0.80\times 0.5 = 0.50$ になり、**$\lambda=3$ が消滅して $\lambda_{\text{eff}}\approx 1$ の危険な方策を学習してしまう**。
   - **対処**: `K=1 emp` データでは **`--pol-weight 0`**（不偏の `cand_wdl=[kill_25, alive_25, die_25]` に対する純粋な `q_wdl` CE のみ）で学習し、推論も `V3_VNET_POL_W=0` とする。
2. **[train_phase2a.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/train_phase2a.sh#L106-L116) のターゲット/構造不一致**:
   - `Q_wdl = V_wdl.detach() + dq_wdl` のため、初期モデルは必ず **`models/az/h25/v1_h25.az`**（25秒 WDL: 11/85/4%）を使う必要がある（`v1_best.az` の最終勝敗 46/25/29% はスケール不一致）。
   - さらに L106 のデフォルト `ARCH_FLAGS` が3層 `(16,24,16)` で A7 `(16,24,24,16)` と不一致、かつ L467–495 に `--wdl-horizon-ms 25000` が渡せないため Stage 2 が `V_wdl` を最終勝敗で上書きしてしまう。
3. **[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L148-L153) の `V3_VNET_MAX_DLOSS=0.02` が勝てる `StartStack` を全拒否する**:
   - 後述の Bellman 定理の通り、25秒で `kill_25 +30%` / `die_25 +4%` の `StartStack` は試合全体の敗率を大きく下げる（$\Delta S_3 = +0.18$）のに、`rule=Normal` のとき `MAX_DLOSS=0.02` が問答無用でブロックする。`mode` スコープでは `MAX_DLOSS=0.08` 程度に緩め、リスク制御は $\lambda=3$ に委ねるべき。

---

## 1. 真のボトルネックとユーザー案への自己批判的評価

### 真のボトルネック（影響度順）

1. **【最大ボトルネック】探索とネットの断絶（行動生成 / 配置の盲目性）**:
   - 本番が負ける局面の93%（Normal 56% + REN後20秒 37%）は配置判断で起きているが、Phase-2A はモード切替（全手数の1%未満）しか変えない。
   - 仮に Phase-2B で `cands::normal_cands` の上位8手を `VNet` で再順位付けしても、その8手自体が「4列を嫌い・おじゃませり上がりを無視し・T保持を罰する」1人用 `StdW` ビーム探索で厳選された後の残りカスである。**良い4列準備手・相殺待ちT保持手・対REN防御手は探索内部で既に枝刈りされている**。
   - よって、大きな棋力向上には**学習された近未来価値を `CcSearch` の内部（ノード評価）に入れること**と、高緊張局面での**待ち（Wait）の解放**が不可欠。
2. **【第2ボトルネック】テトリスの高速混合（200秒の最終勝敗によるクレジット割当破綻）**:
   - [human-data/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-18-night/human-data/RESULTS.md) の通り、AI同士の平場のおじゃま差自己相関は **+10秒で 0.05、+30秒で 0.01**（中央値 ~210秒）。20秒以上先の最終勝敗 AUC は 0.53〜0.61 しかなく、[polnoise/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/polnoise/RESULTS.md) が示す通り、平場の1手に最終勝敗ラベルを貼ってもツモ運ノイズに埋もれる。純粋な AlphaZero（終局 $z$ → MCTS）はこの1台では収束しない。
3. **【第3ボトルネック】盤面幾何の非読取（Board-Plane Blindness）と OOD 探索悪用**:
   - ネットが24×10盤面を読まずにスカラー（高さ・予告・`ren_exp`）だけで予測していると、同じ高さでも「RENに移行しやすい綺麗な地形」と「破綻した地形」を区別できない。逆に、未校正なネットを30kノード探索に入れると、探索がネットの誤高評価（OOD穴）を能動的に探し出して自爆する（Goodhart の法則）。
4. **【第4ボトルネック】CPU ロールアウト効率（ただし解決可能）**:
   - 1台のノートPC（24論理コア・RTX 5060・重CPUジョブは1本ずつ）では GPU 学習は数分で終わり、ボトルネックは 100% CPU ロールアウト生成。
   - 現在の `modefork` が 15.5 core-s/pos かかる主因は、25秒ロールアウトの**内部**で `Stack` 時に `V3_SURV=2` のネストした `surv_fork`（`V3_SURV_SAMPLES=2` × 6,000ノード/手）が走っていること（[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L517-L534)）と、ルール側ブランチも毎回二重フォークしていること。ロールアウト内の `surv_fork` 軽量化＋片側マッチ予算カウンタファクチュアル化で **4〜5倍高速化（3〜4 core-s/pos）**できる。さらに配置学習を「全候補ロールアウト」ではなく**状態ポテンシャル蒸留**に落とせば、必要なロールアウト総量はさらに1桁減る。

### ユーザー案の判定（自己批判・反証チェック）

> ユーザー案：「RENを組めば勝つ局面は確実に存在するのだから、その測定可能な近未来指標をものさしにして、常にその値が高まる方向へ配置・モードを動かせばよいのでは？ 何が難しいのか？」

**結論：本質は完全に正しい。1台のPCでテトリスの高速混合の壁を破る唯一の筋である。**
実際、数理的にも美しい根拠がある。25秒生き残った後の五分局面からの最終敗率を $L_{\text{even}}$ とすると、最終敗率の最小化は厳密に次式の最大化と等価になる：
$$\mathbb{E}[\text{最終敗北} \mid s,a] = 0\cdot P(\text{kill}_{25}) + L_{\text{even}}\cdot P(\text{alive}_{25}) + 1\cdot P(\text{die}_{25}) = L_{\text{even}}\Bigl(1 - \bigl[P(\text{kill}_{25}) - \lambda^* P(\text{die}_{25})\bigr]\Bigr)$$
ここで $\lambda^* = \frac{1 - L_{\text{even}}}{L_{\text{even}}}$（強豪混合で $L_{\text{even}}\approx 0.25 \Rightarrow \lambda^* = 3.0$、`pool:switch` で $L_{\text{even}}\approx 0.375 \Rightarrow \lambda^* \approx 1.67$）。つまり **25秒交換スコア $S_\lambda = P(\text{kill}_{25}) - \lambda P(\text{die}_{25})$ は「五分に戻りやすいゲームで最終敗北数を最小化する」厳密な1ステップ Bellman 代理目的関数**である。

**では何が本当に難しいのか？（素朴に実装すると破綻する5つの落とし穴と、必須の3修正）**

1. **落とし穴①：REN単一指標による「防御放棄・自殺積み」**
   - 指標を「今 REN を始めたら勝つか」すなわち $Q_{25}(s,\text{StartStack})$ **だけ**にすると、相手が発火寸前・おじゃま10段接近中・REN終了直後の危険地帯（**本番敗戦の37%**）でも、相殺や掘り下げより4列地形維持を優先して死ぬ。
   - **【必須修正1】統一近未来交換価値 $U_{25}(s)$ に一般化する**：
     $$U_{25}(s) = \max\Bigl(Q_{25}(s,\text{Normal}),\; Q_{25}(s,\text{StartStack})\Bigr)$$
     （`Stack` 中は $\max(Q_{25}(\text{Stack}), Q_{25}(\text{Fire}), Q_{25}(\text{Abort}))$）。
     - 安全で種がある局面では `StartStack` が $\max$ を支配し、配置は**手書きルール無しで**4列準備へ向かう。
     - 被攻撃・高積み・REN後では `StartStack` の `die_25` が跳ねて `Normal` が $\max$ を支配し、配置は自動的に**防御・掘り下げ・相殺・T保持**へ向かう。
2. **落とし穴②：ルート再順位付けだけでは「そこへ向かう配置」が生成されない＋速度の壁**
   - 110kパラメータの `VNet` は 0.21 ms/局面なので、30kノード探索の各ノードで呼ぶと **1手6.3秒（1,000倍遅い）**。かといって上位8手だけ見ても `StdW` が4列準備手やT保持手を既に消している。
   - **【必須修正2】教師 `VNet` → 探索内蔵 `SearchNet` への条件付き蒸留（Factorized Distillation）**：
     - 1手の `CcSearch`（自盤面5〜6手先読み）の間、**相手盤面・予告おじゃま・ツール値は全30kノードで定数**である。
     - よってターンの先頭で1回だけ相手/状況バイアス $b_{\text{ctx}} \in \mathbb{R}^{32}$ を計算し、探索内（既存の [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L767-L776) の `nn: Option<NnCtx>` フックとゼロアロケーション `Mlp::forward1` を拡張）では、超軽量な `SearchNet`（高速ビットボード/列/4列幾何 48特徴 → 32 ReLU (`+ b_ctx`) → 1スカラー、約1,568 FMA ≒ **200 ns/ノード ≒ 30kノードあたり +6 ms**）で $U_{25}(s')$ を近似する。
     - これなら 120k ノードでもリアルタイム/WASM でも回り、**手書き状況ルールゼロ**で「今の相手と予告に対して $U_{25}$ が最大化する地形」を探索自身が生成できる。
3. **落とし穴③：教師 `VNet` が盤面2D形状を見ていないと蒸留が空振りする**
   - Phase 1 の通り `VNet` がスカラーに頼って24×10盤面を無視したままだと、配置を変えても $U_{25}(s')$ がほぼ動かず、生徒 `SearchNet` は何も学べない。
   - **対策**：まず `mf_p2a_r1` で `--ablate-plane` 診断を行い盤面読取度を数値化。読めていなければ、学習時の**スカラー・ツール特徴ドロップアウト（30%マスク）**＋損失のない構造プレーン（埋まり穴マスク・おじゃま行マスク等）で盤面読取を強制してからスケールする。
4. **落とし穴④：Goodhart の法則（探索がネットのバグ地形を悪用して自滅する）**
   - 静的ネットを30kノード探索に入れると、学習分布外の奇妙な高積み地形でネットが誤って高スコアを出し、探索が一直線にそこへ突っ込む。
   - **【必須修正3】3層 Goodhart 防御**：(a) `StdW` への有界残差 `sv + scale * clamp(u_hat, -C, +C)` として段階導入し `V3_SURV=2` 安全網を維持、(b) `CcSearch` が生成した上位候補をルートで**教師 `VNet` 本体が再検証**（0.2〜3.6 ms）して生徒の幻覚を弾く、(c) 新ボット自身の対局分布から再収集・再学習する **DAgger / 反復自己対戦ループ**で誤高評価地形を即座に罰する。
5. **落とし穴⑤：下流スタッカーの欠陥と「待ち（Wait）」の分離**
   - 今のスタッカーは `-1800` ライン消去ペナルティ（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L166-L170), [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md) §2.2）を持つため、「1列消してから積めば強い局面」の $Q_{25}(\text{StartStack})$ に不自然な崖を作る。また、「待ち（Wait）」は即時配置後の盤面価値 $U_{25}(s')$ だけでは解けない時間軸の意思決定なので、強力な起床後ポリシー（`VNet + SearchNet`）ができた後の Phase 4 で分離学習する方が遥かに安く高精度になる。

---

## 2. 本番AIを明確に強くするまでの全ロードマップ

すべてのゲートはユーザー原則に従い**敗戦数のみ（losses-only, paired 同一ツモ/乱数）**で判定し、本番ボット（`fixed20` / `swfixed`）は各フェーズの最終承認まで無変更とする。

### Phase 2A（現在実行中 `mf_p2a_r1`）：モード切替パイプライン検証 ＋ $Q_{25}(\text{StartStack})$ 初計測
- **実行中ジョブの扱い**: **このまま1,500局完了まで継続（残り約1〜1.5時間）。止めない。**
  - 理由：単体の棋力上昇は小さくても、ここで取れる ~7,000 局面の不偏 `K=1 emp` 25秒フォークデータ（特に境界サンプリングされた `Normal` vs `StartStack`）は、Phase 2B/3 の教師 `VNet` の $Q_{25}(\text{StartStack})$ 学習データとしてそのまま再利用でき、さらに**「現 `VNet` が本当に2D盤面を読んで `StartStack` を判定できているか」**を即座に診断できる。
- **学習対象**: 候補ヘッド `dq_wdl` のみ（`Normal/StartStack`, `Stack/Fire/Abort`）。**初期モデルは `models/az/h25/v1_h25.az`（A7構造）**、**`--pol-weight 0 --q-weight 1.0 --wdl-horizon-ms 25000`**（バグ1・2を修正）。配置・待ちは不変更。
- **データ量・計算時間**: 1,500局（~7kフォーク局面、収集中）＋ GPU学習 ~3分。
- **ゲート G2A**:
  1. **オフライン診断（CPU不要）**: `az_eval.py --wdl-horizon-ms 25000 --max-dloss 0.08` で `delta_q_vs_v < -0.005`、`normal_start` キャリブレーション単調、`rule_override` の `delta_vs_rule >= 0`。同時に `--ablate-plane all` で盤面読取度を測定。
  2. **オンライン選抜（オフライン通過時のみ）**: 400ペア局 @ 30kノード（`pool:switch`, `V3_VNET_SCOPE=mode V3_VNET_POL_W=0 V3_VNET_LAMBDA=3 V3_VNET_MAX_DLOSS=0.08`, ~50分）。有意改善なら 800ペア局 @ 120k で確認。ただし**G2A が中立（±1%p以内）でも全体計画の失敗ではない**（データと診断を次フェーズへ引き継ぐ）。

### Phase 2B：探索の既知欠陥の衛生検証 ＋ 高速カウンタファクチュアル収集器 ＆ 教師 `VNet_v2`
- **Track 2B-1（学習ゼロの根本欠陥テスト・各単独A/B）**:
  - [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md) §2.2 と [env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh) に残る2つの不自然な制限を1個ずつ検証（手書き状況ルール追加ではなく既存ペナルティ/盲点の除去）：
    1. `V3_STACK_CLEARPEN` 緩和（30 → 10 または 0）
    2. Normal 探索のせり上がり予測有効化（`V3_CX_FC=1`）
  - 各 400ペア局 @ 30k（~50分）→ 改善した方のみ 800ペア局 @ 120k（~2時間）で確定。採用できればロールアウト品質も底上げされる。
- **Track 2B-2（4〜5倍高速化したプローブ収集器 → 教師 `VNet_v2`）**:
  - **学習対象**: 教師 `VNet_v2` の状態ヘッド $V_{25}(s)$ ＋ 候補ヘッド $Q_{25}(s,a)$（`Normal`, `StartStack`, `Stack`, `Fire`, `Abort`）→ 統一価値 $U_{25}(s) = \max(S_3(\text{Normal}), S_3(\text{StartStack}))$。
  - **安価なターゲット生成法（この1台で回す設計）**:
    - `modefork` のロールアウト内ネスト `surv_fork` を軽量化（`V3_SURV_SAMPLES=1`, `V3_SURV_ME_NODES=1500`, `V3_SURV_NODES=500`, `surv_min_h=12`）し、ルール側を本戦同予算（6k〜8kノード）で走らせ**対向アーム1本だけ CRN でフォークする片側カウンタファクチュアル**に変更 → **3〜4 core-s/pos（4〜5倍高速化）**。
    - さらに Normal の20%の対局で序盤/中盤に軽い確率的摂動を入れ、`Switch` が普段踏まない多様な地形（良/悪の4列準備・REN後リカバリ）を収集。
    - もし Phase 2A の `--ablate-plane` で盤面無視が確認されたら、教師学習に**スカラー特徴30%ドロップアウト**（必要なら構造プレーン追加）を導入。
  - **データ量・計算時間**:
    - 35,000 カウンタファクチュアル局面（3.5 core-s × 35k ≒ 122k core-s ≒ **16〜20スレッドで 2〜2.5時間**）＋ `actor` 3,000局の安価な25秒状態軌跡（~35万状態, ~1.5時間）＋ `mf_p2a_r1` 7k局面合流。GPU学習 ~5分。
  - **ゲート G2B**:
    - オフライン：`delta_q_vs_v <= -0.015`、`StartStack` `kill_25 AUC >= 0.80` / `die_25 AUC >= 0.78`、かつ **`--ablate-plane all` で Δ`q_ce >= +0.010` または Δ`AUC >= 0.03`（盤面を確実に読んでいる証拠）**。
    - オンライン（モードのみ確認）：400ペア局 @ 30k で非劣化（目標 -1〜-2%p 敗戦）。

### Phase 3（主戦場・最大ブレークスルー）：$U_{25}$ 蒸留による探索内蔵 `SearchNet`（配置＋モード統合）
- **学習対象**:
  - **配置（Normal 全手、必要に応じて Stack）**: 教師 `VNet_v2` の $U_{25}(s')$ を、相手・予告状況バイアス $b_{\text{ctx}} \in \mathbb{R}^{32}$ 付き軽量ネット **`SearchNet`（48→32→1, 約200 ns/ノード）** へ蒸留し、[ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L767-L776) 内部へ有界残差 `sv + scale * clamp(u_hat, -C, +C)` として組み込む。
  - **ルート検証＋モード切替**: `CcSearch + SearchNet` が生成した多様な上位候補＋`StartStack` をルートで教師 `VNet_v2` が再採点（~1〜2 ms/手）。
- **安価なターゲット生成法**:
  - **新規 CPU ロールアウト不要！** 既存3,000局＋探索木から抽出した **50万〜100万の `(局面, 候補後盤面)` ペア**に対し、RTX 5060 GPU で教師 `VNet_v2` の $U_{25}(s')$ を一括計算（100万盤面 ≒ **GPU 約20秒**）。ターン内順位損失（pairwise ranking）＋ Huber MSE で `SearchNet` を学習（~2分）。
- **ゲート G3-1（paired, losses-only）**:
  - 選抜：400ペア局 @ 30k（`pool:switch`, `pool:openren`, `pool:atk`, `pool:prod` 各100ペア, ~1時間）で `scale ∈ {0.25, 0.5, 1.0}` を1軸比較。
  - 確定：**1,200ペア局 @ 120kノード（本番予算）** vs 無変更の本番 `Switch`（~3〜4時間）。
  - **合格基準**: 複合スイートで**敗戦数を相対 15〜20% 以上削減**（$p < 0.02$ 片側ペア検定）、かつどの対戦相手カテゴリでも顕著な悪化なし。

### Phase 3.5：反復 DAgger / 自己対戦 ＋ 1ステップ Bellman TD（OOD 撲滅＆先読み地平拡張）
- **学習対象**: `Switch + SearchNet_v1` 自身が作る新局面分布（Goodhart の弱点地形を含む）上で `VNet_v3` → `SearchNet_v2` を更新。さらに25秒途中で生存した局面に対し、3〜5秒先の $\max_a Q_{25}^{\text{target}}(s_{t+4s}, a)$ を混ぜる **1ステップ Bellman TD** で「2〜3手先のREN準備」まで価値を逆伝播させる。
- **データ量・計算時間**: 新ボットで 2,000局＋高速プローブ 25k局面（~3時間 CPU）→ `VNet_v3`（5分 GPU）→ `SearchNet_v2`（2分 GPU）。
- **ゲート G3-2**: 1,200ペア局 @ 120k vs 本番 `Switch` および Phase 3-1。Phase 3-1 をさらに上回り、本番比で**累積 25〜35% 以上の敗戦削減**（$p < 0.01$）。

### Phase 4：待ち（`W(p, δ)`）と相殺タイミングの学習
- **学習対象**: 待ち候補（`WaitKind::{Max, BeforeConfirm, BeforeOppClear, BeforeCap}` vs 即時ロック `None`）の `dq_wdl`。起床後ポリシーに強力な `VNet_v3 + SearchNet_v2` を使うことで、待ちの真価（T保持相殺・相手消去硬直狙い）を引き出す。
- **安価なターゲット生成法**:
  - **高緊張フィルタ**: `incoming > 0 || fc_lines >= 2 || opp.ren >= 1 || me.height >= 12` の局面（全体の ~15%）のみ待ちフォークを採取。
  - **短縮地平（12〜15秒）**: 待ちの効果は5〜12秒で決着するため、ホライゾンを15秒に短縮 → **2.0〜2.5 core-s/pos**。**20,000 待ちフォーク局面 ≒ 1.5〜2時間 CPU**。
- **ゲート G4**: 1,200ペア局 @ 120k（`V3_VNET_WAIT=1` vs Phase 3.5 待ち無し）。特に `pool:atk` / `pool:openren` で敗戦をさらに **相対10%以上（または絶対 ≥1.5%p）削減**（$p < 0.05$）。

### Phase 5：相手REN予測（`fc10`）充填・レガシールール撤去・本番統合
- **内容**: `ENCODE_VERSION=5` に予約済みの `fc10_mean/top`（10秒粗予測）を充填して相手のREN準備を早期検知。その後 `V3_PRED`・`V3_PLAN`・`V3_REND` を**1個ずつ**外して非劣化ゲートで確認（`V3_SURV=2` / 窒息安全網は最後まで保持）。リアルタイム/WASM 用の事前計算待ちテーブル（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/WAIT-THEORY.md) §10）を整備。
- **最終リリースゲート G5-PROD**: 2,000ペア局 @ 120k（全4スイート＋未知シード/相手構成）、全カテゴリで敗戦明確削減・計算時間上限内・クラッシュゼロ。

---

## 3. 各フェーズの撤退基準（Kill Criteria）

| フェーズ | 中止・方針転換を発動する具体的数値条件 | 発動時のピボット（次の手） |
|---|---|---|
| **Phase 2A** | ① held-out fork で `delta_q_vs_v >= 0.0` または `normal_start` `Pearson_r < 0.05`<br>② `--ablate-plane all` の変化が `Δq_ce < 0.003` かつ `ΔAUC < 0.015`<br>③ モード選抜で敗戦が `+1.5%p` 以上悪化 | ①②は**現行 Conv2d のままデータ増量を即中止**し、スカラー・ドロップアウト＋構造プレーン追加へ設計変更。③は `Tools`/推論パリティとロールアウト忠実度を調査。 |
| **Phase 2B** | ① 35k高速プローブ＋盤面読取対策後も `--ablate-plane` で `Δq_ce < 0.005`、または `StartStack` kill/die AUC が両方 `< 0.72`<br>② 高速ロールアウト（軽量 `surv_fork`）が 200局面フル予算検証と強シグナル部（$\|d\|>0.25$）で符号一致率 `< 75%` | ①なら `K=1` ノイズ過多または表現力不足と判定し、`K=4` 少数精鋭プローブまたは列構造エンコーダに変更。②ならロールアウト予算を一段引き上げてから本収集。 |
| **Phase 3 / 3.5** | ① `SearchNet` 蒸留のターン内ペア順位一致率 `< 72%`（または Spearman `< 0.65`）<br>② **ハードキル**: DAgger 2反復後も `SearchNet + VNet` が 120k 本番比で**敗戦 10%相対削減未満** | ①なら `SearchNet` 特徴・隠れ幅を拡張してから対局へ。②なら「CPU 30k 探索＋軽量蒸留」路線を打ち切り、**RTX 5060 GPU バッチ推論による直接 MCTS（128〜512ノード/手で `VNet` を直接評価）**へ方針転換する。 |
| **Phase 4** | ① 20k高緊張待ちフォークで `delta_q_vs_v >= -0.003` またはオフライン `delta_vs_rule <= 0`<br>② オンライン G4 で敗戦削減 `< 0.5%p`（または対 `pool:switch` 悪化） | `waitcand` の締切設計を見直すか、待ち学習は棚上げし Phase 3.5 モデルを本番昇格させる。 |

---

## 4. 今すぐ並列で動かす作業 ＆ `mf_p2a_r1` 完了後の次アクション（1〜2手）

### 今すぐ並列で着手すること（重CPU不要・本番コード無変更）
`mf_p2a_r1` の残り収集時間（~1〜1.5時間）と完全並列で、**下の DeepSeek ジョブを1本走らせる**。
- 目的：`mf_p2a_r1` が終わった瞬間に、上記3バグを踏まずに **正しい Phase-2A 学習（`v1_h25.az` 初期化・`--pol-weight 0`・`--wdl-horizon-ms 25000`・`--max-dloss 0.08`）** と、最重要診断である **`--ablate-plane` 盤面読取テスト ＆ 行動別 ROC-AUC 出力** を一撃で回せる状態にする。
- 純粋に Python＋シェルスクリプト＋ユニットテストのみ（Rust / 本番ボットは1行も触らない）。所要 ~30〜45分で `mf_p2a_r1` 完了前に仕上がる。

### `mf_p2a_r1` 完了後の Claude の exact 次アクション（2手）

1. **アクション1（GPU 学習＋診断、所要 ~5分、重CPU不要）**:
   - 下の DeepSeek ジョブの成果を統合し、`py -3.11 -m unittest train/test_az_eval.py -v` と `train_phase2a.sh --dry-run` を通す。
   - `data/mf_p2a_r1` に対し、`v1_h25.az` を初期重みとして Phase-2A 学習＋盤面アブレーション診断を実行する：
     - 必須引数：`--init-az models/az/h25/v1_h25.az`、`--arch-flags "--variant conv2d --channels 16,24,24,16 --strides 1,2,1,1 --pool 2,5 --hs 128"`、`--pol-weight 0 --q-weight 1.0 --wdl-horizon-ms 25000 --max-dloss 0.08 --run-ablate-plane`（Stage 1 凍結V と Stage 2 `--p1-data data/p1` の両方を比較し、`--max-dloss 0.02 / 0.08 / 1.0` の `rule_override` 差分も取得）。
   - 結果（特に `delta_q_vs_v`、`normal_start.by_rule`、`StartStack` kill/die AUC、`--ablate-plane all` による Δ）を Neon へ報告する。
2. **アクション2（空いた CPU の即時活用：条件付き選抜マッチ 1本、所要 ~50分）**:
   - **A/B 実行根拠（ユーザー規則に基づく事前説明）**:
     - *(a) Phase-2A 選抜（オフライン G2A 通過時）*:
       - **問題**: 現行本番は手書きの `V3_PRED` / `V3_PLAN` / `V3_SURV=2` 閾値のみで REN 開始・発火・中断を判断しており、25秒交換価値 $S_3$ に基づく学習済み `Q_25` で置き換えた際に実戦の敗戦数が減るか未検証。
       - **検証する問い**: `V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=0 V3_VNET_LAMBDA=3 V3_VNET_MAX_DLOSS=0.08`（`V3_VNET_EPS` はオフライン最良値）で `pool:switch` 400ペア局 @ 30kノードを打ったとき、本番 `Switch` 比で敗戦数が悪化しないか／減るか？
     - *(b) オフライン G2A が未達（または (a) 完了後に Neon 返信待ちの空きCPUがある場合）→ Track 2B-1 衛生検証の1本目*:
       - **問題**: 現行スタッカーの固定 `-1800` ライン消去ペナルティ（`V3_STACK_CLEARPEN=30`, [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md) §2.2）が、1列消去で安全に積み直せる局面や `Q_25(StartStack)` の連続性を阻害している疑いがある。
       - **検証する問い**: `V3_STACK_CLEARPEN=10` 単独変更で `pool:switch` 400ペア局 @ 30kノードを打ったとき、本番 `Switch`（`30`）比で敗戦数が減るか？
   - Neon がアクション1の `--ablate-plane` 結果を見て、Phase 2B の高速プローブ収集器（`modefork` 片側カウンタファクチュアル＋軽量 `surv_fork`）および盤面読取強化の DeepSeek BRIEF を次チェックで確定する。

---

### 並列投入する DeepSeek BRIEF（今すぐ起動可・本番無変更）

````markdown
# DeepSeek Job Brief: Phase-2A Diagnostics (`--ablate-plane`, per-action AUC) & `train_phase2a.sh` Horizon/Policy Fixes

## Goal
Prepare the Python evaluation and Phase-2A training driver so that as soon as `data/mf_p2a_r1` finishes collecting, we can:
1. Train Phase-2A cleanly on 25 s horizon targets (`--wdl-horizon-ms 25000`) with pure Q loss (`--pol-weight 0`, avoiding `K=1` Boltzmann policy Jensen distortion) and configurable `--max-dloss` / `--lambda-val`.
2. Measure whether the trained `VNet` actually reads the 24x10 2D board planes for `Q_25(StartStack)` / `Q_25(Normal)` via a clean `--ablate-plane` diagnostic in `train/az_eval.py`.
3. Inspect per-action `kill_25` / `die_25` ROC-AUC and `normal_start` metrics broken down by the production rule's choice (`rule == Normal` vs `rule == StartStack`).

Production Rust binaries and models MUST NOT be touched. This job modifies ONLY Python/shell files and Python unit tests.

## Files to Read (copy these into the job workspace)
- `train/az_eval.py`
- `train/test_az_eval.py`
- `runs/az/train_phase2a.sh`
- `train/az_data.py` (read-only reference)
- `train/az_model.py` (read-only reference)
- `train/az_train.py` (read-only reference, verify CLI flags `--wdl-horizon-ms`, `--pol-weight`, etc.)
- `models/az/layout.json` (read-only reference)

## Exact Changes Required

### 1. `train/az_eval.py`
1. **Add `--ablate-plane` CLI flag**:
   - `ap.add_argument("--ablate-plane", default="none", choices=["none", "all", "me", "opp", "cand"], help="zero out 24x10 board plane(s) in net inputs before forward pass to diagnose 2D board reliance")`
   - Pass `ablate_plane=args.ablate_plane` into `run_evaluation(...)` (default `"none"` so existing callers keep exact behavior).
   - Inside `run_evaluation`, right after constructing `st_np` (and `ca_np` when `not state_only`), work on copies (never mutate cached dataset arrays in place) and zero out the exact board-plane slices using `L`:
     - `plane_len = int(L["PLANE"])` (240)
     - `side_len = int(L["SIDE"])`
     - `cand_plane_off = int(L["CAND_MODES"]) + 8` (verify against `dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2` at line 1233)
     - If `ablate_plane in ("me", "all")`: `st_np[:, 0:plane_len] = 0.0`
     - If `ablate_plane in ("opp", "all")`: `st_np[:, side_len:side_len + plane_len] = 0.0`
     - If `(not state_only) and ablate_plane in ("cand", "all") and ca_np.shape[0] > 0`: `ca_np[:, cand_plane_off:cand_plane_off + plane_len] = 0.0`
   - Do NOT alter `extract_heuristic_features` / baseline inputs (baselines stay on original unablated states so deltas remain directly comparable).
   - Record `ablate_plane=str(args.ablate_plane)` in `report["config"]`.
   - In `render_report`, if `report["config"].get("ablate_plane", "none") != "none"`, print a prominent line near the top:
     `ablate_plane: <mode>  (24x10 board plane(s) zeroed in net input only)`

2. **Fix hardcoded `3.0` in section 4 candidate `q_score` (`run_evaluation` + `render_report`)**:
   - At lines ~1319 and ~1405 in `run_evaluation`, replace `3.0` with `float(lambda_val)`:
     - `q_score = q_prob[:, 0] - float(lambda_val) * q_prob[:, 2]`
     - `targ_sc = tgt[valid, 0] - float(lambda_val) * tgt[valid, 2]`
   - In `render_report` (around line ~1943), display `report['config'].get('lambda_val', 3.0)` (formatted cleanly with `:g`) instead of hardcoded `3`.

3. **Add per-action kill/die AUC and `normal_start.by_rule` breakdown in `build_fork_lift` & `render_report`**:
   - Add a small helper `_action_wdl_stats(q_a, cw_a)` taking `[n, 3]` predicted probs `q_a` and `[n, 3]` empirical WDL `cw_a`:
     - If `n == 0`: return `{n: 0, pred_kill_mean: None, emp_kill_mean: None, pred_die_mean: None, emp_die_mean: None, roc_auc_kill: None, roc_auc_die: None}`.
     - Otherwise compute means of col 0 (`kill`) and col 2 (`die`), plus `roc_auc(cw_a[:, 0] >= 0.5, q_a[:, 0])` and `roc_auc(cw_a[:, 2] >= 0.5, q_a[:, 2])` (using the existing `roc_auc` function, which safely returns `None` if a class has 0 positives or 0 negatives).
   - In `build_fork_lift`:
     - Under `normal_start`, add `"per_action"`: `{"Normal": _action_wdl_stats(q[:, 0], cw[:, 0]), "StartStack": _action_wdl_stats(q[:, 1], cw[:, 1])}`.
     - Under `normal_start`, when `normal_rule` is present with matching length, add `"by_rule"` with keys `"rule_Normal"` (`rule == 0`) and `"rule_StartStack"` (`rule == 1`). For each split, report:
       - `n`, `pred_d_mean` (`mean(d_pred)`), `emp_d_mean` (`mean(d_emp)`), `d_pearson_r` (`pearson_r(d_pred, d_emp)`), `Normal`: `_action_wdl_stats(...)`, `StartStack`: `_action_wdl_stats(...)`.
     - Under `stack_step`, add `"per_action"`: `{"Stack": _action_wdl_stats(q[:, 0], cw[:, 0]), "Fire": _action_wdl_stats(q[:, 1], cw[:, 1]), "Abort": _action_wdl_stats(q[:, 2], cw[:, 2])}`.
   - In `render_report` section 7:
     - Under `normal_start`, render compact 1-line-per-action `per_action` stats (`predK/empK/AUC_K`, `predD/empD/AUC_D`) and a compact `by_rule` block (`rule_Normal`, `rule_StartStack`: `n`, `pred_d`, `emp_d`, `r`, `Start AUC_K/AUC_D`).
     - Under `stack_step`, render compact 1-line-per-action `per_action` stats (`Stack`, `Fire`, `Abort`).

### 2. `runs/az/train_phase2a.sh`
Keep full backwards compatibility when new flags are omitted, and add:
1. `--wdl-horizon-ms <ms>` (default `0`):
   - Validate non-negative integer.
   - When `WDL_HORIZON_MS > 0`, append `--wdl-horizon-ms "$WDL_HORIZON_MS"` to:
     - Stage 2 `train/az_train.py` command
     - Stage 1 `train/az_eval.py` command
     - Stage 2 fork `train/az_eval.py` command
     - Stage 2 Phase-1 `train/az_eval.py` command
2. `--lambda-val <f>` (default `3.0`) and `--max-dloss <f>` (default `0.02`):
   - Pass `--lambda-val "$LAMBDA_VAL" --max-dloss "$MAX_DLOSS"` to all fork `az_eval.py` calls (Stage 1 and Stage 2).
   - Print these exact values in `GATE_CMD` (`V3_VNET_LAMBDA=$LAMBDA_VAL V3_VNET_MAX_DLOSS=$MAX_DLOSS`).
3. Fix `V3_VNET_POL_W` in `GATE_CMD`:
   - If `POL_WEIGHT` is numerically zero (`0`, `0.0`, `0.00`, etc.), set `GATE_POL_W=0`; otherwise `GATE_POL_W=0.1`. Use `V3_VNET_POL_W=$GATE_POL_W` in `GATE_CMD`.
4. Add `--run-ablate-plane` boolean flag (default `0` / off):
   - When enabled, after Stage 1 fork eval (and after Stage 2 fork eval when `--p1-data` is set), run an additional `train/az_eval.py` command with `--ablate-plane all` writing to:
     - `$OUT_DIR/eval_stage1_fork_ablate_plane.json`
     - `$OUT_DIR/eval_stage2_fork_ablate_plane.json`
   - When `DRY_RUN != 1`, print a concise Python one-liner delta summary comparing the normal fork report vs the plane-ablated report (`q_ce`, `delta_q_vs_v`, `StartStack roc_auc_kill`, `StartStack roc_auc_die`).
5. Update `usage()` and header comments to document all new options cleanly.
   - Note: Do NOT change the existing default `ARCH_FLAGS` value if any existing test asserts it, OR check if any script/test depends on it — keeping defaults backwards-compatible while letting callers pass `--arch-flags`, `--wdl-horizon-ms 25000`, `--pol-weight 0`, `--max-dloss 0.08`, `--run-ablate-plane` is safest.

### 3. `train/test_az_eval.py`
Add focused CPU-only unit tests (using synthetic `.azd` data and fast fake nets, matching the file's existing style):
1. `test_ablate_plane_modes`: Build a tiny stub net whose V logits read `st[:, 0:PLANE]` and `st[:, SIDE:SIDE+PLANE]` and whose Q logits read `ca[:, CAND_MODES+8:CAND_MODES+8+PLANE]`. Verify:
   - `"none"` produces non-zero plane-driven outputs;
   - `"me"` zeros only `me` plane contribution;
   - `"opp"` zeros only `opp` plane contribution;
   - `"cand"` zeros only `cand` plane contribution (leaving `V` unchanged);
   - `"all"` zeros all three, does NOT mutate the underlying dataset array, and records `report["config"]["ablate_plane"] == "all"` plus renders the header note.
2. `test_section4_uses_lambda_val`: Verify `run_evaluation(..., lambda_val=1.0)` vs `lambda_val=5.0` changes `mean_within_pos_q_score_std` and `fork_pearson_r` / `fork_top1_agreement` accordingly (proving `3.0` is no longer hardcoded).
3. `test_fork_lift_per_action_auc_and_by_rule`: Construct synthetic `normal_start` (with mixed `rule == 0` and `rule == 1`, binary empirical `kill`/`die` outcomes) and `stack_step` fork records; verify exact `per_action` means and `roc_auc_kill` / `roc_auc_die`, exact `by_rule` counts and `d_pearson_r`, and verify `render_report` prints them without error and JSON serializes cleanly via `_json_safe`.
4. `test_train_phase2a_dry_run_flags` (if bash is available in the test environment; gracefully skip only if `bash` is unavailable): Run `runs/az/train_phase2a.sh --dry-run` both with legacy flags (verify backwards compatibility) and with `--wdl-horizon-ms 25000 --pol-weight 0 --max-dloss 0.08 --lambda-val 3 --run-ablate-plane --p1-data ...` (verify `--wdl-horizon-ms 25000` appears in Stage 2 train + eval commands, `--ablate-plane all` appears, and `GATE_CMD` contains `V3_VNET_POL_W=0`, `V3_VNET_MAX_DLOSS=0.08`, `V3_VNET_LAMBDA=3`).

## Tests That Must Pass
- `py -3.11 -m unittest train/test_az_eval.py -v` (every existing + new test must pass with 0 failures and 0 errors)
- `bash -n runs/az/train_phase2a.sh` (syntax check passes)
- Dry-run check of `runs/az/train_phase2a.sh` with both default flags and new flags (`--wdl-horizon-ms 25000 --pol-weight 0 --max-dloss 0.08 --run-ablate-plane`).

## How to Measure & What to Write in `results.md`
1. Exact list of modified files and summary of every change.
2. Full test output of `py -3.11 -m unittest train/test_az_eval.py -v` (pass count and elapsed time).
3. Output of `bash -n runs/az/train_phase2a.sh` and the exact `--dry-run` stdout for the 25 s `--pol-weight 0 --max-dloss 0.08 --run-ablate-plane` invocation.
4. Any edge cases verified (e.g., `state_only=True` + `--ablate-plane all`, empty `rule_StartStack` split, single-class empirical `kill`/`die` returning `roc_auc=None` safely).
````
