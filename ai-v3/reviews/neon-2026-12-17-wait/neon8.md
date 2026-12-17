[BRIEF8.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/BRIEF8.md) の指示に従い、[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md)（v8）を [neon7.clean.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/neon7.clean.md)、[WAIT-THEORY-v7.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY-v7.md)、および [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md) と照合してレビューします。

---

## 第 1 部：第 7 ラウンドの指摘 5 件（致命 1 件・重要 1 件・軽微 3 件）の修正判定

1. **R7 致 1（6 章・10 章の二重 `ceil` 矛盾、`frame_to_ms` 衝突、`δ ≥ D(p)` の `t_b` 矛盾：[neon7.clean.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/neon7.clean.md#L40-L49)）— 致命的問題はすべて修正済み（`fixed`；文言・`f = 1` の軽微な残差のみ）**
   - **修正済み**：[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L94-L97) でコマ `f` の区間を `[τs(f), τe(f)]`（`τe(f) = s + floor(f × dt + 1e-9)`、`τs(f) = τe(f − 1) + 1`）に分離し、置く時刻を `τe(k)`（`round`→`floor`）、`lock_by` の `t_b` を `τs(K)`（`δ ≥ D(p)`）／`τs(f + 1)`（`δ < D(p)`）([WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L109-L112))、10 章の表の基準時刻を `τe(f̂)` ([WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L174)) に統一した。これにより全 `f ≥ 0` で `f(τe(f)) == f`、全 `t < t_b` で `f(t) ≤ K − 1`（または `≤ f`）、`lt ≥ τe(f(t) + 1) > t`、全 `f ≥ 2` で `frame_of(τs(f) − s) == f`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L576-L579)）が成立し、R7 の 3 症状すべてが解消した。
   - **軽微な未反映（`minor`）**：L93 の「そのコマ**より前に**置かれていれば `None`」（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L93)）が「そのコマ**までに**」へ直っておらず、L94 の「今の `frame_to_ms(f)` と同じ」も `f = 1` のみ 1 ms 差がある（第 2 部 1 参照）。

2. **R7 重 2（9 章 `replay_line_waited` の途中せり上がりソリッド行と `score_lock` 配列外参照：[neon7.clean.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/neon7.clean.md#L51-L53)）— 修正済み（`fixed`）**
   - [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L152-L154) で「`pv_line` の `cx_rise` と同じく 1 列あいた段で上げる」と明記済み。後続手は `y` を累計せり上がり段数だけ上げて置くため途中段の穴列を埋めず、偽消去・`lines ≥ 5` パニックは起きない。

3. **R7 軽 3（10 章の重複文・`t̂_q ≥ t_b`・`u_0` 後続 `q` 表・`c`/`u_0` ヒット条件・`(now, max(t, τe(f̂))]`：[neon7.clean.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/neon7.clean.md#L55-L60)）— 修正済み（`fixed`）**
   - 旧 L176 の重複文を削除し、[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L178-L182) で `t̂_q ≥ t_b` の除外、`u_0` 項目の新しい `WaitPlan` と `u_0` 後の局面に対する後続 `q` 表、`c`/`u_0` のヒット条件、`(now, max(t, τe(f̂))]` のすべてを反映済み。

4. **R7 軽 4（7 章の空 `finish` 判別と 10 章 `t + m ≥ t_b` の文言：[neon7.clean.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/neon7.clean.md#L62-L64)）— 修正済み（`fixed`）**
   - [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L119) で `finish: Option<Vec<(u32, u8)>>` とし、[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L184) も「計画の経路のまま置く（`finish` があれば `t_b` からそれ）」へ統一済み。

5. **R7 軽 5（8 章 `cand_for_move`・`move_cand`、9 章 `lt + ℓ`、7 章 Step 5 出現判定、11 章 `input_ms > 0`：[neon7.clean.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/neon7.clean.md#L66-L72)）— 3 点修正済み、7 章 Step 5 のみ軽微な曖昧さあり（`minor`）**
   - 8 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L145-L146)）、9 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L155)）、11 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L188)）はすべて反映済み。
   - 7 章 Step 5（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L133)）は出現位置の死判定を Step 5 内に併記したため、Step 3・4 の死判定との前後と「今出現する側だけ」の条件を明示しないと消去中プレイヤーの誤判定や同時死規則の微小なズレを生じ得る（第 2 部 2 参照、実装 2 行で解消する `minor`）。

---

## 第 2 部：v8 の新しい穴・未解決の穴（重大度別）

`fatal`・`important` は該当なし。以下はいずれも実装時に 1〜2 行で収まる `minor` のみです。

1. **`minor` — 6 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L93-L94), [L110](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L110)）の `state_at` 文言・`τs(1)` と `frame_to_ms(1)` の 1 ms 差・`lock_by` 開始コマ**
   - **問題とコード根拠**：
     1. L93「そのコマ**より前に**置かれていれば `None`」は、[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L591-L599) の `state_at`（コマ `f` 終了時点で既に置かれていれば `None`）および v8 自身の L109（「置くコマを `K` として…コマ `K − 1` までなら `state_at` は必ずある」）と 1 コマ文言がずれている。
     2. L94 で `τs(f) = τe(f − 1) + 1` に「今の `frame_to_ms(f)` と同じ」とあるが、[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L823-L826) の `frame_to_ms(f)` は `f ≥ 2` で厳密一致する一方、`f = 1` のみ `frame_to_ms(1) = 0`（対して `τs(1) − s = 1`）。`frame_of(0) == frame_of(1) == 1`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L576-L579)）なので入力変換は破綻しないが、万一 `input_ms < dt` のカスタム規則で `K = 1` の `W` ができた場合に `t_b` へ `frame_to_ms(1)` を使うと `t_b == now` になる（`t_b` には定義どおり `τs(1) = s + 1` を使うべき）。
     3. L110 で `δ < D(p)` の走査開始を「`δ` のコマ」としているが、`τs(K) ≤ δ < τe(K) = D(p)` では `f(δ) == K` となり `state_at(K)` が `None` を返す（また任意の `δ` で `f = f(δ)` からは `lt ≥ τe(f(δ) + 1) > δ` のため必ず不成立）。
   - **修正案**：L93 を「そのコマ**までに**置かれていれば `None`」、L94 に「（`f ≥ 2` は今の `frame_to_ms(f)` と同じ、`f = 1` は `s + 1`）」、`lock_by` は `f(δ) − 1` から走査（または `state_at` が `None` ならスキップ）とする。

