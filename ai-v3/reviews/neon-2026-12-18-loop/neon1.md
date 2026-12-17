### 結論の要約（詳細の前に）

**この計画をこのまま走らせると、1 ラウンドあたり 5〜14 日（8 スレッド全開）の CPU 時間を燃やして、本番より弱い（あるいはノイズでランダムに手を壊す）ネットしか出ない。** 理由は設計の甘さだけではなく、**既存コードの複数の致命的バグが学習・推論・データ生成のすべてを無音で破壊しているため**である。

以下、6 つの論点ごとに敵対的に検証し、末尾に (a) 判定、(b) 代替計画、(c) Top 10 問題をまとめる。

---

### 1. 既存コードに潜む無音の破壊（ラベル・学習・推論・フラグ・待ち・encode v4）

計画を回す以前に、現コードだけで学習ループが数学的に成立しない致命傷が並んでいる。

1. **価値ヘッド（WDL/aux）が「全候補に同じ勝敗ラベル」を学習しており、候補比較が理論上ノイズになる**
   - 箇所：[az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L126-L130)
   - 破壊シナリオ：`l_wdl = F.cross_entropy(wdl, cls[idx][ow])` / `l_aux = F.mse_loss(aux, aux_t[idx][ow])` により、ある局面の**選ばれなかった 31〜50 個の候補すべてに、選ばれた手の試合結果が同一ラベルとして貼られる**。実際、`az_train.py` 全体で `ds["chosen"]` は一度も参照されていない。ベイズ最適解は候補 $a$ に依存しない状態価値 $V^\pi(s)$ となり、候補間の差は SGD の近似誤差だけになる。一方 [chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L87-L90) の `VNetChooser::scores` は `wdl` のみで候補を順位付けする。
   - 安い検証：`az_train.py` を 100 局面で収束まで回し、検証局面 20 個で同一局面内の候補間 `P(win) - 3*P(loss)` の標準偏差と、`chosen` 候補の順位を出力すれば、候補差が消失していることが即座に見える。

2. **方策ヘッドは本番プレイで一切読まれておらず、かつ待ち候補の方策ロジットを $-\infty$ に押し潰している**
   - 箇所：[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L86-L90)、[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L134-L136)、[az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L133-L137)
   - 破壊シナリオ：(i) `VNetChooser::scores` は `o.wdl` だけを使い `o.logit`（方策ヘッド）を完全に捨てているため、分岐オペレータで方策を学習しても対局には 1 ビットも効かない。(ii) `actor.rs` は「V0 では待ちに方策目標を付けない」意図で待ち候補に `f32::NEG_INFINITY` → `policy = 0.0` を入れているが、`az_train.py` の `F.log_softmax(pol[m], dim=0)` は待ち候補を分母に含めたまま交差エントロピーを取るため、勾配 $\partial L/\partial z_{\text{wait}} = +\text{softmax}(z)_{\text{wait}} > 0$ が働き、**「目標なし」ではなく「すべての待ちを確率 0 にせよ」という強い負の教師信号**になる。
   - 安い検証：1 バッチで `pol` の勾配 `pol.grad` を待ち行だけ表示すれば、全待ち行で正（ロジット減少方向）の勾配が立っていることが 1 秒で確認できる。

3. **`VNetChooser` が推論時に `Tools::default()`（全ゼロ）を渡し、起床手番・モード・予測・PC を全盲にしている**
   - 箇所：[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L82-L83)、[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1372-L1377)、[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L105-L115)
   - 破壊シナリオ：`chooser.rs:83` は常に `Tools::default()` を渡すため、`mode`（常に Normal=0）、`stacked`、`well1`、および `WakeFeat` 18 次元すべてが推論時に常に 0 になる。`Switch::wake_action` (`lib.rs:1375`) でも `WakeInfo` が渡らず、**起きた手番なのに `woken=false` で推論する**（学習側の `actor.rs:183-184` は `wake_feat` を詰めるため train/test 不一致）。さらに `fc_lines`, `fc_early`, `fc10_mean[10]`, `fc10_top[10]`, `opp_burst`, `pc_ok`, `pc_pieces` の計 25 欄は **`actor.rs` でも `chooser.rs` でも一度も計算されず全ゼロ**である（[AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L66-L68) の設計と乖離）。
   - 安い検証：起床手番で `VNetChooser::scores` 内の `st` をダンプすれば、`WakeFeat` スロットがすべて `0.0` になっている。

