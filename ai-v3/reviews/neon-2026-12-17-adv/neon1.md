### 1. 強さ（AlphaZero型選択器が現行ルールに勝てない構造的理由）

1. **候補生成とPV評価が現行ルール評価に縛られ、学習で改善できない天井がある**
   [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L78-L91) と [cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L16-L35) では、ネットは現行 `StdW` 探索が吐いた上位候補と僅かな多様性枠を並べ替えるだけである。しかも各候補の主信号 `after` 盤面は [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1358-L1381) の `pv_line`（＝現行 `StdW` が最善と思う2〜6手先の盤面）で生成される。
   - **失敗シナリオ**：REN移行向きの地形や相殺温存の手を1手目に選んでも、2手目以降のルールPVが即座にその形を崩したり無駄撃ちしたりするため、`after` 盤面が悪化してネットが正解手を棄却する。そもそも `StdW` が低評価する手は候補集合にすら入らない。
   - **検出法**：現行AIが負けた局面（特にREN絡み）100件で、人間／強探索の正解手が `normal_cands` 上位64手＋多様性枠に含まれる率（Recall@64）と、その手の `pv_line` が意図を維持している率を測る。

2. **分岐ロールアウト（2通り・60〜90秒・argmax）はほぼコイン投げの方策教師を作る**
   [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L102-L106) と [AZ-PREP-TASKS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-PREP-TASKS.md#L50) では、1局面あたり上位4〜6候補を偶然2通りだけで60〜90秒先まで打ち、1位の候補を方策の正解にする。
   - **失敗シナリオ**：対戦テトリスは下穴列1つの偏りで勝敗が反転するため、2サンプルの勝率差は分散が信号を上回る。さらに同水準AI同士の60〜90秒分岐は大多数が**引き分け**で終わり、候補間に勝敗差が出ない（設計書は引き分け時の順位付けを未定義）。結果として方策ヘッドは雑音か補助指標の過学習を覚える。
   - **検出法**：同一50局面で別の2シード組を使って分岐ロールアウトを2回独立実行し、1位候補の一致率（Top-1 agreement）と引き分け率を計測する。一致率が5割前後なら教師として破綻している。

3. **180秒打ち切り＋`W - 3L` 目的関数が「引き分け逃げ・REN回避」へ退行させる**
   [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L161) の `time_cap_ms = 180_000` と [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L88) の `P(win) - 3 * P(loss)`（および判定基準「引き分けは問わない」[L7](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L7)）の組み合わせが最悪である。
   - **失敗シナリオ**：引き分けスコアは `0`。勝率45%・敗率20%・引分35%の攻め（REN開始など）は `0.45 - 0.60 = -0.15 < 0` となり、安全に掘って180秒引き分けを狙う手が常に優越する。特に自己対戦40%＋現行本番30%（[L99](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L99)）の均質プールでは、RENを一切始めず受け続ける退化方針が「負け減少」でゲートを通過し、時間無制限の本番PPT2や攻め切る人間に対して弱体化する。
   - **検出法**：ゲート判定で引き分け率・REN開始率・時間制限360秒以上での勝敗を同時監視し、引き分け率増加による見かけの敗率低下を分離する。

4. **強制手の設計がデータ分布と価値ラベルの両方を破壊している**
   [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L100) は「1試合に1〜2回強制し、学習には強制の後の局面だけ使う」とする。
   - **失敗シナリオ**：(a) 1試合に2回強制すると、1回目と2回目の間の局面の勝敗ラベルは**未来の2回目の強制悪手**で汚染される。(b) 強制前の健全な序盤・中盤局面が全捨てされるため、実際の対局で最も重要な「きれいな盤面からRENを始めるか」の分布が欠落し、崩れた盤面ばかり学習する。(c) 3万ノード・SURV限定（[L98](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L98)）で集めた勝敗は12万ノード・SURV有りの本番より土台死が遥かに多く、本番に対して過剰に臆病な価値関数になる。
   - **検出法**：1回強制 vs 2回強制で価値ヘッドの校正誤差（Brier/ECE）を比較し、3万ノード自己対戦と12万ノード本番のREN生存率の乖離を測る。

5. **対戦相手プールと単一 `OppFc` モデルへの過適合**
   [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L389-L390) と [L428-L429](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L428-L429) の `OppFc` は `theta_snap_0850.json;ren=20;pc=0` 固定。学習相手プールも同系統ボットのみで、開幕4列REN・高速PC・凝視待ちを使う相手が不在。`OppFc` は相手の4列REN起爆やPC 10段を予測できず、ネットも「相手が `theta_snap_0850` 通りに打つ」前提を暗記する。
   - **検出法**：学習プール外の相手（開幕4列REN特化、PC特化、意図的遅延ボット）に対して評価セットを回し、勝率と `fc_lines` 予測誤差を測る。

---

### 2. ネット入力（[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs)）の致命的欠落・スケーリング破綻・情報不整合

1. **REN勝敗を決める最重要情報が軒並み欠落**
   - **下穴列と `gmask` が無い**（[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L84-L93), [L101-L122](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L101-L122)）：`Switch` が最重視する `gmask`（[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L80)）や下穴列位置、`hole_col_excess` が一切入っていない。さらに [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L64) が明記した「一番上の穴の深さ」が未実装で、`well` にすり替わっている。
   - **井戸の列 `st_well` が無い**（[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L49-L50), [L136-L137](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L136-L137)）：設計書（[L65](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L65)）に反し `mode` と `stacked` だけで、どの列に4列RENを組む／組んでいるかネットに不可視。
   - **相手の現在状態・時刻差が無い**：`now - opp.last_lock`、`opp.ready_at - now`（相手が750ms消去硬直中か否か）、直近20秒送受量、S5の待ち上限枠（`ENCODE_VERSION=1` に予約漏れ）がすべて欠落。
   - **自手ロック時刻と確定時刻の相対関係が潰れている**（[L111-L118](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L111-L118)）：お邪魔は `now` 基準の粗い4区分（`<250, <500, <1000, >=1000`）でしかなく、`confirm_at = now+260` と `now+490` が同一バケットに入る。`time_ms = 300` の手で間に合って相殺できるか、せり上がって死ぬかの境界が表現できない。
   - **候補の `CandInfo` に相殺結果とPV後状態が無い**（[L64-L75](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L64-L75)）：`attack` は相殺前、しかも1手目のみ。`after` は最大6手先なのに、PV中の総火力・自相殺量・正味送信量・PV後の `b2b/ren/hold`・1手目のTスピン/PC判定が欠落。

2. **スケーリング破綻**
   - `avg_piece_ms(opp) / avg_piece_ms(me).max(1.0)`（[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L139)）はクランプ無し。しかも `last_pieces_ms` は消去硬直 `750ms` を含む（[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L193)）ため、相手がRENに入った瞬間に速度比が約4倍へ跳ね上がり、「速度」と「消去中」が混濁する（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L746) ではわざわざ `line_clear_ms` を引いているのに `encode.rs` は忘れている）。
   - `c.search_value`（[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L153)）も未クランプ。`NO_FIRE` や `-8000` 罰がそのまま入れば線型層を破壊する。