2. **`minor` — 7 章 Step 5（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L133)）の出現位置死判定の順序と対象**
   - **問題とコード根拠**：L133 は「5. 死の判定（次のミノの出現位置がふさがるかもここで見る）。死があれば終わり。」と一括で書いているが、[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L210) の `apply_move` は消去遅延中（`rise_at[i].is_some()`）でも `ps[i].current` を次ミノへ先行更新する。また現行 [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L335) は Step 3・4 のロックアウト／天井越え死を先にチェックして終了し、両者生存時のみ次ループ先頭（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L263), [L282](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L282)）で `planned[i].is_none() && rise_at[i].is_none()` の側だけ `movegen::spawn` を見る。Step 5 で無条件・一括に出現判定すると、(a) 消去遅延に入った側を `t + ℓ` 前に誤死させ得る、(b) 片方ロックアウト／天井越え＋もう片方出現詰まりの同時刻に現行の勝敗（後者勝ち）が引き分けへ変わりテスト 3（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L202)）の厳密一致と齟齬が出る。
   - **修正案**：Step 5 を「まず Step 3・4 による死があれば終わり。両者生存なら、`planned`・`rise_at`・待ちがいずれも無い（今ミノが出現する）側だけ出現位置を見て、ふさがっていれば死で終わり」の 2 段に分ける。

3. **`minor` — 6 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L98)）・8 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L139)）の `finish_from` 目標キーと `R` の `hold` 区別**
   - **問題とコード根拠**：7-bag の境界などで `me.hold == None` かつ `me.queue[0] == me.current` の局面では、同じ `Placement` に対して `hold = false`（HOLD は空のまま、次は `queue[0]`）と `hold = true`（`current` を HOLD に入れ `queue[0]` を置き、次は `queue[1]`；[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L180-L186)）が異なる合法手となる。`finish_from` の目標と到達集合 `R` を設置（`Placement`）だけでキーにすると両者を混同する。
   - **修正案**：既存の [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L798-L800)（`route_for`）や 8 章 L145 と同じく、`finish_from` の目標および `R` は `(place_key(&pl), hold)` で区別する。

4. **`minor` — 8 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L147)）・9 章（[L156](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L156), [L162](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L162)）の実装細部（`encode::side`・`saturating_sub`・窓の端）**
   - **問題とコード根拠**：
     1. 現行の [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1236-L1251)（`encode::side`）は `confirm_at ≤ now` の `incoming` を `g[1]` と `PACKETS` に入れているため、8 章 L147 を満たすには段取り 6 の版 4 入力で `confirm_at ≤ now` を `g[0]`（確定済み）へ合算して `g[1..]`・`PACKETS` から除く変更が必要（段取り 2 のテスト 3 には影響しない）。
     2. 9 章 L156 の `n = 確定済み + 確定する分 − p の火力で相殺する分` は火力が超過したとき `0` 下限（`saturating_sub`）。また L162 の起きられない窓は `t == t_b` でも Step 2 が先に動くため半開区間 `(t_b, ...]` ではなく閉区間 `[t_b, lt (+ ℓ) − g]` が正確。
   - **修正案**：いずれも実装時に 1 行で揃えられるため、コード化時にそのまま反映すればよい。

5. **`minor` — 10 章（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L177-L179)）の表フィルタ境界**
   - **問題とコード根拠**：L179 の既知時刻起床 `c`・`u_0` も `t_b` 以上（`< t_b` を満たさないもの）は起きないので表に入れない。また L177 の `t̂_q ≤ now` を次コマ `f(now) + 1` へ送る処理と L178 の `t̂_q ≥ t_b` 除外は、デフォルト規則（`input_ms = 50 > dt`）では常に `τe(f(now) + 1) < t_b` のため順序によらず一致するが、`input_ms < dt` のカスタム規則では `f̂_q` 決定後に `τe(f̂_q) ≥ t_b` で弾く方が安全。
   - **修正案**：表生成時に共通して「エントリ時刻 `< t_b`」の 1 行チェックを入れる。

---

## 第 3 部：判定

第 7 ラウンドで残っていた致命 1 件（コマ境界の二重 `ceil` と `t_b` 矛盾）、重要 1 件（`replay_line_waited` の途中せり上がりソリッド行）、および軽微 3 件はいずれも適切に解消されました。`[τs(f), τe(f)]` によるフレーム時刻変換、`WaitPlan`（`max_route` / `finish: Option<...>`）と `match_run` の 6 段同時刻処理、規則の上の安全（穴非依存証明を含む）、`replay_line_waited`、実時間の事前計算表（`τe(f̂)`・`u_0` 項目・テスト 5）まで一貫して矛盾なく実装可能な状態に達しています。残る指摘はいずれも実装時に 1〜2 行で収まる軽微な細部のみです。

**残る致命的な問題：なし**
