## 結論（判定）

**条件付き GO（収集を続行する）。**
G4-1〜G4-7 はすべて健全に通っており、データ品質上の致命傷はない。失敗した G4-8（速度・容量）の主因はデータ形式ではなく、**(1) [actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L258) の不要計算バグ（記録しない手番でも毎手 `encode_tools` を呼んでいる）、(2) `--normal-stride 4` による過剰サンプリング、(3) 100 試合シャード境界の末尾待ち、および 16 スレッド制限**である。

**float16 化（フォーマット変更）は今夜はやらない。** 空き容量は 186 GB ありディスクは制約ではない一方、12:00 までの残り 4.5 時間が唯一の制約であるため、フォーマット変更に 30〜60 分とバグのリスクを払うべきではない。代わりに **Claude が 5〜10 分で入れられる [actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L253-L291) の 10 行修正＋引数調整** で容量を約 43% 削減・速度を約 1.4〜1.6 倍にし、**既存パイロット 200 試合＋新規 2,400 試合（計 2,600 試合、約 30.5 万レコード）** を集めて予定どおり 12:00 までに $V(s)$ 学習・アーキテクチャ比較・`modefork --agree` まで完了させる。

---

## 1. 収集の継続方針・設定変更・コード修正仕様・G4-8 緩和

### 1-1. 実測 421.2 MB / 19.7 分の内訳と根本原因
- **容量（421.2 MB / 200 試合）の内訳**：
  - 全 36,546 レコードのうち、`cands`（254,773 行 × 299 × 4B）= **304.7 MB（72.3%）**、`state` + ヘッダ/aux（36,546 × 3,160 B）= **115.5 MB（27.4%）**、`policy` = **1.0 MB（0.2%）**。
  - モード別では **Normal レコード約 21,855 件だけで 346.9 MB（82.4%）** を占めている（平均試合長が想定の 120–150 秒ではなく **209.74 秒 ≒ 500 手/試合** あり、`--normal-stride 4` では約 1.5 秒ごとに強相関の Normal 局面を 109 件/試合も保存しているため）。
  - 一方 Stack（33.6 MB = 8.0%）、Ren（10.4 MB = 2.5%）、SelfPlay side1（30.6 MB = 7.3%）は合計でも全体の 17.6% しかない。
