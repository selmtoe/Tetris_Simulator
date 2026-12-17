[BRIEF2.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/BRIEF2.md) の指示に従い、[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md)（v2）を [neon1.clean.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/neon1.clean.md)・[WAIT-THEORY-v1.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY-v1.md)・[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md) と照合したレビュー結果をまとめます（行番号は各ファイルの行番号で表記します）。

---

## 第 1 部：第 1 ラウンド 12 項目の修正判定

**結論：完全修正（`fixed`）は 0 件**。方向性の前進はあるものの、12 項目すべてに未修正の穴または修正に伴う新たな破綻が残っています。

1. **項目 1（定理 1 の `View` 不変性）— 未完（`fatal`）**
   - **主張**: 定理 1 を物理遷移に限定し、`View` の時刻値は 2.2 に分離。「相手は今のミノの手をもう決めている（3 章、定理 3）ので待ちの木の中では効かない」（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L61-L63)）。
   - **まだ誤っている点**:
     - 相手が消去中 **(B)**（`u` で `q'` を決める）、待ち中 **(C)**（起床時に決める）、および同時操作可能時（`t = 0` や同時ロック/消去終了時の `i = 0`→`i = 1`：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L262-L294)）では相手はまだ手を決めておらず、こちらの設置時刻 `T`（`ready_at`, `last_lock`, `confirm_at = T + 950`）や早期 HOLD が**木の中で直接 `View` を通じて相手の選択に影響する**（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1238-L1258) の 250/500/1000 ms バケット境界、[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1344) の `ply` 切り上げ）。
     - 定理 1 は「今のミノの設置 `p`」しか固定しておらず、こちらの**次ミノ以降の絶対ロック時刻**を固定しないまま試合終了時の盤面・勝敗不変を主張している（第 2 部 1 参照）。なお「3 章、定理 3」は「4.1、定理 3」の誤記。
   - **修正案**: 定理 1 の不変範囲を「こちらの次ミノ設置前まで（または両者の後続ロック絶対時刻も固定したとき）」と明記し、2.2 から「木の中では効かない」を削除して (B)・(C)・同時 `ready_at` での `View` 依存を明示する。

2. **項目 2（境目 `o_j - 300` 欠落・`b5(b4)` 過剰・将来 `b3` 欠落）— 未完（`fatal`）**
   - **主張**: `b2 = u`（消去なら `o + 650`）と `b4 = u - 950` を導入し、`b6` で消去時に `b2・b3・b4・b5` を `-650` シフト（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L40-L47)）。
   - **まだ誤っている点**:
     - `b6` が依然として **`b4` を `-650` シフト（`u - 1600`）している**。送信は常にロック時刻 `T` で行われ `confirm_at = T + 950`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L332)）のため `u - 1600` は偽境目であり、テスト 2 を原理的に不能にする（第 2 部 1 参照）。
     - **`b6` に `b1 - 650`（`o - 650`）が抜けている**。両者が消去するとき `o - 650` 跨ぎでこちらのせり上がり死と相手のロック/ロックアウト死の前後が入れ替わり定理 1 が破綻する（第 2 部 1 参照）。
     - **`b3` に相手の将来ロック `o_j` が生む確定時刻 `o_j + 950`（消去時 `o_j + 300`）が明記されておらず**、さらに複数手 `o_j` の添字が消えたため、定理 2 で `b3` を一律「前もって時刻の分かる境目」と誤分類している（第 2 部 1・2 参照）。
   - **修正案**: `b6` を `{b1, b2, b3, b5}` の `-line_clear_ms` に改め（`b4` を除外）、`b3` に既存 `me.incoming` と将来 `o_j + garbage_grace_ms` の両方を明記して既知／未知を区別する。

3. **項目 3（等号点・不等号向き・`time_cap_ms`・`reseed`・`tl`）— 未完（`important`）**
   - **主張**: `b1` に 3 通り、`b3`/`b4` に `<=`、`b5` に `time_cap_ms` を追加。`reseed`・`tl` は「試合の結果には関わらない」（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L42-L59)）。
   - **まだ誤っている点**:
     - `b2`（`T = u`）・`b6(b2)`（`T + 650 = u`）・`b6(b1)`（`T + 650 = o`）の等号点が 3 通り（同時死亡で引き分け、`T + 650 = u` は `i = 0` が先に `rng` を消費：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L305-L335)）として扱われていない。`b5` も `t_next >= cfg.time_cap_ms`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L303)）で `>=` 側が打ち切りだが向きが未記載。
     - 定理 2 の「直前・直後」が境目ごとの開閉（`b3` は `c - 1` / `c`、`b4` は `u - 950` / `u - 949`、`b5` は `time_cap_ms - 1`）を区別していない。
     - `reseed` は設定時（`cfg.reseed.is_some()`）にツモ袋と穴 `rng` を書き換えて**試合結果（勝敗含む）を直接変える**（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L266-L281)）。「結果に関わらない」は誤り。
   - **修正案**: 全境目の開・閉・等号点（整数 ms の厳密な代表点）を表に明記し、定理 1 の前提に `cfg.reseed == None`（または `rt, rt - line_clear_ms` を `B` に含める）を加える。

4. **項目 4（系 1 の反例と重力定数）— 未完（`fatal`）**
   - **主張**: 系 1 を撤回し、定理 2 で区間の両端 `T = a, b` を採用、区間が `D' - m'` より長い場合は付録 A5 で分割（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L79-L86), [L202](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L202)）。`bench/src/wait.rs` の重力コメントは 0.6 秒へ修正予定（[L218](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L218)）。
   - **まだ誤っている点**:
     - 定理 2 の証明ステップ 2（`[a + m', b + D']` を両端 `a, b` で覆える）が**適応方策（閉ループ）・離散ギャップ・`D' = m'`（O ミノ等での 0 除算）・せり上がり穴乱数による `m', D'` 未確定**の 4 点で破綻している（第 2 部 2 参照）。
     - `L(p, c - 1)` は途中で相手が攻撃しても起きられず、逆に `W(p)` は `c` より前に置けないため、「相手が動かなければ `c - 1` で置き、相手が先に動けば起きる」が表現できない（第 2 部 2 参照）。
     - コードベースに「直後（`>= target_ms`）」の経路を作る関数が存在しない（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L833-L882) は `<= target_ms` のみ）。なお [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L777) のコメントは依然 `1 row/s` のため、実装側 `StallRules::default()` と整合確認が必要。
   - **修正案**: 期限つき条件待ち `W(p, deadline)` を基本単位に統合し、離散到達時刻と `D' == m'` ケースを明示的に扱う（第 2 部 2 参照）。