4. **`Switch::choose_impl_mode` が `rule = 0`（常に Normal 候補）を固定渡しし、Stack/Ren 中の挙動と `V3_SURV=2` を破壊している**
   - 箇所：[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1261-L1303)、[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2031-L2040)、[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L119-L129)
   - 破壊シナリオ：`Switch::candidates` は `self.mode` に関係なく先頭に `cand_normal_list`（`CandMode::Normal`）を置く。しかし `choose_impl_mode:2034` は常に `rule = 0` で `choose_candidate` を呼ぶ。そのため：
     - `Mode::Stack` / `Mode::Ren` 中でも、基準手（`rule`）が **Normal 1 位手**になってしまい、Normal 2 位手が Normal 1 位手を僅かに上回るだけで `apply_candidate` (`lib.rs:1463-1469`) が **REN 継続中や土台積み中を無条件中断して `Mode::Normal` に戻す**。
     - 逆に `Stack` 候補を選ぶと L2039 で早期リターンするため、**`V3_SURV=2`（生存チェック）・`V3_ABORT`・`V3_PLAN` 発火・`V3_DEADMAX`・`V3_STRICT` をすべて素通りする**。
     - `chooser.rs:119-120` の「モード判断はルールに残す」というコメントは完全に嘘であり、`wants_candidates() == true` により全モード遷移を `VNetChooser` が乗っ取る。しかも `Switch::choose_paced` ([lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1595-L1612)) の `Mode::Stack` 経路では `choose_candidate` が全く呼ばれないため、ブラウザ/paced 環境とネイティブで別ボットになる。
   - 安い検証：`azcheck rand /tmp/r.az 1` で作った重みを `V3_VNET` に渡し、`Mode::Ren` 途中の盤面で `sw.choose(&v)` を 1 回呼べば、REN 継続可能でも `Mode::Normal` に落ちるか、`Stack` 中に `V3_SURV=2` が一度も呼ばれないことが再現する。

5. **`actor.rs` はモード候補・Stack/Ren 手番を 1 件も記録せず、強制の半数以上が `ban_until` で不発になり、強制待ちはランダム起床で自滅ラベルを量産する**
   - 箇所：[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L74-L78)、[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L89)、[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L153-L190)、[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L284-L288)
   - 破壊シナリオ：
     - **モード候補ゼロ**：`add_mode_candidates` (L89) が空スタブで、`actor.rs` は `Switch::candidates` を使わない。しかも L154/L160 が `before == Mode::Normal && self.sw.mode == Mode::Normal` を要求するため、**強制で土台開始した手番そのものすら L160 で捨てられ**、Stack/Ren 手番も 1 件も記録されない。結果、Round 1 学習データは `CandMode::StartStack/Stack/Fire/Abort/Ren` を一度も学習しないまま、Round 2 で `VNetChooser` がそれらの未学習ワンホットに直面して暴走する。
     - **強制の半数超が黙って不発**：`force_min..=force_max` は既定 `6..=60`（約 2〜20 秒）、`ban_min..=ban_max` は `0..=30,000 ms`。`dec == forced_n` が `v.now < ban_until` の間に来た瞬間、`ActorChooser` (L74-78) も `force_now` (L153) も不発になり、その試合で二度と強制されない。
     - **強制待ちの起床が毎回一様ランダム＋異種スケール混在ソフトマックス**：`actor.rs:182` は起床ごとに `cands`（`wake_candidates` は `Switch::candidates` 経由なので `StartStack` 8 個を含む！）から**一様ランダム**に選ぶ。しかも L186 で強制待ち手番と全起床手番に `FLAG_LABEL_VALID = 1` が立つ。つまり「良い待ちを選んでも、その後の起床で毎回ランダム自爆する」試合結果が待ち候補に付き、**「1 試合 1 強制」の前提を自分で破っている**。さらに L135 は起床候補内の `Normal`（通常評価スケール）と `StartStack`（`st_hf=600, clearpen=-1800` の別スケール）の `search_value` を混ぜて softmax するため、方策目標が評価オフセットの塊になる。
     - **`sw.n` の二重加算**：強制待ち成立時に `sw.choose(v)` (L155) と `sw.play_wake_candidate` (L169) の両方で `sw.n += 1` が走り、起床のたびにさらに `sw.n += 1` される。
     - **環境変数未設定時の無音崩壊**：`actor` を `runs/long1/env.sh` なしで走らせると `V3_RETRIG`/`V3_PLAN`/`V3_PRED`/`V3_SURV` がすべてオフになり、強制土台開始した試合は REN 終了後に `Mode::Done` に固定されて以後 `Mode::Normal` に戻らないため、**有効レコードが 0 件**になる。
   - 安い検証：`actor 20 4 1 /tmp/a` を実行し stderr の `forced-` 率と `valid=` 件数を数えれば、過半数で強制が不発であること、強制土台開始試合で開始手番が記録されていないこと、起床レコードの `policy` が `Normal` と `StartStack` に極端に偏ることが即確認できる。