3. **本番（wasm/ブラウザ）との情報不整合・擬似リーク**
   - [encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L107-L108) は `bag_left_kinds(p)`（[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L88)）でエンジン内部の `p.bag.left_in_bag()` を直接読む。ネイティブ自己対戦では相手の `bag` が常に正確だが、ブラウザ／外部対戦では相手の `Bag` 構造体は実在しないため `seen` から逆算（[ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1458-L1463) 方式）しないと、学習時と本番で相手の残袋7ビットが丸ごと壊れる。
   - **検出法**：ネイティブ対戦とブラウザダンプ局面で `encode_state` 出力を全要素比較し、`bag_left_kinds`・速度比・異常値（`|x| > 5`）を自動検査する。

---

### 3. ネット構造（[vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs) / [az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py)）の欠陥とブラウザ予算圧迫

1. **設計値の3倍超に肥大化したパラメータと非効率な配分**
   [AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L72) は「全結合128→64、重み10万未満」と書くが、[az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py#L22) の既定値は `c1=32, c2=32, hs=256, hc=128, hj=128` で総パラメータ数は**約30.6万（f32で1.22MB超）**。うち `state` 層だけで20.7万（68%）を消費し、肝心の候補×局面の相互作用を担う `joint` は1層（384→128）しかない。
2. **縦方向の並進不変性がゼロ**
   [az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py#L41-L49) と [vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs#L63-L83) は24段を「独立した24チャネル」として横1D畳み込みするだけ。高さ3段目のTスピン地形やREN種と、高さ11段目の同じ地形で重みを全く共有しないため、限られた学習試合数では高さ帯ごとに過学習する。
3. **候補間の相対比較ができない**
   [vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs#L160-L189) は各候補を独立に処理するため、`search_value` の基準値が局面ごとに上下する状況で「1位との差」を直接読めない。
4. **ブラウザ探索予算を確実に食いつぶす**
   64候補評価は約960万MACs（約1,920万FLOPs）＋毎回 `im2col` コピー＋64回の `pv_line`・`hollows` 計算。wasm32のスカラ実行（[vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs#L31-L42) にSIMD実装なし）ではネイティブ1.3msが5〜12ms以上に悪化し、フォアグラウンド約50ms（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1153)）の15〜30%を奪う。特にお邪魔せり上がり直後の `bg_next` ミス局面で探索ノードが激減する。
   - **検出法**：実ブラウザwasmで64候補の `normal_cands + encode_cand + VNet::eval` のp50/p99時間と、導入前後の探索ノード数中央値を計測する。

---

### 4. 候補リスト（[cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs)）と `pv_line`（[ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1358-L1381)）のバグ

1. **多様性枠が設計未満で相殺・REN地形の選択肢が入らない**
   [cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L20-L25) のグループ分けは `(m.hold, m.pl.piece == Piece::T)` の4区分のみ。「今消す／消さない（相殺 vs 温存）」「REN列を空ける／埋める」が欠落しており、Tが現在・HOLDに無い手番では最大1手しか追加されない。
2. **`pv_line` が物理的に壊れた盤面を生成する重大バグ**
   [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1366-L1379) は、`CancelPlan` 付きで `advance_c(sb, m, c, true)`（ソリッド行をせり上げる）を呼びながら、探索木に保存された `b.mv` をそのまま再生する。探索木が `cx_rise = false`（または `cancel = None`）で作られていた場合、せり上がりで盤面が上へずれた後に**旧座標 `m.pl.y` のまま `Board::place` がビットOR**され、ブロック内部にミノがめり込む不正盤面が生成される。さらにソリッド行（穴なし10ビット全埋め）は `encode_state` の実盤面（穴ありお邪魔）と分布が乖離し、下穴掘りの可否を完全に誤認させる。
3. **候補ごとに `line_len`（先読み深さ）が極端に不揃い**
   `CcSearch` の下降重み `((e-min)+10)^2 / (rank^2+1)` により、1位候補のPVは6手先（`rose > 0`）まで伸びる一方、下位候補・多様性枠は未展開で `line_len = 1`（`rose = 0`）のまま返る（[cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L29)）。1手先の低い盤面と6手先のお邪魔せり上がり後の高い盤面を同じ `cand` ネットで並べれば、下位候補が不当に安全と誤評価される。
   - **検出法**：`pv_line` 再生の各手で衝突検査（`board.collides`）と着地検査を行う単体テストを書く（`cx_rise = false` の木＋非空 `CancelPlan` で即座に失敗する）。また候補順位ごとの `line_len` 分布を出力する。

---

### 5. 待ち（Stall）計画と設置ルール仕様書（[ds-stall-algo/BRIEF.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-algo/BRIEF.md), [ds-stall-sim/BRIEF.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-sim/BRIEF.md)）の破綻

1. **「お邪魔がせり上がる時刻まで待つ」という力学上の誤解**
   [AZ-PREP-TASKS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-PREP-TASKS.md#L64) は「お邪魔がせり上がる時刻まで遅らせる候補」を掲げるが、PPTおよび [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L282-L305) では**お邪魔は自ミノの設置時にしかせり上がらない**。空中で待ってもお邪魔は先にせり上がらず、むしろ未確定お邪魔が確定して「次の非消去設置で受けてしまう」か、消去設置で相殺するタイミング合わせにしかならない。
2. **設置ルール仕様の抜けと極端な遅延エクスプロイト**
   - [ds-stall-algo/BRIEF.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-algo/BRIEF.md#L11-L16) と [ds-stall-sim/BRIEF.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-sim/BRIEF.md#L10-L16) は、(a) 接地前の空中移動が15回制限を消費するか否か、(b) **Oミノ回転がロック遅延をリセットするか否か**（実PPTではリセットしない）、(c) 経過時間による重力加速（マージンタイム）を明記していない。
   - 固定重力 `GRAVITY_MS = 1000` で「各最下段更新ごとに15回×0.5秒」＋「HOLDで2体分」（[ds-stall-algo/BRIEF.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-algo/BRIEF.md#L21-L23), [L37](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-algo/BRIEF.md#L37)）を許すと、1手で15〜40秒粘る手順が合法になり、180秒制限の試合が簡単に遅延引き分けゲームへ崩壊する。
3. **ルート限定・割り込み不可の待ちは実戦で自滅し、相手モデルも破綻する**
   [ds-stall-sim/BRIEF.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-sim/BRIEF.md#L23-L26) と [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L266) の設計は、一度「3秒待ちルート」を返すと3秒間**中断して即ハードドロップする仕組みが無い**。待ち中に相手が火力を撃ってきた瞬間に即撃ち返せなければ、待ちは単なる硬直自殺になる。また現行 `OppFc`（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L330-L339)）は相手が最短時間で置く前提なので、相手も待つ環境では確定時刻が完全に外れ、点推定ではなく「最短〜最長の着弾時間幅」を扱う相手モデルへの刷新が不可欠である。
   - **検出法**：待ち有効で自己対戦を回し、1手あたり平均滞空時間・引き分け率・待ち中の被弾死亡率を計測する。

---

### 6. 今夜のリファクタが24試合一致テストをすり抜けて強さを壊す点

24試合一致テストは「ネイティブ・非時間制限・既定設定・`chooser=None`・`reseed=None`・`cx_on=false`」しか通らないため、以下の重大欠陥をすべて見逃している。

1. **`V3_CX_FC`／`cx_rise` 有効化がブラウザの先読みと木再利用を全滅させる**
   [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1072) は `if self.cx_on { return false; }` で `can_speculate_normal` を無効化し、[ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L969), [L1115](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1115), [L1197](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1197), [L1238](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1238), [L1533](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1533), [L1558](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1558) は `cancel.is_some()` で木再利用・`bg_next` を全拒否する。S0で「普通の積みの探索にもせり上がりを入れる」と、ブラウザ版は毎手コールドスタート＋ブロッキング経路へ落ち、さらに `FC`（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L374)）と `FCX`（[L403](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L403)）が別キャッシュのまま3万ノード化されるため、実質ノード数激減とウォッチドッグ超過を引き起こす。
2. **`reseed` 修正が「両者同一ツモ」を破壊し、既存データとも乖離する**
   [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L254) の `p.bag.redraw(rs ^ 0x51AF_F1E0 ^ k as u64, rs ^ 0x9E37_79B9)` には2つのバグがある。(a) `^ k as u64` のせいで、同じ袋に居る両者に**異なる残袋順**を配ってしまい [AZ-PREP-TASKS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-PREP-TASKS.md#L17) の「両者同じツモは保つ」に反する。(b) 一方が先に次の袋へ入っていた状態で `reseed` すると、両者の `rng` が同じ `future_seed` にリセットされ、以降の袋番号が**試合終了まで永久に1袋ずれる**。また既存オラクル／中断学習データの分岐再現も静かに変化する。
3. **`Rules` の `OnceLock` がwasmでパニックまたは無音ルール不整合を起こす**
   [rules.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L115-L132) はプロセス生涯で1回しか `Rules` を確定できない。ブラウザのWeb Workerは複数試合・UI設定変更を跨いで常駐するため、初回利用後に設定変更すると `set_rules` は **wasmパニック（ワーカー死亡）**、呼ばなければ**旧ルールのまま無音で対局継続**となる。また [rules.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L148-L155) はTスピンMini火力・お邪魔1回せり上がり上限（PPTの8段上限）・PC時REN/B2B加算をモデル化していない。
4. **`Switch` の `ModeChooser` / `stack_tail` / `mode_override` にオフバイワン・状態破損・自死バグがある**
   - [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1716)（`ModeAt::Start`）は `self.n += 1`（[L1759](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1759)）前に `self.n` を渡すが、`mode_override`（[L1983](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1983)）はインクリメント後の `self.n` を渡す（`abort_at` は `self.n - 1` [L1924](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1924)）。
   - `stack_tail` でルールが中断・発火を選んだ後（既に `sp -= 1`, `aborts += 1`, `last_end` 更新済み [L1934-L1946](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1934-L1946)）に `mode_override` が `Mode::Stack` へ上書きするとカウンタが戻らず、さらに `cands.is_empty()` で `fire_now = true` の局面を `Mode::Stack` に上書きすると `m = None` を返して**即自殺**する。逆向き（`Stack` → `Normal`/`Ren`）では `sp` が減らない。
   - `stack_step_finish_inner`（[L1515](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1515)）は中断時に `timed = false` でフル12万ノード通常探索を同期実行するためブラウザの時間予算を超過し、`stack_step_begin`（[L1397-L1401](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1397-L1401)）は `V3_SURV=2` 発火時に `surv_fork` を2回実行する。また `V3_DEADMAX`/`V3_SURV`/`max_pieces` 終了は `ModeChooser` を完全に素通りする（[L1770-L1886](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1770-L1886)）。
5. **`MatchState` 保存／復元が `Switch` の内部状態を保存しない**
   [save.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game/save.rs#L3-L4) はボットをシリアライズしないため、ディスクから復元して新 `Switch` を繋ぐと `mode`/`sp`/`st_well`/`ren_started`/`oatt` が初期化され別ゲームになる。テスト（[L142-L149](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game/save.rs#L142-L149)）は同一プロセスの生きた `CcStyleBot` を使い回しているため検出できていない。

---

### トップ8リスク順位と安価な検出テスト

| 順位 | リスク | 最も安価な検出テスト |
|---|---|---|
| **1** | **`cx_on`／`V3_CX_FC` 有効化でブラウザの先読み・木再利用が全停止し、実戦ノード数が激減**（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1072), [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L969)） | `V3_PACE="bg=60000,fg=20000"`＋`V3_CX_FC=1` で20試合回し、`BranchInfo::pace` の `bg_hit` 率と平均有効ノード数を確認（現行比でヒット率がほぼ0%になるのを即確認）。 |
| **2** | **`pv_line` のソリッド行せり上がり＋旧座標再生による不正 `after` 盤面生成と `line_len` 不揃い**（[ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L1358-L1381), [cands.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/cands.rs#L29)） | `cx_rise=false` の探索木に非空 `CancelPlan` を渡して `pv_line` を呼び、各手で `board.collides` と着地条件をアサートする単体テスト（1秒未満で失敗検出）。 |
| **3** | **180秒キャップ＋`W - 3L` と2サンプル分岐ロールアウトの雑音による「引き分け逃げ／学習崩壊」**（[AZ-DESIGN.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L88), [L102-L106](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-DESIGN.md#L102-L106)） | 50局面で2シード組×2回の分岐ロールアウト一致率と引き分け率を計測。さらに既存自己対戦データ上で `W-3L` が「REN開始しない」を過剰に選ぶかオフライン検証。 |
| **4** | **`encode.rs` の重要特徴欠落（`gmask`/下穴列、`st_well`、相殺後量、速度比の750ms混入、相手 `bag` 不整合）**（[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs#L84-L156)） | 現行中断モデル／開始予測モデルの入力と `encode_state` だけでオフライン勝敗・REN死予測のAUCを比較（`encode.rs` が既存モデルに負ければ特徴不足が確定）＋`avg_piece_ms` 比の最大値ログ検査。 |
| **5** | **`reseed` の `^ k as u64` と袋番号ズレによる両者ツモ非対称化**（[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L254)） | `t=0` と「片方が1袋先行した時点」で `reseed` し、`ps[0].seen` と `ps[1].seen` の完全一致をアサートする単体テスト（即失敗する）。 |
| **6** | **`Switch::stack_tail`／`mode_override` の `n` ズレ・カウンタ破損・`m=None` 自殺・未保護終了経路**（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1513-L1521), [L1920-L1992](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1920-L1992)） | `ForcedModes` で「中断→Stack強制」「発火(`cands.is_empty()`)→Stack強制」「Stack→Ren/Normal強制」を `choose` と `choose_paced` 両方で通す単体テストを書く。 |
| **7** | **30.6万パラメータ＋スカラwasm `VNet`＋`normal_cands` によるブラウザ遅延超過**（[az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py#L22), [vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs#L160-L189)） | `selftest.az` をwasmビルドに載せ、実ブラウザのWorkerで64候補の `normal_cands + encode_cand + VNet::eval` を100回計測し、8ms上限とフォアグラウンドノード減少幅を測る。 |
| **8** | **`Rules` `OnceLock` のwasm設定変更パニック／無音無視と、待ち仕様の中断不能・無限遅延**（[rules.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L115-L132), [ds-stall-algo/BRIEF.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-stall-algo/BRIEF.md#L11-L23)） | 同一wasmインスタンス上で「1試合実行 → `v3_set_setting("V3_RULES", ...)` 変更 → 2試合目」を走らせる結合テスト、および空盤面Oミノ・高段差盤面での最大待ち時間上限チェック。 |