5. **項目 5（系 3：消去硬直・stale `ready_at`・同時手番・事後条件付け）— 未完（`fatal`）**
   - **主張**: 相手状態を (A)/(B)/(C) に分類し、`opp.ready_at < opp.last_lock` で消去中を検出、`t_q <= now` を除外（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L92-L105)）。
   - **まだ誤っている点**:
     - **同時操作可能時（`t = 0`、同時ロック/消去終了）が未修正**：`i = 0` の決定時点で `opp.ready_at == now && opp.ready_at >= opp.last_lock` となり (A) と誤分類されるが、`i = 1` はまだ手を決めていない（出現窒息死すらしうる：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L262-L294)）。
     - **定理 2 自身の `L(q, τ)` と定理 3 が矛盾**：相手が遅延固定手 `L(q, τ)`（現行 [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L888-L915) の `Max`/`BeforeGarbage` 含む）を選んだ場合 `t_q != opp.ready_at + q.time_ms` となり、`t_q <= now` 除外が誤動作する（第 2 部 3 参照）。
     - **`ω` のベイズ更新が欠落**：`t_q <= now` の非待ち手が脱落しても待ち確率 `ω` が増えず、残存する稀な遅い `q` に過大な確率が集まる（第 2 部 3 参照）。
     - **(B) の定義が 4.2 と 5 章で自己矛盾**（`u` で起きるのか `q'` まで待つのか）、かつ `u` での相手死亡が脱落（第 2 部 3・4 参照）。また `V3_RULES` で `input_ms = 0, soft_row_ms = 0`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L409-L418) で合法）なら消去中でも `ready_at == last_lock` になり判定不能。
   - **修正案**: `View` に `opp_rise_at: Option<u32>` と `opp_decided: bool`（または同時刻手番の明示）を追加し、相手モデルに `L(q, τ)` と `ω` のベイズ更新を組み込む。

6. **項目 6（出来事の節 `E`・`finish_from` 遅延・10% 失敗・HOLD 不可・`b4` 除外）— 未完（`fatal`）**
   - **主張**: `E` に相手死・`u`・時間切れを追加。返し手は実ロック時刻で計算、`finish_from` を単一始点化、元経路 `p` で非空保証、HOLD を待ち開始時に反映（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L110-L120), [L140-L148](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L140-L148)）。
   - **まだ誤っている点**:
     - 消去手 `p` の `c - 650` 起床は **`c - 650 <= now` の過去化**と **`finish_from` 遅延（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L626-L637)）により `t_lock + 650 > c` となって必ず `c` に間に合わない**問題がそのまま残っている。
     - `E` の同時刻イベント（`t_q == D(p)`, `t_q == c`, `t_q == time_cap_ms` 等）および `c` 起床後に再び `W` を選んだときの **`confirm_at <= now` 無限 0 ms 起床ループ**（`me.confirm` はロック時まで走らない：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L322)）が未処理（第 2 部 4 参照）。
     - **待ち開始時に HOLD を使わなかった `W(p)` の起床後 `Action::HOLD` が依然未対応**（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L623), [L655](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L655)）。
     - `finish_from` を 1 回探索にしても、BFS 状態に重力・ロック遅延・リセット回数が無い（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L629), [L753](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L753)）ため最大 10% の失敗が残り、失敗時は即座に置けず `D(p)` まで待たされる。
     - 未知の `b4`（`o - 950`, `u - 950`）は `W` でも `L` でも扱えないまま（第 2 部 2 参照）。
   - **修正案**: `c` 前のロックは `lock_by` 逆算の締切起床にし、`confirm_at > now` のみ起床対象にする。`finish_from` に重力/ロック遅延/リセット考慮と未使用時 `Action::HOLD` を追加し、`E` の同時刻規則を明文化する。

7. **項目 7（4.3 相手待ち・4.4 待ち合いの未定義と自己矛盾）— 未修正（`fatal`）**
   - **主張**: 変更一覧（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L212)）では「相手の待ちを確率 ω で入れ、相手の待ちを起こすのは相手側の出来事にした」と記載。
   - **まだ誤っている点**:
     - **本文に反映されていない**：[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L116) は依然として「**こちらの**次の出来事の直後に相手が置く」と書いたままで、相手側確定 `c_opp` が `E` に存在しない。
     - 2 分岐の間の重み配分、`ω` の計算方法（`OppFc` には `W` が無いのに「`π` と同じものから出す」と主張：[L101](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L101)）、相手がどの `q` で上限 `D_opp(q)` まで粘り何火力を出すか（相手側 `stall_routes` コスト未計上）、およびこちらが `D(p)` で待ち負けた直後の相手反撃評価がすべて未定義（第 2 部 3・4 参照）。
   - **修正案**: 相手待ち (C) の事象を `{相手側確定 c_opp, 相手上限 D_opp(q), こちら上限 D(p)}` で再定義し、分岐確率・相手 `q` 選択・待ち負け時の評価式を明記する。