6. **その他の無音データ汚染（タイムライン・`waitcand`・`cands`・`layout.json`）**
   - **`waitcand.rs` の特徴量リーク**：[waitcand.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/waitcand.rs#L205-L207)（および [L305-L307](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/waitcand.rs#L305-L307)）で、`made`/`waits` が空のときは `horizon = 1 ms` になり `fill_plain` が全通常候補の `opp_wait_attack` を `0.0` にする。待ち候補が 1 つでも生成された手番だけ通常候補に実際の予測火力が入り、**「待ち候補が存在したか」で通常手の入力特徴量が変わる**。また `Switch::candidates` (`lib.rs:1267-1299`) が後付けする `StartStack/Stack/Fire/Abort/Ren` には `fill_plain` が一度も呼ばれないため、これらも常に `confirm_by_lock = 0, opp_wait_attack = 0`。
   - **待ち候補の `search_value` コピーと `after` 盤面の非対称**：[waitcand.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/waitcand.rs#L166-L171) は待って 8 段せり上がった後でも元の通常手の `search_value` をそのまま複写し、`replay_line_waited` ([cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L29-L75)) は `CancelPlan`（相手予測）を無視して穴あき段を上げるのに対し、`normal_cands` ([ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1480-L1533)) は `CancelPlan` ありでソリッド段を上げる。
   - **候補数と線長の不一致**：[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L209) は `cands = 32` だが、[cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L16) の `CAND_K = 8` が `Switch::candidates` でハードコードされている。また `V3_CAND_EQ` は既定オフ ([cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L81)) のため、上位候補は 5〜6 手先の盤面・下位候補は 1 手先の盤面が渡る。多様性枠も `(hold, piece == T)` のみ ([cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L99)) で、[AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L82) の「REN 列を空ける/埋める」や「消去する/しない」が入っていない。
   - **`labels_from_timeline` のエイリアシングと打ち切りバイアス**：[azdata.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/azdata.rs#L114-L132) は `TICK_MS = 1000` のスナップショットしか見ないため、(a) `i0 = t / 1000` で最大 999 ms 前の攻撃差を含める、(b) 秒境界を跨がずに途切れた 1〜2 REN や途切れ直前の最大 REN を取りこぼす、(c) 30 秒未満で決着した試合でも `i30` を終端にクランプして 30 秒差と同列に MSE 学習する、(d) 二値 `died20` を MSE で回帰し、かつ `time_cap_ms` 残り 20 秒未満で右打ち切り 0 になる。
   - **GPU 未対応・OOM・layout 不一致・conv2d 未接続**：[az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L104-L145) は完全に CPU 専用（CUDA なし、既定 50 ステップ・バッチ 8、検証分割なし、バッチ内 Python ループ）、[az_data.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_data.py#L126-L166) は全レコードを RAM 展開した上に `np.concatenate` でピーク 2 倍メモリを使う（15k 試合 ≒ 35 万レコード × 45 候補 × 298 float × 4B ≒ 18.8 GB、ピーク **~38 GB で OOM**）、[layout.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/layout.json#L1) は `ENCODE_VERSION: 3` のまま放置（[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L20) は v4）、`az_train.py` には `--variant conv2d` 引数すらない。また既定 `AzNet` は約 **32.6 万パラメータ**（[AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L72) の「10 万未満」の 3.2 倍）。

---

### 2. このループで本番より強い AI は作れるか？（改善オペレータの致命的欠陥）

**提案通りの分岐オペレータ（1 試合 1 局面、上位 4〜6 候補 × 偶然 2 通り × 60〜90 秒、最良候補を方策目標）は改善オペレータとして機能しない。**

1. **リポジトリ自身の実験が既に反証している**
   - [runs/polnoise/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/polnoise/RESULTS.md#L6-L16)：通常手トップ 4 候補、90 秒 horizon、共通リドローで **82% が引き分け**（864/1056）。偶然 2 通り（本計画と同一条件）の別シード間トップ 1 一致率は、勝敗のみで **0/11 = 0%（83% 同点）**、火力差タイブレーク込みで **12/64 = 19%（4 択の偶然 25% 未満）**。
   - [runs/modeplay/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/modeplay/RESULTS.md#L21-L30)：モード判断でも `stack`（積む/撃つ/やめる）のトップ 1 一致率は **32%（3 択の偶然 33% 未満）**。
   - 共通乱数（CRN）は数手で消去タイミングやせり上がり回数・空 HOLD の有無がズレた瞬間に**完全に相関が切れる**。さらに [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L337-L351) の `reseed` は `ps[lead].seen.len()` に依存し、かつ `on_wake` では発火しないため、分岐後に空 HOLD をした候補や起床分岐では CRN すら即座にズレる。

2. **「最良候補を 1-hot 方策目標にする」のはノイズをバイアスへ変換する**
   - 候補間の真の勝率差が $\Delta V \approx 0.01\text{--}0.05$ なのに、$K=2$ 標本（引き分け率 80%）の標準誤差は $\text{SE} \approx 0.35\text{--}0.45$。ここで `argmax` を取ると「たまたま 2 回のツモで勝っただけの候補」に確率 1.0 を貼る勝者の呪い（winner's curse）が起き、大量の局面で平均してもノイズが相殺されない。

3. **旧方策ロールアウトと 1 試合 1 局面の希釈**
   - **旧方策による汚染**：(i) 通常 vs 土台開始の分岐で、「今は始めない」枝も 1〜2 手後に本番 `V3_PRED` が同じ土台を始めてしまうため、差が潰れる。(ii) 待ち候補 `W(p, δ)` を分岐しても、ロールアウト中の起床応答が「即置き（`Switch::wake_action` の `unwrap_or(0)`）」または「ランダム（`ActorBot`）」なので、**多段の待ち・相殺合わせの価値をロールアウトが再現できず、待ち候補は系統的に過小評価される**。(iii) 相手は 55% が REN も待ちもしない `CcStyleBot`（[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L33-L36), [L264-L266](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L264-L266)）なので、REN・待ちを打つ強敵への対策が学習されない。
   - **30:1 の希釈**：15k 試合 × 1 分岐局面 = 15,000 件（うち 80% 同点なら実質 **~3,000 件**）を、約 40 万件の「旧探索ソフトマックス」に混ぜて同じ方策ヘッドで学習すれば、勾配の 97% が旧探索への模倣に戻す。
   - **`branch.rs` の拡張は設計ミス**：[branch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/branch.rs#L16-L27) は毎回 `t = 0` からフル再実行する古い道具であり、`MatchState` クローン＋`reseed` を使う [abortfork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/abortfork.rs#L52-L62) / [modeplay.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modeplay.rs#L117-L130) に対してプリフィックス分の計算を丸損する。

4. **本当に有意な信号を出すのに必要な量（見積り）**
   - 現行の 60〜90 秒・純 WDL ロールアウトのまま 1 局面の `argmax` を信頼できるレベル（$\Delta V = 0.05$ を $\text{SE} \le 0.05$ で分離）にするには、引き分け率 80% として **1 候補あたり $K \approx 60\text{--}160$ 回のロールアウト**が必要で現実的ではない。
   - 現実的に学習を成立させる条件は、**「`argmax` をやめ、連続値（または勝敗回数のソフト統計量）を回帰する」＋「60〜90 秒ではなく 10〜20 秒＋価値ネット葉評価で引き分け 80% を解消する」＋「通常手の微差分岐をやめ、モード・待ち・PC の大判断（2〜3 択）に集中する」**こと。この形なら、**1 局面あたり $K = 4\text{--}8$ 標本 × 3 万〜10 万分岐局面**（旧探索ソフトマックスで希釈しない専用データ）で初めて安定した改善信号になる。

---

### 3. Round 1 データ（本番対戦＋稀な強制＋8 手ごと記録）は役に立つか？

**現行のままでは 95% 以上が無駄、待ちに関しては有害である。**

- 強制土台開始の 50% 試合：開始手番が記録されず（`actor.rs:160`）、強制前が全無効（`FLAG_BEFORE_FORCE`）、さらに `ban_until` との衝突で半数以上は強制自体が不発。
- 強制待ちの 50% 試合：過半数が `ban_until` で不発、発火した試合も起床時のランダム選択で自爆結果が貼られ、「待つと負ける」という毒ラベルになる。
- 残る通常手 8 手ごとの記録：95% 以上が `chosen = 0`（決定論的な本番 1 位手）かつ方策目標は旧探索ソフトマックス。しかも `az_train.py` の全候補同ラベルバグにより候補比較も学べない。
- **唯一価値がある用途**：分岐なしの大量対戦（しかも**両サイドを記録してデータ 2 倍**）から、**純粋な状態価値ネット $V^{\pi_{\text{prod}}}(s)$**（候補依存ではなく局面 $s$ からの勝敗・補助予測）を学ぶ用途だけは成立する。しかしそれは候補を並べ替える $Q(s, a)$ ではない。

---

### 4. ネットは対局で本当に使われるか？探索上位の並べ替えで天井は本番止まりか？

1. **現コードで使われる場所**：
   - `VNetChooser` は `V3_VNET` 指定時のみ `Switch::choose_impl_mode` の先頭に入り、`wdl` のみで `Switch::candidates`（Normal 8 手＋多様性＋待ち＋モード候補）を並べ替える。方策ヘッドは未使用、PC 候補も未投入、paced/ブラウザの Stack 中は未接続、`Tools` は全ゼロ。
2. **「探索上位の並べ替え」の天井は判断軸によって真っ二つに分かれる**：
   - **通常積み（`CcSearch` 上位 8 手の並べ替え）**：天井は**本番＋僅か**で頭打ちになる。`CcSearch` は 1 人用評価関数 `StdW`（相手情報はスカラー `opp_danger` 1 個のみ：[ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1688)）で木を伸ばすため、相殺のタイミングや単発の撃つ/残す程度は多様性枠（現状は「消す/消さない」すら欠落）を直せば少し改善できるが、**「4 列 REN に繋がる中盤地形を 5 手かけて作る」ような手はそもそも探索上位 8 手に入らない**（[AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L124) 自身も S6 が必要と認めている）。
   - **モード判断（土台開始・発火・中断・PC 採用）**：**本番を大きく超える余地が明確にある**。本番は `V3_PRED_THR = 2/6/4` や `V3_SURV=2` 等のつぎはぎ規則で、PC ルールは負けが増えたため不採用（[runs/pc/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/pc/RESULTS.md#L8-L15)：41 敗 → 50 敗）。ここは候補自体が既に揃っているため、ネットの判断で直接改善できる。
   - **待ち（`W(p, δ)` と起床判断）**：**本番は待ち能力ゼロなので、最も純粋な伸び代がある**。ただし「起床時にまともな手を打てる（動的計画法の後退帰納）」ことが前提であり、起床がランダムや素の探索 1 位固定のままでは絶対に伸びない。

---

### 5. 実 CPU 時間とコスト見積り（8 スレッド PC）＋ ゲート検定の破綻

基準：本番 1 試合 ≒ **4.5 秒 wall / 8 スレッド**（= 36 コア秒/試合。[runs/modeplay/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/modeplay/RESULTS.md#L28) の実測「1200 試合秒 ÷ 285 コア秒 ≒ 0.24 コア秒/試合秒」とも一致。平均 120〜150 秒の試合で 30〜36 コア秒）。

| 工程 | 提案計画の現実コスト（8 スレッド wall） | 問題点 |
|---|---|---|
| Round 1 本戦のみ（15k 試合） | **約 19 時間**（150 コア時間） | ただし `actor` + `stall_routes` で +10〜25%（~22 時間） |
| Round 1 分岐（15k × 5 候補 × 2 標本 × 平均 65 秒） | **＋85〜105 時間（合計 4.5〜5.5 日）** | `branch.rs` 拡張（`t=0` 再実行）なら **6 日超**。得られる非同点ラベルは ~3,000 件 |
| Round 2 自対戦（15k 試合＋分岐） | **約 10〜14 日 / ラウンド** | **致命的バグ**：[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1267-L1271), [L1317](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1317), [L2033-L2039](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2033-L2039) で `V3_VNET` オン時は毎 Normal 手に「通常 30k（木再利用破壊）＋土台 30k＋ルール一致時フォールバック通常 30k」= **2〜3 倍のノードを浪費** |
| ゲート検定（400 試合 @ 120k ノード、接戦 +400） | **3.5〜4.5 時間（+400 で 7〜9 時間）** | **統計的に破綻**（下記） |

- **ゲート判定（[runs/az/gate.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh#L50), [L69-L70](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh#L69-L70)）の二重の破綻**：
  1. 相手が本番 `Switch` ではなく通常積み専用 `own120;pc=0` である（REN 相手・待ち相手への耐性を測らない）。
  2. 本番の対 `OPP` 敗率は既に約 **5.1%**（[runs/pc/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/pc/RESULTS.md#L8)：41 敗 / 800 試合）。400 試合の期待敗数は $20.5 \pm 4.4$。`gate.sh:70` は毎回新しい非対応シードを使うため、2 つの 400 試合の差の標準誤差は $\sqrt{2} \times 4.4 = \mathbf{6.2\text{ 敗}}$。**実際には敗率が 20% 悪化した（5.1% → 6.1%）劣化ネットでも「敗数が増えない」条件を約 30% の確率で通過する**。さらに引き分け無罪のため、攻め（REN）を捨てて引き分けに逃げるネットが容易に合格する。
  - 安い検証：現行本番をそのまま `gate.sh` に 2 回（別シード）流せば、同一ボット同士でも平気で 5〜10 敗ブレる。**必ず同一シード対（paired seeds）＋符号検定/McNemar 検定**にし、敗率差 1% 検出には少なくとも 1,500〜2,000 対（しかも相手は `Switch` 本番・`openren`・`atk`・`pc` の複合プール）が必要。

- **はるかに安くて高 SNR な代替データ設計**：
  - 60〜90 秒・30k ノード・6 候補 × 2 標本（1 局面あたり **~160 コア秒**）をやめる。
  - 代わりに、1 試合のプリフィックスから **3〜5 個の高レバレッジ局面**（土台開始・積み中判断・待ち/PC 発生局面）を選び、`MatchState` クローン＋`reseed` で **2〜3 択 × 4〜8 標本 × 15〜20 秒＋価値ネット葉評価（ロールアウト内 5k〜10k ノード）**を回す。
  - 1 分岐局面あたり約 **5〜10 コア秒（提案計画の 16〜32 倍安い）**で、引き分け 80% 問題を解消しつつ連続値 $Q(s, a)$ を得られる。同じ 18 時間で 15k ノイズ局面ではなく **6 万〜10 万の高 SNR 分岐局面**が集まる。

---

### 6. 順番は正しいか？（オペレータ先 → Round 1 → 自対戦）

**完全に逆である。**

1. まず **破壊されている基盤（`az_train.py` のラベル・GPU・メモリ、`chooser.rs` の `Tools`/`rule=0`/方策無視、`lib.rs` の 3 重探索、`actor.rs` のモード欠落・`ban_until` 衝突・ランダム起床）を直す**のが最優先。これを直さずにオペレータを作ってもゴミしか学べない。
2. 次に **分岐オペレータより先に、純粋な状態価値ネット $V(s)$ を学習・オフライン検証する**べき。理由：
   - 状態価値 $V(s)$ があれば、分岐オペレータのロールアウト長を 60〜90 秒から **10〜20 秒＋葉評価 $V(s_T)$** に短縮でき、計算量 5〜10 倍削減と「82% 引き分け問題」の解消が同時に達成できる。
   - 状態価値 $V(s)$ が既存モデル（`oracle_pred_r1.txt`・`V3_ABORT`）にオフラインの対数損失/Brier スコアで勝てないなら、`encode` かネット構造（例：`conv1d` vs `conv2d`）に欠陥があると 1 日で判明し、何週間もの無駄打ちを防げる。
   - 待ちの学習でも、まず $V(s)$（あるいは起床後の 1 手先読み）で**まともな起床ポリシーを作ってから**待ち分岐を回さないと、待ちの価値が永遠にマイナスに潰れる。
3. その上で、分岐オペレータを本番投入する前に **50〜100 局面での再現性テスト（2 系統の独立乱数で順位相関・トップ 1 一致率を計測）**を必ず通すこと（`polnoise` と同じ関門）。

---

### (a) 判定（Verdict）

**NO-GO（このまま進めてはいけない）。**
現在のコードと計画のまま実行すると、① 価値ヘッドは候補差を学ばず、② 方策ヘッドは使われずかつ待ちを殺し、③ `VNetChooser` は `Tools` 全ゼロと `rule=0` バグで Stack/Ren と `V3_SURV=2` を破壊し、④ 分岐オペレータは 1 ラウンド 5〜14 日かけて再現率 0〜32% のノイズラベルを 30:1 で旧探索に希釈し、⑤ 400 試合非対応シードのゲートは劣化ネットを 3 割通す。**強くなる経路が 1 本も閉じていない。**

---

### (b) 代わりに実行すべき計画（順序つき）

1. **Step 1：学習・推論パイプラインの致命傷を全修正（コード修正＋単体テスト、1〜2 日）**
   - `az_train.py` / `az_data.py`：(i) `wdl`/`aux` 損失を **実際に選択された候補 `chosen` のみ**に計算（または状態単体ヘッド $V(s)$ と候補別 $Q(s, a)$ / 方策 $\pi(a|s)$ に明確分離）、(ii) 待ち候補の方策目標なし時は **softmax 前にマスク**（`pt=0` にしない）、(iii) PyTorch CUDA 対応（RTX 5060）、ストリーミング/mmap 読み込み（RAM 節約）、train/val 分割、batch 並列化（Python ループ撤去）、`--variant conv2d` 対応、補助ヘッドの `died20` を BCE 化。(iv) `azcheck layout` で `models/az/layout.json` を v4 に更新。
   - `chooser.rs` / `lib.rs`：(i) `Switch::candidates` が真の `rule` インデックスを返すようにし、各モードで `V3_SURV=2` 等の安全装置を迂回しない構造に修正（または安全装置を全候補共通の後段へ）、(ii) `VNetChooser::scores` に本番の `Tools`（`mode`, `stacked`, `well1`, `wake_feat`, `OppFc`, `pc`）を渡す、(iii) 方策ロジット `o.logit` をスコアに組み込み、負率安全ゲート（`P(loss) <= P_rule(loss) + delta`）を実装、(iv) `cand_normal_list` の木クローン・2 重探索・毎手 30k `cand_stack_search` を撤廃（Normal 木再利用を維持し、モード候補用の探索は必要なとき/軽量ノードに分離）、(v) `actor` と `Switch::candidates` の候補数 `K`・`V3_CAND_EQ=1`・`fill_plain` 適用範囲を完全統一。
   - `waitcand.rs` / `azdata.rs`：`waitcand.rs:205,305` の `horizon` を最低 `max_plain_lt` に修正、`max_ren60` を 1 秒スナップショットではなくロック単位の区間最大に変更、PC 候補（`pc::plan_now`）を `Switch::candidates` に追加。

2. **Step 2：純粋な状態価値ネット $V(s)$ の構築とオフライン検証（1〜2 日、分岐なし）**
   - まず分岐オペレータなしで、本番 `Switch` vs 多様プール（`Switch` 自対戦 / `pool:atk` / `pool:openren` / `pool:pc` / `pool:strong`）を **10k〜15k 試合**（8 スレッド ~15〜20 時間）回し、**両サイド**の Normal / Stack / Ren 局面を記録（`V3_TIMECAP=600_000` 統一、強制なし）。
   - `V(s)`（`conv2d` vs `conv1d` 比較）と `aux` を RTX 5060 で学習し、ホールドアウト試合で Brier スコア / 対数損失 / AUC が既存の `oracle_pred_r1.txt`・`V3_ABORT` を明確に上回ることを確認する（ここで勝てなければ特徴量・モデルを直す。先に進まない）。

3. **Step 3：価値ネット葉評価つきの安価な分岐オペレータ検証（再現性チェック、半日）**
   - `abortfork.rs` / `modeplay.rs` をベース（`MatchState` クローン＋`reseed`、**`branch.rs` は使わない**）に、**15〜20 秒ロールアウト＋終端 $V(s_T)$ 評価（決着時は実勝敗）**の分岐器を作る。
   - 対象は高レバレッジ判断のみ：① `StartStack` vs `Normal`、② `Stack` 中の `Stack / Fire / Abort`、③ PC あり時の `PC` vs `Normal`、④ 起床後ポリシーとして 1-step $V(s')$ 選択を使った上での `Lock` vs `Wait`（お邪魔接近・相手高火力局面のみ）。**通常手トップ 4 間のロールアウトは行わない**。
   - 50〜100 局面で別乱数 2 パスの一致率と $Q$ 値の相関係数 $r$ を計測し、$K$（4〜8）・ロールアウト内ノード数（5k〜10k）・horizon（15〜20 秒）を決める。相関 $r \ge 0.7$ に届かない判断軸はロールアウト対象から外す。

4. **Step 4：スコープを絞った段階的強化学習ループ（モード＋PC → 待ち → 通常手）**
   - **Phase A（モード＋PC 置き換え）**：1 試合から 3〜5 箇所のモード/PC 局面を分岐し、**連続値 $Q(s, a)$ 回帰＋ソフト方策ターゲット（Boltzmann of $\hat{Q}$）**で学習（旧探索の 97% 希釈を排除）。まず通常手は本番探索のまま、モード判断（開始/発火/中断/PC）だけをネットに置き換えてゲートに通す。
   - **Phase B（待ち＋起床の 2 段学習）**：起床局面 $R$ の候補を Step 3 の短ロールアウト＋$V(s_T)$ で評価して起床ポリシーを先に学習し、その起床ポリシーを積んだ状態で `Lock` vs `W(p, δ)` を分岐学習する（ランダム起床の毒を完全に絶つ）。
   - **Phase C（通常手の戦術的並べ替え＋S6）**：多様性枠に「消去あり/なし」「REN 井戸温存/埋め」を追加し、高緊張局面のみ分岐して戦術的並べ替えを導入。地形づくりそのものを超える段階になったら S6（探索内軽量評価ネット）へ進む。

5. **Step 5：統計的に有効なゲートへの差し替え**
   - `gate.sh` を**同一シード対（paired seeds）**に変更し、候補 vs 相手 と 本番 vs 相手 の**同一シード勝敗差**（McNemar 検定）で判定する。
   - 評価相手は `own120;pc=0` 単体ではなく、**本番 `Switch` 直接対決＋`pool:openren`＋`pool:atk`＋`pool:pc`** の複合ベンチ（初期スクリーニング 400 対 @ 30k ノード、最終採用 1,600〜2,000 対 @ 120k ノード）。敗数だけでなく**引き分け率上限・REN 開始率・勝率**を同時ガードする。

---

### (c) 重大度ランク付き Top 10 問題

| 順位 | 問題 | 該当箇所 | 致命的な理由 |
|---:|---|---|---|
| **1** | **WDL/aux を全候補に同一ラベルで学習** | [az_train.py:126-130](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L126-L130) | `chosen` 未使用。価値ヘッドが候補差を消す方向に収束し、`VNetChooser` の順位付けが純ノイズになる |
| **2** | **方策ヘッドは推論未使用、かつ待ち候補のロジットを $-\infty$ に潰す** | [chooser.rs:87-90](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L87-L90), [actor.rs:135](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L135), [az_train.py:135-136](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L135-L136) | 分岐オペレータの成果が対局に一切入らない上、「目標なし」のつもりの `pt=0` が全待ち候補を積極的に禁止する |
| **3** | **60〜90 秒 × 2 標本の分岐オペレータは 82% 引き分け・再現率 0〜32% のノイズ製造機** | [AZ-DESIGN.md:102-106](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L102-L106), [polnoise/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/polnoise/RESULTS.md#L6-L16), [modeplay/RESULTS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/modeplay/RESULTS.md#L21-L30) | 1 ラウンド 5〜14 日の CPU を消費して得られる非同点ラベルが ~3,000 件で、旧探索 97% に希釈＋`argmax` バイアスで改善不能 |
| **4** | **`Switch::choose_impl_mode` の `rule = 0` 固定と `V3_SURV=2` 素通り** | [lib.rs:1261-1303](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1261-L1303), [lib.rs:2031-2040](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2031-L2040), [lib.rs:1595-1612](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1595-L1612) | Stack/Ren 中でも基準手が Normal 1 位になり REN を強制切断、Stack 継続時は生存チェックを全スキップ、paced 環境の Stack では未呼び出し |
| **5** | **推論時に `Tools::default()`（全ゼロ）渡し、25 個の道具特徴が学習・推論とも未接続** | [chooser.rs:83](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L83), [actor.rs:105-115](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L105-L115), [encode.rs:45-64](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L45-L64) | 推論で `mode`/`well1`/`WakeFeat` が常時ゼロ（起床時も `woken=false`）、相手火力予測・10 秒予測・PC 情報も学習・推論とも全ゼロ |
| **6** | **`actor.rs` がモード候補・Stack/Ren 手番・強制開始手番を全く記録しない** | [actor.rs:89](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L89), [actor.rs:154-160](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L154-L160) | Round 1 データにモード遷移の学習例が 0 件なのに、Round 2 で `VNetChooser` が未学習モード候補を選択肢に受けて暴走する |
| **7** | **強制待ちのランダム起床による毒ラベル＋`ban_until` 衝突による強制 50% 超不発** | [actor.rs:74-78](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L74-L78), [actor.rs:153](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L153), [actor.rs:178-190](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L178-L190) | 待ちを選ぶと毎起床ランダム自爆して「待ち＝負け」を誤学習し、かつ半数以上の試合で強制そのものが不発。起床候補の異種スケール softmax 混在も併発 |
| **8** | **`V3_VNET` オン時の 2〜3 倍ノード浪費と木再利用破壊** | [lib.rs:1267-1271](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1267-L1271), [lib.rs:1315-1337](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1315-L1337), [lib.rs:2033-2039](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2033-L2039) | 毎 Normal 手に土台 30k を回し、クローン探索で `cc.keep` を捨て、ルール一致時はフォールバックで Normal 探索を二重実行するため Round 2 が 10〜14 日に膨張 |
| **9** | **400 試合非対応シード・対 Normal 専用ボットのゲートは統計的検出力ゼロ** | [gate.sh:50](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh#L50), [gate.sh:69-70](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh#L69-L70), [pc/RESULTS.md:8](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/pc/RESULTS.md#L8) | 敗率 5.1% 帯で非対応 400 試合の差の SE=6.2 敗。劣化ネットが 3 割通過し、引き分け逃げの報酬ハックも通る上、本番 `Switch` とも戦っていない |
| **10** | **学習インフラ未完（CPU 専用・38 GB OOM・v3 `layout.json`）と特徴/ラベルの細部汚染** | [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L74-L145), [az_data.py:126-166](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_data.py#L126-L166), [layout.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/layout.json#L1), [waitcand.rs:205-207](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/waitcand.rs#L205-L207), [azdata.rs:123-131](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/azdata.rs#L123-L131) | RTX 5060 を使えず 15k 試合で OOM、`layout.json` は v3 のまま、`waitcand` の `horizon=1` リーク、`CAND_K=8` vs `32`、線長バイアス、1 秒間引き `max_ren60` が重なる |