- **速度（5.90 s/試合 @ 16 スレッド = 94.4 コア秒/試合）の 4 大要因**：
  1. **[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L258) の無駄計算（最大要因）**：`ActorBot::choose_action` が `take` 判定より前に **毎手無条件で `self.sw.encode_tools(v, Default::default())` を呼んでいる**。[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L835-L854) の `encode_tools` は 1 回ごとに **5,000 ノード相手予測 `OppFc` + 両者計 16 本の REN ロールアウト（[renfeat.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/renfeat.rs#L24) の `EXP_SAMPLES=8` × 2 側）+ `visible_ren` × 2 + `pc::plan_now`** を走らせる。記録しない 75%（stride 8 なら 87.5%）の手番の結果をそのまま捨てている（なお side1 の `OppStateRecorder` 側 L349-352 は正しく `if take` でガード済み）。
  2. **`--normal-stride 4` による `record_candidates` 負荷**：記録する Normal 手番のたびに 6,000 ノードの `stack_search_capped` と約 10.6 候補分の `pv_line_filled` が走る（109 回/試合 ≒ 65 万ノード/試合の追加探索）。
  3. **シャード境界の末尾待ち**：[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L664-L690) はシャードごとに全スレッドを `join` する。引き分け 8%（600 秒完走 ≒ 1 スレッド 4〜4.5 分）が 100 試合シャードの終盤に当たると他スレッドが丸々待機する。
  4. **スレッド数 16 / 24 論理 CPU**：ノート PC の熱制限と後段の GPU 学習用余力を考慮しつつ **20 スレッド** まで引き上げ可能。

### 1-2. 必須の軽量コード修正（Claude が直接実施、5〜10 分、本番ボット無変更）
- **対象ファイル**：[bench/src/bin/actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L253-L291) のみ（`lib.rs`・`azdata.rs`・本番 `Switch` は一切触らないため `fixed20` / `swfixed` への影響ゼロ）。
- **修正内容**：
  1. L258 の `let tools_before = self.sw.encode_tools(v, Default::default());` を削除。
  2. `if force_wait_now { ... }` 内（L268）で `let tools_before = self.sw.encode_tools(v, Default::default());` を呼んで `try_force_wait` に渡す。
  3. `if take { ... }` 内（L284）で `self.sw.encode_tools(v, Default::default())` を呼び、`self.sw.choose(v)` で書き換わり得る 3 欄だけ決定前値（`mode_before`, `sp_before`, `well_before`）へ戻してから `state_with_tools` に渡す（`v: &View` は不変、他の欄は `v` のみから決まるため **出力 `.azd` は修正前とビット完全一致**）：
     ```rust
     if take {
         let mut tools_before = self.sw.encode_tools(v, Default::default());
         tools_before.mode = match mode_before {
             Mode::Normal | Mode::Done => 0,
             Mode::Stack => 1,
             Mode::Ren => 2,
         };
         tools_before.stacked = sp_before as f32;
         tools_before.well1 = if mode_before != Mode::Normal
             && mode_before != Mode::Done
             && (0..10).contains(&well_before)
         {
             (well_before + 1) as u8
         } else {
             0
         };
         let state = self.state_with_tools(v, &tools_before);
         let (list, chosen_idx) = self.sw.record_candidates(
             v, mode_before, well_before, &m, chosen_cmode, self.k_cands, self.wait_cands,
         );
         self.push(v, dec, state, &list, chosen_idx, if forced_here { FLAG_FORCED } else { 0 }, atk_before);
     }
     ```
- **検証**：`cargo test -p bench --bin actor --no-default-features` が全通すること（既存スモーク・決定性テスト含む）。

### 1-3. 変更後の収集設定（本番環境 `runs/long1/env.sh`、`V3_TIMECAP=600000` は厳守）
| 項目 | パイロット | 本収集（変更後） | 理由 |
|---|---|---|---|
| **試合数** | 200 | **2,400**（10:20 前に完了なら **3,000** へ自動再開） | パイロット 200 試合と合算で **2,600〜3,200 試合（有効約 30〜37 万レコード、検証 260〜320 試合）**。約 12 万パラメータの $V(s)$ 学習に十分 |
| **スレッド** | 16 | **20** | 24 論理 CPU のうち 4 論理 CPU を OS・熱余裕・10:20 からの並列 GPU 学習用 `fetch_batch` に残す |
| **出力先 / `seed0`** | パイロット dir | `data/az_p1_main` / **`100000`** | パイロットと完全に独立なシード・ディレクトリにし、シャードサイズ変更によるスキップ事故を防ぐ（学習時は `--data <PILOT_DIR> data/az_p1_main` で両方読む） |
| **`--shard-games`** | 100 | **200** | 20 スレッド × 10 試合/スレッドで末尾待ちを半減しつつ、1 シャード約 12〜15 分の粒度と 250 MB 程度のメモリ負荷に抑える |
| **`--normal-stride`** | 4 | **8** | 強相関な Normal 記録と 6k 土台探索負荷・容量を半減（モード遷移 `StartStack` は 100% 記録のまま）。まだ 55 件/試合（約 3 秒おき）ある |
| **`--stack-stride` / `--ren-stride`** | 2 / 3 | **2 / 3（維持）** | `modefork` 葉評価で最も重要な土台・REN 局面を厚く保つ（容量比は計 10.5% と軽い） |
| **`--opp-stride`** | 4 | **6** | `--normal-stride 8` 下で SelfPlay の side0（~80 件/試合）と side1（~80 件/試合）を 1:1 に揃え、SelfPlay の過剰重み付けを防ぐ |
| **`--cands`** | 8 | **8（維持）** | `Switch::candidates` / `modefork` の `CAND_K=8` と分布一致を維持。`4` に落としても節約は 2,400 試合で 0.5 GB のみなので変えない |
| **フォーマット（float16）** | v2 f32 | **変更なし（v2 f32 維持）** | 空き 186 GB に対して本収集 2,400 試合で **約 2.9 GB**（31 GB RAM のページキャッシュに丸ごと収まる） |

- **G4-8 基準の緩和（確定値）**：
  - **容量上限**：`120 MB / 200 試合` → **`<= 280 MB / 200 試合`**（見込み ~240 MB / 200 試合、2,400 試合で ~2.9 GB、パイロット込み計 ~3.3 GB）。
  - **速度上限**：`12 分 / 200 試合（3.60 s/試合）` → **`<= 16 分 / 200 試合（4.80 s/試合）`**（見込み 3.5〜4.3 s/試合）。`shard_0000.azd`（200 試合）完了時点で Claude が所要時間とサイズを確認し、`> 16 分` なら 10:55 ハード停止に任せて完了シャード分だけで学習へ進む（`actor` は `.tmp` → 原子リネームのため途中停止しても完了済みシャードはすべて有効）。
  - **補足（`game_id` と検証分割）**：パイロットと `data/az_p1_main` はどちらも `game_id` が 0 始まりだが、`seed0` が完全に別であり、[az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L343) の分割は `game_id % 10 == 0` のみで行うため **train/val 間の試合リークはゼロ**（表示上の `unique_games` だけ 200 少なく出る点は無害）。

---

## 2. 12:00 までの新タイムテーブル（重 CPU 排他・GPU 並列前提）

現在 **07:28**。重 CPU ジョブ（`actor` と `modefork`）は一切重ねず、RTX 5060 での GPU 学習のみ `actor` 終盤と並列化する（`actor` が `.azd.tmp` 経由で原子書き出しするため [az_data.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_data.py#L161-L162) との競合はない）。

| 時刻 | 作業内容 | リソース | 目標 / ゲート |
|---|---|---|---|
| **07:28 – 07:38** | [actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L253-L291) の 10 行修正・`cargo test`・`cargo build --release` | 軽 CPU | テスト全通・リリースビルド完了 |
| **07:38 – 07:53** | 本収集 `actor` 開始（2,400 試合）。`shard_0000.azd`（最初の 200 試合）完了時にサイズ・実測速度をログ確認（**止めずに続行**） | 重 CPU (20T) | `shard_0000.azd <= 280 MB`、目安 `<= 16 分` |
| **07:53 – 10:50** | 本収集 `actor` 継続（`shard_0001`〜`shard_0011`）。10:20 前に 2,400 試合が完了したら試合数 `3000` で同一コマンドを再実行して自動再開。**10:55 ハード停止**（進行中シャードが 10:55 に間に合わなければ打ち切り） | 重 CPU (20T) | パイロット込み **2,400〜3,200 試合**（~27〜37 万レコード） |
| **10:20 – 10:50** | **【GPU 並列】** 完了済みシャード＋パイロットで 3 条件を比較学習（各 12 epoch、`--device cuda`）：① `conv2d` 純 V（`--q-weight 0.0`）、② `conv1d` 純 V（`--q-weight 0.0`）、③ `conv2d` V+Q（`--q-weight 1.0`） | **GPU**（`actor` 並列） | `val_v_ce` / `val_v_brier` / `val_loss_auc` / `val_died20_auc` で最良の `(variant, q_weight)` を選定（[az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py#L166-L168) で `trunk`/`hs` が共有のため `q_weight` の有無を比較する） |
| **10:55 – 11:10** | **`actor` 完全停止確認** → 全完了シャード＋パイロットで最良設定の最終ネット `models/az/v1_best.az` を学習（15 epoch、`--device cuda`）＋ `azcheck check` ＋ `azcheck speed` | GPU → 軽 CPU | `state_max_diff <= 1e-5`、`cand_max_diff <= 1e-5`、定数事前分布を明確に上回る `val_v_ce` / `val_loss_auc` |
| **11:10 – 11:50** | **Gate G6：`modefork --agree`**（重 CPU 単独、20 スレッド、40 試合、`--opp mix`、`--vnet models/az/v1_best.az`、`--k 4 --horizon-ms 15000 --rollout-nodes 6000`）。1 本目（約 10–15 分）完了後、残り時間に応じて追加 1 本を実行：① `pearson_r < 0.70` なら **`--k 8`** で再計測、② `>= 0.70` なら **同じ 40 試合で `--vnet` なし対照**（葉評価の効き目を実測）または `--k 8` 比較 | **重 CPU 単独 (20T)** | `forced_miss == 0`、`normal_start`・`stack_step` の Pearson $r \ge 0.70$ 達成条件（$K, H$）を確定 |
| **11:50 – 12:00** | 学習ログ・`azcheck`・`modefork --agree` の数値を集計し Check 3 報告を作成 | 軽 CPU | 12:00 締め（Phase 2 分岐収集の GO/NO-GO 判断材料を完備） |

---

## 3. 監査数値（G4-1〜G4-8）で気になる点・確認事項

1. **`Abort = 0`（候補提示 3,232 回・採用 0 回）と `Pc` 採用 0 回（候補提示 130 回）**
   - **原因はバグではなく本番仕様**：[runs/long1/env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh) では `V3_ABORT`・`V3_DEADMAX`・`V3_SABORT`・`V3_STRICT`・`V3_PC` がすべて未設定のため、本番 `Switch`（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L3124-L3335)）には土台中断（`Abort`）や `Pc` を選ぶ経路がそもそも存在しない。
   - **影響と対策**：
     - Phase 1 の主目的である状態価値 **$V(s)$（`modefork --vnet` が呼ぶのは `eval_state` のみ）には一切悪影響なし**。
     - 一方、`Q(s, Abort)`・`Q(s, Pc)` には Phase 1 データで一度も勝敗教師が付かない（`dq_reg` で $V(s)$ へ縮退するだけ）。したがって **Phase 1 ネット単体をそのまま `VNetChooser` でモード切替に投入してはいけない**。`Abort` と `Pc` の教師信号は設計どおり Phase 2 の [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L428-L446)（`StackStep` の `Stack/Fire/Abort` 3 択分岐および `NormalStart` の `Pc` 分岐）で与える。Phase 1 の `actor` にランダム中断強制を足すのは $V^{\pi_{\text{prod}}}(s)$ を汚すため **やらない**。
2. **敗率 28.5%（`W 127 / L 57 / D 16`、引き分け率 8.0%）**
   - **全く異常なし（むしろ $V(s)$ 学習に理想的な分布）**。対戦相手ミックス（[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L35-L38)）は `SelfPlay 40%`（対称戦で期待敗率 ~46% ≒ 37 敗）+ `ProdOpp 20%`（~2–3 敗）+ `Attack 25%`（~6–7 敗）+ `OpenRen 15%`（~7–8 敗）で理論合計 **~54–58 敗（27–29%）**。実測 57 敗（28.5%）は理論値どおり。さらに SelfPlay の side1 記録により勝敗バランスが適度に広がり、$V(s)$ の `P(loss)` / `died20` 校正が良くなる。引き分け 8.0%（`censored20` 0.73%）も十分に低く、`V3_TIMECAP=600000` はそのまま維持すべき。
3. **`max_ren60 >= 5` が 25,520 / 36,546（69.8%）、`StartStack 376` vs `Fire 357`**
   - [core/src/game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L317-L325) および L433 で `ren_peak` が毎ティック正しくリセットされていることを確認済み（バグなし）。`starts/game = 1.88` に加えて Stack/Ren 手番のストライドが細かく、かつ `V3_RESTARTS=3` があるため 60 秒前方窓で 5 REN 以上が 7 割に入るのは妥当。`StartStack 376` に対し `Fire 357`（94.9%）の差 19 件は積み中決着であり正常。
4. **その他確認済みで問題ない点**
   - G4-5 の `Tools` 発火率（`fc_lines>0` 67%, `ren_exp>0` 98%, `opp_burst>0` 78%, `stack/ren with well` 15%）はすべて期待範囲内。
   - **任意確認（ブロッカーではない）**：`shard_0000.azd` 確認時に `az_data.py` のサマリで `W/D/L share` と `candidates mean` を一度ログに残しておくと、後の訓練ログと突き合わせやすい。

---

## 4. 正確な実行コマンド一覧

### Step A：07:28–07:38（`actor.rs` 修正後のテスト＆ビルド）
```bash
cargo test -p bench --bin actor --no-default-features
cargo build --release -p bench --bin actor --no-default-features
```

### Step B：07:38–10:50（Phase 1 本収集・2,400 試合、10:20 前に終われば 3,000 試合へ自動再開）
```bash
mkdir -p logs data/az_p1_main models/az
source runs/long1/env.sh
target/release/actor 2400 20 100000 data/az_p1_main \
  --me "$ME" --shard-games 200 \
  --normal-stride 8 --stack-stride 2 --ren-stride 3 --opp-stride 6 \
  --cands 8 --ban-prob 0.30 --ban-min-ms 0 --ban-max-ms 20000 \
  --force-prob 0.0 --force-wait-prob 0.0 \
  2>&1 | tee logs/actor_p1_main.log
```
*(10:20 前に完走した場合のみ、同じディレクトリ・同じシードで試合数だけ `3000` に変更して再実行。既存シャードは自動スキップされ `shard_0012` から続く。10:55 でハード停止)*
```bash
source runs/long1/env.sh
target/release/actor 3000 20 100000 data/az_p1_main \
  --me "$ME" --shard-games 200 \
  --normal-stride 8 --stack-stride 2 --ren-stride 3 --opp-stride 6 \
  --cands 8 --ban-prob 0.30 --ban-min-ms 0 --ban-max-ms 20000 \
  --force-prob 0.0 --force-wait-prob 0.0 \
  2>&1 | tee -a logs/actor_p1_main.log
```

### Step C：10:20–10:50（GPU 並列：`conv2d` vs `conv1d` / 純 V vs V+Q 比較）
*`<PILOT_DIR>` は先ほどの 200 試合パイロット出力ディレクトリに置換。*
```bash
# 1) conv2d 純 V(s)
py -3.11 train/az_train.py --data <PILOT_DIR> data/az_p1_main \
  --out models/az/v1_conv2d_vonly.az --save-ckpt models/az/v1_conv2d_vonly.pt \
  --variant conv2d --epochs 12 --batch 256 --lr 1e-3 --weight-decay 1e-4 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_conv2d_vonly.log

# 2) conv1d 純 V(s)
py -3.11 train/az_train.py --data <PILOT_DIR> data/az_p1_main \
  --out models/az/v1_conv1d_vonly.az --save-ckpt models/az/v1_conv1d_vonly.pt \
  --variant conv1d --epochs 12 --batch 256 --lr 1e-3 --weight-decay 1e-4 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_conv1d_vonly.log

# 3) conv2d V+Q_chosen
py -3.11 train/az_train.py --data <PILOT_DIR> data/az_p1_main \
  --out models/az/v1_conv2d_vq.az --save-ckpt models/az/v1_conv2d_vq.pt \
  --variant conv2d --epochs 12 --batch 256 --lr 1e-3 --weight-decay 1e-4 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 1.0 --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_conv2d_vq.log
```

### Step D：10:55–11:10（`actor` 停止後、全シャードで最良構成を再学習＋`azcheck`）
*`<BEST_VARIANT>`（`conv2d` or `conv1d`）と `<BEST_Q_W>`（`0.0` or `1.0`）は Step C で `val_v_ce` 最小（同点なら `val_loss_auc` 最大）の構成を選ぶ。*
```bash
py -3.11 train/az_data.py <PILOT_DIR> data/az_p1_main 2>&1 | tee logs/dataset_p1_summary.log

py -3.11 train/az_train.py --data <PILOT_DIR> data/az_p1_main \
  --out models/az/v1_best.az --save-ckpt models/az/v1_best.pt \
  --variant <BEST_VARIANT> --epochs 15 --batch 256 --lr 1e-3 --weight-decay 1e-4 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight <BEST_Q_W> --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_best.log

target/release/azcheck check models/az/v1_best.az models/az/v1_best.io
target/release/azcheck speed models/az/v1_best.az 32
```

### Step E：11:10–11:50（Gate G6：`modefork --agree`、CPU 単独 20 スレッド）
```bash
source runs/long1/env.sh
target/release/modefork 40 20 900000 data/modefork_agree_k4 \
  --me "$ME" --opp mix --vnet models/az/v1_best.az \
  --k 4 --horizon-ms 15000 --rollout-nodes 6000 --max-per-game 4 \
  --kinds both --lambda 3.0 --tau 0.15 --agree \
  2>&1 | tee logs/modefork_agree_k4.log
```
*1 本目の結果と残り時間に応じた 2 本目（11:50 までに収まる場合のみ）：*
```bash
# ケース 1: k=4 で normal_start または stack_step の pearson_r < 0.70 の場合 -> k=8 を検証
source runs/long1/env.sh
target/release/modefork 40 20 900000 data/modefork_agree_k8 \
  --me "$ME" --opp mix --vnet models/az/v1_best.az \
  --k 8 --horizon-ms 15000 --rollout-nodes 6000 --max-per-game 4 \
  --kinds both --lambda 3.0 --tau 0.15 --agree \
  2>&1 | tee logs/modefork_agree_k8.log

# ケース 2: k=4 で両方 pearson_r >= 0.70 の場合 -> --vnet なし対照で葉評価の効き目を実測
source runs/long1/env.sh
target/release/modefork 40 20 900000 data/modefork_agree_k4_novnet \
  --me "$ME" --opp mix \
  --k 4 --horizon-ms 15000 --rollout-nodes 6000 --max-per-game 4 \
  --kinds both --lambda 3.0 --tau 0.15 --agree \
  2>&1 | tee logs/modefork_agree_k4_novnet.log
```