8. **項目 8（バイアス・`Tools` 二重計上・多段待ち・5 章矛盾・`(e3)` 評価）— 一部修正、重大欠陥残存（`fatal`）**
   - **主張**: 5 章の「表はいつ作るか」の矛盾は解消（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L165-L167)）。バイアスは `κ` で補正、`Tools` は `q` の部分木から再構築、`W` は候補入力に追加。
   - **まだ誤っている点**:
     - 5 章の内部矛盾は解消したが、実時間で**待ち始める前に全 `E` 子（~250 回の推論＋部分木）を計算し終える**前提になり実時間遅延が破綻（第 2 部 8 参照）。
     - かたより補正 **`κ` は実速度損・情報利得と過大評価バイアスが交絡し、負になりうる**など理論的に破綻（第 2 部 5 参照）。
     - `OppFc`（3 万ノード）は下位の `q` について部分木を持たないため「残りは `q` の子の値で」（[L154](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L154)）が定義不能で `Tools` を作れない（第 2 部 8 参照）。
     - **2 段目の `W` が実装不能**：`ds-stall-algo/src/wake.rs`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L560-L716)）に途中状態 `PieceNow` から別配置 `p'` への最長粘り経路生成関数が無く、`encode_cand`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1294-L1310)）の `after`/`lines`/`attack`/`rose`/`dies` に `W` をどう詰めるかも未定義。
     - `D(p)`（待ち負け）の葉評価式自体が v2 で消えており、しかも相手が `D(p)` で即反撃する効果も依然未考慮（[L114](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L114), [L118](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L118)）。
   - **修正案**: `L` も同一 1 相手手深さで比較してバイアスを消し、2 段目 `W` は「現経路の継続」に限定するか `PieceNow` 始点の粘り生成を設計に追加、`CandInfo` の `W` 表現と `D(p)` の評価式を明記する。

9. **項目 9（`OppFc` 依存と安全の条件）— 未完（`fatal`）**
   - **主張**: `π` に下限確率を付与。安全の条件を「`E` の全子の最大 `P(負け)` `<= L 最善の P(負け) + δ`」へ変更し、返し手選択にも同規則を適用（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L126-L134)）。
   - **まだ誤っている点**:
     - `W` は全 ~80 `q` の**最悪値** `max_k P_lose(W | k)` なのに、`L 最善` は 0-ply ネットの**期待値** `E[P_lose(L)]` であり、型の不一致により全枝で `L` より安全な `W` まで不当に棄却される（第 2 部 6 参照）。
     - 盲目待ち **`L(p, D(p))` や `L(p, c - 1)` が安全チェックも `κ` も素通りする**抜け穴が発生（第 2 部 2・6 参照）。
     - 返し手規則（[L134](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L134)）に `+ L 最善の P(負け)` の脱落、計画時の安全フィルタ順序未定義、実行時の安全集合空ケース（予測外 `q`・乱数穴）のフォールバック欠落、2 回目起床時の参照 `L` 未定義がある（第 2 部 6 参照）。
     - `OppFc` が PC/REN/待ち/ネット方策を扱わない系統誤差は下限確率だけでは解消されない。
   - **修正案**: 枝ごとの相対比較 `P_lose(W | k) <= P_lose(L | k) + δ`（または `L` 側も同じ枝集合で最悪値評価）に統一し、`L(p, τ)` にも安全規則を適用、安全集合空時は `argmin P_lose` へフォールバックする。

10. **項目 10（計算量 25 ms・`cands.rs` 再利用・`q` まとめ・枝刈り条件）— 未完（`fatal`）**
    - **主張**: 25 ms 見積もりを撤回（「作ってから測る」）。まとめるのは「ネット入力が全く同じときだけ」。枝刈りに「上限までに相手次ミノが置かれない」を追加（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L150-L159)）。
    - **まだ誤っている点**:
      - **`replay_line_waited` のせり上がり後回し・`lock_out` 無視（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1045-L1079)）と根の上位 `CAND_K = 8` 固定による緊急相殺手欠落（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1034), [L1098-L1115](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1098-L1115)）が一切修正されていない**（しかも `finish_from` が HOLD 切替不可のため 8 候補の約半分が起床後に即脱落する）。
      - `encode.rs` が相手盤面全体（`plane(&opp.board)`：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1227)）を入力するため、異なる `q` のネット入力が完全一致することは**ゼロ**。結果、全 `q` × 全 `p` ≈ 250 推論/手へ爆発する（第 2 部 8 参照）。
      - 枝刈り条件（[L157-L159](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L157-L159)）は依然として理論的反例があり（起床後に火力手 `p'` へ切替、時間切れ引き分け、相手自滅待ち、情報利得）、かつ `D(p)` が 4〜10 秒なので「上限までに相手次ミノが置かれない」がほぼ成立せず実用上も機能しない（第 2 部 5・8 参照）。
    - **修正案**: `replay_line_waited` に途中せり上がり・`lock_out` 判定を入れ、緊急相殺・HOLD 別多様性枠を根候補に追加する。コスト削減は安全枝（高火力・確定・上限）＋ `π` 上位への明示的な近似設計へ改める。

11. **項目 11（`last_pieces_ms` 汚染と 700/800 ms 崖バグ）— 方針は良いが仕様未完かつテスト 3 と矛盾（`important`）**
    - **主張**: `last_pieces_ms` から待ち時間を除き、消去遅延を別管理して 700/800 ms 推定を廃止（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L65-L66)）。テスト 3 で「待ちがなければ値が同じ」（[L180](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L180)）。
    - **まだ誤っている点**:
      - **テスト 3 と真っ向から矛盾**：現行コードは [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1215)（700 ms 閾値）、[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1426)（800 ms 閾値：50〜100 ms の高速消去手は 650 を引いていなかった）、[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1343), [L1384](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1384)（`build_plan`/`build_cancel_plan` は 650 を**一切引いていなかった**）であり、650 ms 分離と 700/800 ms 廃止を入れると**待ち無しでも全 3 箇所の値が変わりテスト 3 が必ず落ちる**（第 2 部 9 参照）。
      - 起床後の返し手 `p'` について「待った時間を除いた操作時間」を `movegen` の素の `m.time_ms` とするのか `finish_from` の起床後所要時間とするのかが未定義。
    - **修正案**: テスト 3（不変確認）は「待ち時間のみ除外（既存 650 込み式を維持）」の段階で通し、700/800 ms 崖バグ修正は別ステップ（意図的な差分）に分離する。起床後手の記録定義も明記する。

12. **項目 12（HOLD 乖離・`wake.rs` `hold_for`・版 4 入力・1 章漏れ・テスト 1 論理誤り）— 未完（新 `fatal` 発生）**
    - **主張**: `W` の HOLD を待ち開始時に反映、`hold_for` を修正、版 4 入力にミノ状態を追加、テスト 1（網羅）と 2（無駄のなさ）を分離（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L147-L148), [L173-L179](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L173-L179), [L217](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L217)）。
    - **まだ誤っている点**:
      - **早期 HOLD が `me.hold == None` で計画と実行の決定的不一致（テスト 5 破綻）と `apply_move` 二重 HOLD を引き起こす**（第 2 部 7 参照）。また [L148](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L148) の「HOLD を使わない普通の手」は「W を使わない普通の手」の誤記。
      - 1 章は依然として**ロックアウト死しても `confirm`/`cancel`/`send`/`rise` が走ってから死亡判定する**仕様（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L192-L195), [L321-L335](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L321-L335)）を落としており、さらに [L28](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L28) で「21 段目**より上**」と誤記（正しくは `y >= 20`＝21 段目**以上**：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L554-L556)）。
      - 版 4 入力（[L174](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L174)）には `PieceNow`（[L141](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L141)）のうち「接地の時間」「最低の段（リセット回数回復条件）」「重力の残り」が抜けている。
      - テスト 1 は固定絶対時刻ダミーボット前提が抜けており、テスト 2 は偽境目 `b6(b4)` で必ず落ちる（第 2 部 9 参照）。
    - **修正案**: 早期 HOLD 仕様を見直し（第 2 部 7）、1 章のロックアウト記述と版 4 入力を補完し、テスト 1・2 の前提と `B` を修正する。

---

## 第 2 部：v2 に新しく見つかった穴（領域別）

1. **定理 1 と境目表 `b1`〜`b6`：偽境目 `b6(b4)`・欠落境目 `b6(b1) = o - 650` と将来 `b3 = o + 950`・後続手時刻の未固定**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L36-L56)（表 `b1`〜`b6` が完全で、隣り合う境目の開区間内で `T` を動かしても盤面・相殺・送り・せり上がり・穴乱数・死と勝敗は変わらない）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **反例（`b6(b1) = o - 650` の欠落）**：こちらが時刻 `T` でライン消去（`pending = 20` で `T + 650` のせり上がり死）、相手が時刻 `o = 2000` でライン消去しつつロックアウト死（`u = 2650`, `lock_out` は消去手でも発火：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L192-L197), [L555-L557](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L555-L557)）とする。v2 の表では `b1 = 2000`, `b2 = 2650`, `b4 = 1700`, `b6 = {2000, 1050, 179350}` であり **`o - 650 = 1350` が無い**。同一開区間 `(1050, 1700)` 内の `T_1 = 1300`（`1950 < 2000` で自滅→**負け**）と `T_2 = 1400`（`2050 > 2000` で相手ロックアウト→**勝ち**）で勝敗が逆転する（相手が生存しても `T_1` では相手の `o = 2000` 設置前に試合が終わるため最終盤面・手数が変わる）。
     - **偽境目 `b6(b4) = u - 1600`**：火力送信は `lock` 時の `t_next = T` に `confirm_at = T + 950` で入り（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L331-L333)）、`T + 650` には送信されない。`u - 1600` を跨いでも何も起きず、テスト 2（無駄のなさ）が原理的に通らない。
     - **将来 `b3`（`o_j + 950` と消去時 `o_j + 300`）の欠落**：相手が `o_j` で送ったお邪魔は `o_j + 950` で確定するため（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L332)）、`T` が `o_j + 950`（消去時は `o_j + 300`）を跨ぐとこちらのせり上がり量が変わる。
     - **等号点の漏れ**：`T = u`、`T + 650 = u`、`T + 650 = o` は同時死亡による引き分けや `i = 0` 先行 `rng` 消費（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L305-L335)）という第 3 の結果を持つ。また `b5` は `t_next >= cfg.time_cap_ms`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L303)）で `>=` 側が打ち切り。
     - **次ミノ以降の時刻シフト**：こちらの次ミノの絶対ロック時刻を固定しない限り、`T` を動かすと次ミノが `T + m_2` へずれて後続の境目を跨ぎ試合全体が変わる。また `V3_RULES`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L366-L370)）で定数は可変なので `650`/`950` は `line_clear_ms`/`garbage_grace_ms` で書く必要がある。
   - **修正案**: 添字つき全相手ロック `o_j` に対し、`b1 = o_j`（3 通り）、`b2 = u_j`（3 通り）、`b3 = 既存 c_k ∪ {o_j + grace}`（`c <= T`）、`b4 = u_j - grace`（`T <= u_j - grace`）、`b5 = time_cap_ms`（`T < cap`）、`b6 = {b1, b2, b3, b5} - lc`（`b4` を除外、各等号向き継承）とし、定理 1 の適用範囲を「次ミノロック前まで（または後続の全ロック絶対時刻も固定、かつ `reseed == None`）」と厳密化する。

2. **定理 2（実行できる置き方 `{L(p, τ)} ∪ {W(p)}` とその証明）の 4 重破綻**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L70-L88)（既知境目の直前・直後への `L(p, τ)` と出来事待ち `W(p)` で全置き方を網羅できる。未知境目は `L` か `W` で足り、区間内は `[a + m', b + D']` を両端 `a, b` で覆える）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **証明 1 の破綻（未来から逆算される未知境目 `u - 950`, `o - 650`, `u - 650` は `W` で扱えない）**：相手が未知時刻 `o` に置くとき、`u - 950` は相手ロックより **950 ms 前**、`u - 650` は **650 ms 前**に来る。その時刻には観測可能な出来事が一切起きないため、`W` で起きて反応することは因果律上不可能であり、未知の `o` の分布に対して途中の固定時刻 `τ`（例：`q_1` の `u_1 - 950` より後かつ `q_2` の `u_2 - 950` より前）を選ぶ手は `{L(既知境目)} ∪ {W}` に含まれない。さらに将来の `b3`（`o_j + 950`）も未知である。
     - **証明 2 の破綻（適応方策の反例・離散ギャップ・`D' = m'` ゼロ除算・乱数穴による `m', D'` 未確定）**：
       1. **閉ループ反例**：区間 `[a, b]` の中点 `T = (a + b)/2` で置くと、次ミノは単一の選択から適応可能窓 `[T + m', T + D']` を持ち「相手が速攻なら `(a + b)/2 + m'` で防御、相手が待つなら `(a + b)/2 + D'` まで粘る」の両立ができる。`T = a` は後者に届かず、`T = b` は前者に間に合わない。和集合 `[a + m', b + D']` を覆うだけでは開ループにしか成り立たず、適応方策では両端に支配されない。
       2. **非連続・`D' = m'`**：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L833-L882), [L965](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L965) が示す通り到達ロック時刻にはフレーム/リセット離散ギャップがあり、O ミノや壁際では `D' = m'`（`no longer route`）になるため、付録 A5 の「幅 `D' - m'` ごとに切る」（[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L202)）が 0 除算で破綻する。
       3. **`m', D'` が未知**：`me.pending > 0`（非消去）なら `T` で乱数穴がせり上がるまで次盤面が決まらず、さらに次ミノの ~80 合法手ごとに `m', D'` が異なる。
     - **「基本戦術（相手が来なければ `c - 1` で置き、来たら即起きる）」が表現不能**：`L(p, c - 1)` は盲目待ちで相手の大火力に起きられず、一方 `W(p)` は `c`（消去なら `c - 650`）まで起きないため `finish_from` 遅延（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L626-L637)）により常に `c` 以降にしか置けない。
     - **盲目 `L(p, D(p))` による `κ`・安全規則の回避と実装欠落**：`L` に `τ = D(p)` を入れて 0-ply ネット評価すると（[L71](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L71), [L124](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L124)）、`W` より常に劣るはずの盲目最長待ちが `+κ` も安全規則も受けずに選ばれうる。また「直後（`>= τ`）」の経路生成関数がコードに無く、既存の `lock_by` ですら最大 400 ms 手前にずれる（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L765)）ため手前の別区間へ落ちる危険がある。
   - **修正案**: 遅延 `L(p, τ)`（`τ > m(p)`）を廃止し、行動を「即置き `L_fast(p)`」と「締切つき条件待ち `W(p, deadline)`（相手事象で即起床し、何も起きなければ `lock_by` 逆算時刻に起きて `deadline` 以内にロック；`deadline ∈ {c - 1, u - 950, time_cap - 1, D(p)}`）」に統一する。定理 2 は厳密網羅ではなく「未知逆算境目・区間内部点を除いた設計上の行動集合」と位置づける。

3. **定理 3 と相手状態 (A)/(B)/(C)：同時手番・相手の `L(q, τ)`・`ω` の定義矛盾とベイズ更新欠落**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L92-L105)（`View` だけで (A)/(B)/(C) を判別でき、(A) で相手が待っていなければ `t_q = opp.ready_at + q の操作時間` で偶然なし。`t_q <= now` を除き、`ω` は `π` と同じ予測から出す）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **同時操作可能時の誤分類**：`core/src/game.rs:262-294`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L262-L294)）の `for i in 0..2` ループでは、開幕 `t = 0` や同時ロック/消去終了時に `i = 0` が呼ばれた時点で `opp.ready_at == now && opp.ready_at >= opp.last_lock` だが `i = 1` は**まだ手を決めていない**（`planned[1] == None`、出現窒息死の可能性すらある）。`View` からは自分が `i = 0` か `i = 1` かすら分からず (A) と誤認する。
     - **定理 2 自身の `L(q, τ)` と矛盾**：相手（自己対戦や現行 [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L888-L915) の `Max`/`BeforeGarbage`）が `L(q, τ)` を選ぶと、非 `W` なのに `t_q != opp.ready_at + q.time_ms` となる。そのため `t_q <= now` の一律除外は真の相手手 `q` を消し、誤って「確実に `W` 待ち中 (C)」と判定する。実時間（人間相手）でも操作速度が遅いだけで全 80 手が `t_q <= now` で消え常に (C) 扱いになる。
     - **`ω` の算出不能と循環**：[WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L101) は「`ω` は下の `π` と同じもの（`OppFc`）で相手の局面で `W` を選ぶ確率」とするが、`OppFc`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1353)）は `CcSearch` 単体で `W` もネットも持たない。逆に相手視点で自ボットの `W` 木を解こうとすれば、(1) 相手が決定した `opp.ready_at` 時点の自盤面（すでに過去）が必要、(2) 相手木がこちらの `ω` を要求し再帰爆発する、(3) コストが 4.6 に一切未計上。
     - **経過時間での `ω` ベイズ更新の欠落**：[L100-L101](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L100-L101), [L127](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L127) は全 `q` が消えるまで `ω` を固定し残存 `q` を正規化するため、95% の非待ち手が経過消滅しても残った 5% の遅い手に確率 `1 - ω_0` を丸ごと割り当てる。
     - **`ready_at < last_lock` の脆弱性**：`V3_RULES`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L409-L418)）で `input_ms = 0, soft_row_ms = 0` を設定すると `mv.time_ms == 0` となり消去中でも `ready_at == last_lock` になる。
   - **修正案**: `View` に `opp_rise_at: Option<u32>` と同時手番情報（相手が決定済みか）を追加する。`ω` は `OppFc` からではなく軽量モデル（または学習ネットの相手視点 0-ply 出力）で事前確率 `ω_0` を出し、残存非待ち質量 `S = Σ_{t_q > now} π_0(q)` に対し `ω_post = ω_0 / (ω_0 + (1 - ω_0) S)` とベイズ更新する。相手が `L(q, τ)` や速度差を持つ場合の時刻分布（`SURVMV` の `scale` 等）を明記する。

4. **出来事の節 `E`（4.2・4.4・4.5・5 章）：(B) の実行矛盾・(C) の本文未修正・無限 0 ms 起床ループ・多段 `W` と起床後 HOLD の実装不能**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L110-L120), [L140-L148](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L140-L148), [L162-L164](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L162-L164)（`E` の各事象から直後の `S'` へ遷移し、5 章の `on_wake` と一致する）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **状態 (B) の木と実行の矛盾・相手死の欠落**：[L112](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L112) は「相手の消去の終わり `u` で相手が手を決め、次の `q'` の出来事へ続く（2 段イベント）」と書く一方、[L118](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L118) と 5 章 [L162-L163](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L162-L163) は **`u` の時点で `on_wake` を起こす**（この時点で `q'` はまだ置かれていない）。返し手テーブルのキーが `u` なのか `(穴, q')` なのか矛盾しており、`u < c < t_{q'}` の割り込みも壊れる。さらに `u` での相手せり上がり死・乱数穴依存の出現窒息死が `E` から抜けている。
     - **状態 (C) の本文未修正と未定義箇所**：変更一覧 [L212](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L212) に反し、本文 [L116](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L116) は依然「**こちらの**次の出来事の直後に相手が置く」のままで、相手側確定 `c_opp` が抜けており、2 分岐への `ω` の配分比・相手が選ぶ `q` と `D_opp(q)`・相手側 `stall_routes` の計算がすべて未定義。
     - **`c <= now` による無限 0 ms 起床ループと `c - 650` 遅延破綻**：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L322) ではロック/せり上がり時にしか `confirm` が走らないため、`c` で起床して再び `W` を選ぶ（または `t_q == c` で起床して `W` を選ぶ）と `me.incoming` に `confirm_at <= now` のパケットが残り続け、次イベントが再び `now` になって無限ループする。また消去手 `p` の `c - 650` 起床は `c - 650 <= now` で過去になり、`c - 650 > now` でも `finish_from` 遅延（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L626-L637)）で `t_lock + 650 > c` となり必ず `c` を跨ぐ。
     - **同時刻イベントと `[t_w, t_lock]` 中の割り込み・`D(p)` 葉の未定義**：`t_q == D(p)`（同時ロック非相殺＋同時死引き分け）、`t_q == time_cap_ms`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L303) で時間切れ優先）、`finish_from` の操作中 `[t_w, t_lock]` に `time_cap_ms` や相手の次手 `q_2` が割り込むケース、さらに `D(p)` で強制ロックされた後の評価式（`p` はすでにロック済みで現ミノの `S'` が存在せず、相手が `D(p)` で即反撃できる）が未定義。`match_run` の `pause`/`reseed` と `on_wake` の相互作用（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L265-L281)）も仕様漏れ。
     - **2 段目 `W` と未使用時 HOLD の実装不能**：`ds-stall-algo/src/wake.rs`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L621-L688)）は途中状態 `PieceNow` から別設置 `p'` への最長粘り経路を作る機能も、待ち開始時に HOLD を使わなかった場合の起床後 `Action::HOLD`（[L623](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L623), [L655](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L655)）も持たず、BFS 状態（[L629](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L629)）に重力・ロック遅延・リセット残回数が無いため 10% 失敗（[L753](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L753)）が残る。
   - **修正案**: (B) は「`u` で必ず起床し `S'` は `u` 時点の盤面（相手死亡なら即勝ち、生存なら穴サンプル平均）」に統一する。`E` の確定起床は `confirm_at > now` のみ対象とし、同時刻優先順（`time_cap > simultaneous lock/rise`）と `D(p)` 評価式（相手反撃込みまたは 1 手先展開）を明記する。2 段目 `W` は現経路継続に限定するか `PieceNow` 始点の粘り生成を実装し、`finish_from` に重力/ロック遅延/リセット状態と未使用時 `Action::HOLD` を追加する。

5. **値とかたより補正 `κ`（4.3）：速度損・情報利得との交絡、負値化、非定数性、学習方策への適用漏れ**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L128-L131)（自火力 0・自未確定なし・相手全 `q` 火力 0・両者確定済み 0 の局面で `Q(W) - Q(L 最速)` の平均を測り、定数 `κ` として `Q(W) > Q(L の最善) + κ` のときだけ `W` を選ぶ）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **較正集合でも `W` に真の戦略価値があり、かつ 4.6 と自己矛盾**：
       1. [L158-L159](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L158-L159) 自身が「上限までに相手の次のミノが置かれない」条件が必要と認めているのに、[L129](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L129) にはその条件が無い。
       2. 条件を足しても、起床後に **`p` 以外の火力つき設置 `p'` へ切り替えられる**（`W(p)` の `p` が火力 0 でも `S'_q` は全到達手から選ぶ）、相手の手 `q` を見て対応できる（情報利得）、時間切れ引き分け狙い・相手自滅待ちも起きるため「待っても規則上の結果は変わらない」は偽。
       3. 特に `p` が 2 位・3 位候補のとき `Q(W(p)) - Q(L(p, 最速))` を測ると、起床後に 1 位候補 `p_1` へ乗り換える差 `s(p_1) - s(p) > 0` まで `κ` に混入する。
     - **過大評価バイアスと実速度損が交絡し、`κ` が負になりうる**：測定量 `E[Q(W) - Q(L_best)] = (max 過大評価バイアス > 0) + (情報・切替利得 >= 0) - (待機による真の速度損 > 0)` である。ネットが速度損を正しく `-0.05` と評価し `max` バイアスが `+0.04` なら **`κ = -0.01 < 0`** となり、補正するほど逆に不要な待ちを助長する。
     - **スカラー定数 `κ` の破綻**：`E[max_{i=1..M} (μ_i + ε_i)] - max μ_i` は到達候補数 `M = |S'_q|`（1〜20+）、上位候補間の差、局面の不確実性 `Var(ε)` に強く依存する。静かな 0 火力・0 お邪魔局面（`Var(ε)` 小）で測った `κ` は、激しい攻防局面（`Var(ε)` 大）のバイアスを大幅に過小評価する。
     - **記法・学習との不整合**：[L124](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L124) の `s'(S, a)` は未定義。6 章 [L170](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L170) の方策教師ソフトマックスに `κ` 減算と安全マスクを反映するか、また 2 段目 `S'` での `W` に `κ` を使うかも未定義。
   - **修正案**: 事後スカラー補正 `κ` をやめ、`L_fast(p)` 側も**同じ相手 1 手先分布 `π(q)` で展開した期待値** `Σ_k P(k) · V_after_lock(p, k)` と比較して 0-ply vs 2-ply 非対称自体を解消する（どうしても近似で済ませるなら、`W` 側の `V(S'_k)` を二重評価またはソフトマックス期待値にし、方策教師の計算規則も明記する）。

6. **安全の条件（4.3）：全枝最悪値 vs 0-ply 期待値の型不一致、盲目 `L` の素通り、実行時の空集合破綻**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L132-L134)（`E` の全子での返し手の `P(負け)` の最大を `W` の危険とし、`L 最善の P(負け) + δ` を超える `W` は選ばない。返し手も「危険が `δ` を超える手は選ばない」）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **最悪値と期待値の比較エラー**：`L 最善の P(負け)` は 0-ply ネットの**期待値** `E[P_lose(L)]` である一方、`W` の危険は全 ~80 合法手 `q`（極低確率・自滅的な奇手含む）と確定・上限・相手待ちの**全枝最悪値** `max_k P_lose(W | k)`。たとえば確率 5% の相手奇手 `q_rare` に対し `L` も `W` も `P_lose = 0.40`、残り 95% で `0.05` なら、`L` の 0-ply 出力は `0.0675`、`W` の危険は `0.40` となり、**全枝で `W` が `L` より安全でも `W` が棄却される**。
     - **盲目待ち `L(p, D(p))` による安全規則の完全バイパス**：安全チェックは `W` にしか課されていないため、相手の大火力に一切起きられない `L(p, D(p))` や `L(p, c - 1)` が安全チェック無しで選ばれうる。
     - **返し手規則の記述漏れと空集合クラッシュ**：[L134](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L134) は「危険が `δ` を超える手は選ばない」と書き `+ L 最善の P(負け)` が脱落している。また計画時に「安全フィルタ後に `argmax s`」なのか「`argmax s` 後に危険判定」なのか曖昧で、後者なら安全な別候補 `a_safe` があっても誤棄却する。さらに実行時 `on_wake` で予測外の `q` や不利な乱数穴を引き**全到達候補が閾値を超えたとき**の選択規則と、2 回目起床時の参照 `L 最善` が未定義。
   - **修正案**: 各枝 `k` ごとに同一条件で比較する `min_{a' ∈ S'_k} P_lose(a') <= P_lose(L_best | k) + δ`（または `L` 側も同一枝集合上の最悪値で算出）へ改め、安全フィルタ（`P_lose(a') <= 閾値`）を通した集合上で `argmax s` を取る（空集合なら計画時は `W` 棄却、実行時は `argmin P_lose` へフォールバック）。遅延 `L` を廃止して全待ちを安全規則の下に置く。

7. **HOLD 変更（4.5）：`me.hold == None` での計画・実行不一致（テスト 5 破綻）、二重 HOLD、`wake.rs` 引数破壊、情報漏洩**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L147-L148)（`W(p)` が HOLD を使うときは待ちの始めに HOLD・現ミノ・NEXT を入れ替えて相手にも見せる。通常手はロック時反映のまま）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **`me.hold == None` での計画と実行の決定的不一致（テスト 5 が原理的に失敗）**：`core/src/game.rs:180-185, 142-147`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L142-L147), [L180-L185](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L180-L185)）の通り、初回 HOLD（`hold == None`）は `advance_piece()` を呼んで **`me.bag` から新しい 5 番目の NEXT ミノを引き `seen` に追加する**。ところが計画時（根での `Q(W)` と返し手テーブル構築時）にボットは `PlayerState::bag` を読んではならない（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L151)：`"Bots must not read PlayerState::bag"`）。よって実行時 `on_wake` では新しい `queue[4]` と更新された `bag_left_kinds`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L100-L104)）が `encode_state` に入る一方、計画時の表構築にはそれが存在せず、表の返し手と実行時再計算が一致しない（**テスト 5 破綻**）。
     - **`apply_move` の二重 HOLD と `wake.rs` の参照破壊**：待ち開始時に `PlayerState` の `current`/`hold`/`queue` を入れ替えると、ロック時に [CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L180-L187) の `apply_move` が `mv.hold == true` で**再度 HOLD を実行して `debug_assert_eq!(st.current, mv.pl.piece)` でパニック（または状態破壊）**する。同時に `wake::state_at`/`finish_from`/`simulate`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L593-L643)）は**HOLD 前の元ミノ・元 HOLD** からの再生を前提とするため、`v.me.current`/`v.me.hold` をそのまま渡すと壊れる。
     - **`W` 選択の情報漏洩と `L`/`W` 非対称性**：通常手 `L` はロック時 HOLD なのに `W` だけ待ち開始時 HOLD にすると、`t = 0` や同時手番の `i = 0`→`i = 1` および状態 (B) で相手が `last_lock` 不変のまま `hold` 変化を見て **`W` 待ちを即座に見破れる**うえ、`W` だけ早期に 5 番目 NEXT の先読み情報と `reseed` 時の `seen.len()` 変更を得る不整合が生じる。また [L148](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L148) の「HOLD を使わない普通の手」は「W を使わない普通の手」の誤記。
   - **修正案**: `match_run` では `W(p)` でも HOLD 反映をロック時まで保留し、`WaitState` 内に `wait_used_hold` と元の `(orig_piece, orig_hold, orig_next)` を保持する（これにより `PlayerState::bag` 先読み矛盾・二重 HOLD・情報漏洩・テスト 5 破綻を一挙に防げる）。実機と同じ待ち開始時 HOLD をどうしても採るなら、`W`・`L` 両方で開始時 HOLD に統一し、`me.hold == None` の計画時は `queue[4]` 未確定のマスク／周辺化を設計に組み込む。

8. **計算の節（4.6）と `cands.rs` 再利用：完全一致まとめによるコスト爆発、`OppFc` 部分木不在、候補枯渇、枝刈りの誤り**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L150-L159)（根探索は再利用し `replay_line_waited` と `Tools` だけ作り直す。まとめるのはネット入力が全く同じ子だけ。`Tools` は `q` の部分木から作り下位は `q` の子の値で済ませる。重ければ「待っても変わらない局面」で枝刈り）。
   - **重大度**: `fatal`
   - **誤りの理由とコード根拠**:
     - **「完全一致のみまとめ」でまとめ数が 0 になり計算爆発**：`encode_state` は `side(opp)` で相手盤面全体（`plane(&opp.board)`：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1227)）を入力するため、異なる合法手 `q_1 != q_2` のネット入力が完全一致することは**一度もない**。安全規則（全 `E` 子必須）と相まって 3 `p` × (~80 `q` + 確定 + 上限 + 相手待ち) ≈ **250 回のネット推論**＋約 80 回の `ren_tools(me, opp)`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1262-L1281)）＋ `finish_from`＋ `replay_line_waited` が**待ちを選ぶ前**（実時間でも 5 章 [L165](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L165)）に必要になり、実時間の制限時間（数百 ms 内に相手 `t_q` が来る）を完全に超過する。
     - **下位 `q` に `OppFc` 部分木が存在しない**：`OppFc`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1353)）は 3 万ノードの探索木であり、下位の ~50〜60 手の `q` にはそもそも子ノード／深い部分木が存在しない（`s.candidates()` にすら載らない手がある）。そこから `Tools`（`fc_lines`, `fc_early`, `fc10_mean`, `fc10_top`, `opp_burst`：[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1273-L1276)）を「`q` の子の値」で作る手段が無い。欠損を 0 埋めすると、安全規則で全 `q` を見る際に下位 `q` の将来火力が 0 に見えて安全判定が歪む。
     - **`cands.rs` のバグと起床後候補の半減**：`replay_line_waited`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1045-L1079)）はせり上がりを末尾の `shift_up_solid(late)` へ一括後回しし `lock_out` も見ない。また `search_cands`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1098-L1115)）の `CAND_K = 8` は攻撃前の上位 8 手（`hold = true/false` 混在）であり、緊急相殺手が入らないうえ、起床後に `finish_from` が HOLD 状態を切り替えられないため 8 候補の約半分が即座に棄却され、返し手候補が極端に枯渇する。
     - **枝刈り条件の理論誤り＋実用上の死蔵**：[L157-L159](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L157-L159) は依然として「起床後に火力手 `p'` へ切替」「時間切れ引き分け」「相手自滅待ち」「情報利得」の反例があるため定理 1 から厳密とは言えず、しかも `D(p)` が 4〜10 秒なのに対し相手次ミノは ~0.3〜1 秒で置かれるため「上限までに相手の次のミノが置かれない」はほぼ一度も真にならず高速化に寄与しない。
   - **修正案**: 根候補に「HOLD あり／なし別の緊急相殺・高火力・掘り下げ多様性枠」を追加し、`replay_line_waited` に途中せり上がり・`lock_out` 判定を入れる。`E` の計算は「`π` 上位 `M` 手＋火力上位全手（安全対象）＋確定・上限」に絞り、下位 `q` の `Tools` は親木の残余予測から `q` の火力・経過時間を差し引く明示的フォールバックを定義する。実時間では軽量候補集合（または上位 `q` のみ）で即時に `W` 採否を決め、待ち実行中に残りの `q` を補完する二段階設計へ戻す。

9. **テスト（7 章 1〜9）と学習仕様（6 章）：テスト 1・2・3・5・7 が現設計のまま必ず失敗または検証不能**
   - **主張**: [WAIT-THEORY.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L176-L187)（テスト 1〜9 で設計の正しさを検証できる）、[L169-L175](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L169-L175)（版 4 入力と学習）。
   - **重大度**: `important`（テスト 2・3・5 は仕様矛盾により `fatal`）
   - **誤りの理由とコード根拠**:
     - **テスト 1（境目の網羅：[L177-L178](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L177-L178)）**：通常のボットや相対 `time_ms` 固定ボットで `match_run` を回すと、`View` の時刻差と次ミノ以降の絶対時刻シフトで必ず結果が変わり偽陽性で落ちる。`View` 非依存・後続絶対ロック時刻固定のダミーボットかつ `reseed == None` の前提が書かれていない。
     - **テスト 2（境目の無駄のなさ：[L179](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L179)）**：表に偽境目 `b6(b4) = u - 1600` があるため、これを跨いで結果が変わる例は数学的に存在せず、テスト 2 は永遠に通らない。
     - **テスト 3（何も変わらない：[L180](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L180)）**：段取り 2（[L190](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L190)）で 650 ms 分離と 700/800 ms 廃止を入れた直後にテスト 3 を走らせると、前述の 3 箇所（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1215), [L1343](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1343), [L1384](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1384), [L1426](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1426)）が待ち無しでも変化し**必ず落ちる**。
     - **テスト 5（表と再計算の一致：[L182](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L182)）**：`me.hold == None` の早期 HOLD（第 2 部 7）と状態 (B) の `u`/`q'` 不一致（第 2 部 4）により失敗する。
     - **テスト 7（安全：[L184](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L184)）**：相対規則（`L 最善 + δ`）では `L` も負ける局面で `W` が許されるため「最大火力で負ける `W` を選ばない」と矛盾する。また確定死・上限死・相手待ち枝のテストが抜けている。
     - **テスト 9（`κ`：[L186](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/WAIT-THEORY.md#L186)）とテスト欠落**：テスト 9 は決定性（同じ値が出るか）しか見ずバイアス除去の妥当性を検証していない。また状態 (B)（相手消去中）・同時刻事象（`t = 0`, `t_q == D(p)`, `t_q == c`）・連続 `W`（0 ms 無限ループ防止）・`used_hold == true`（`hold == None/Some`）での `wake.rs`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L736) では `!r.used_hold` しかテストされていない）のテストが欠落している。
     - **6 章の未定義**：`CandInfo`/`encode_cand`（[CODE.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-17-wait/CODE.md#L1294-L1310)）で `W` 候補の `after`/`lines`/`attack`/`rose`/`dies`/`time_ms` に何を入れるか、起床後節 `S'` の方策教師の作り方、および `PieceNow` の残り 3 フィールド（接地時間・最低段・重力残り）の扱いが未定義。
   - **修正案**: テスト 1 に固定絶対時刻ダミーボット前提を明記、テスト 2 から `b6(b4)` を削除、テスト 3 と 700/800 ms 修正を段取り上で分離、テスト 7 を「`L` 生存・`W` 敗北」かつ全枝種別（最大火力・確定・上限・相手待ち）へ修正し、(B)・同時刻・連続 `W`・`used_hold` 経路のテストを追加する。6 章に `W` 候補の `CandInfo` 表現と `S'` の方策教師定義を追記する。
