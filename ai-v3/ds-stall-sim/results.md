# results

変更したファイル（`sim/app/` は `simulator/app/` へそのままマージできるコピー）:

- `sim/app/runtime-config.js`
- `sim/app/player-engine.js`
- `sim/app/settings.js`
- `sim/tests/stall-check.html`
- `sim/tests/stall-check.js`
- `sim/tests/stall-fixtures.json`（手書き10ケース。`t_hard_flat` は2 route なので全11 route）
- `sim/tests/stall-check-fixtures.js`（上記JSONと同じ内容の組み込みフォールバック）
- `results.md`

`index.html`、`virtual-controller.js`、`bootstrap.js`、`state-transport.js` は変更していません。

## 1. ロックダウン (Extended Placement Lock Down)

### 追加した設定
- `gameSettings.lockdownMode`: `'extended'` / `'infinite'`。新規既定値は `'infinite'`。
- `gameSettings.lockResets`: 既定 15。
- `runtime-config.js`: 上記2項目を `gameSettings` に追加（コメントで既定の扱いを明記）。
- `settings.js`:
  - `loadGameSettings()` で旧プロファイルを移行。保存済みに `lockdownMode` が無い場合は、保存された `lockDelay` が有限（0〜9999998）なら `'extended'`、既定の 9999999 なら `'infinite'`。`lockResets` の数値検証も追加。
  - 基本設定タブの「設置猶予時間」の直下に `lockdownMode` セレクト、「落下間隔時間」「設置猶予時間」の並びに `lockResets` 数値入力 (`lockdownMode` の直後) を追加。既存の `saveGameSettings()` でそのまま localStorage に保存される。
  - UI で `lockDelay` を有限⇔9999999 に変えたとき、モードが従来の自動既定のままなら連動して extended/infinite を切り替える（明示的に選んだモードは上書きしない）。
- 既定の考え方: 新規プロファイルは `lockDelay=9999999` なので `infinite` のまま＝従来と同一。有限の `lockDelay` を持つ旧プロファイルは自動で `extended`。

### エンジン側 (`player-engine.js`)
- 追加フィールド: `lockdownResets`、`lockdownLowestRow`、`route`、`routeStartMs`。
- 追加メソッド: `isExtendedLockdown()`, `getLockResetsLimit()`, `getPieceBottomRow()`, `beginPieceLockdownState()`, `notePieceReachedLowerRow()`, `registerSuccessfulMoveOrRotation()`, `registerPieceDescent()`。
- 新規ピース／HOLD 交換／強制 HOLD 復帰の全箇所（`spawnNewPiece()`, `hold()`, `update()` と `finishLockPiece()` の `'E'` 復帰）で extended のときロックタイマー・回数・最下段・重力タイマーを初期化。
- `rotate()` / `move()` / update の DAS・ARR（`arr===0` の複数セル移動は1セルごとに1回）で、extended の成功移動・回転をカウント。最下段が更新されたらカウンタを 0 に戻す。回転キックで上昇しても最下段が更新されなければ戻さない。
- ソフトドロップと重力落下は「移動」に数えない（最下段更新時のみカウンタをリセット）。extended では重力落下・ソフトドロップで `lastMoveWasRotation` をクリアし、`gravity_ms===0` の即落下でも同じ処理を行う。
- 接地時: extended で `lockdownResets >= lockResets` ならその場で即ロック。それ以外は `lockTimer += dt` で `lockDelay` 後にロック。route の各アクション直後にも同じ判定を行い、15回目の接地移動/回転で即ロックする。
- `infinite` は従来コード経路をそのまま残し、オリジナルとのフレーム単位差分テスト（4設定・各1600フレーム）で完全一致を確認。

## 2. Stall-route 実行者 (`player-engine.js`)

- Worker メッセージ: `type:'move'`（および旧互換メッセージ）で `route` 配列があれば `piece` が無くても受け付ける。
- `executeAiMove(move)`: `move.route` があれば従来の経路探索・テレポートをせず `startTimedRoute()` を呼んで即 return。既存の `path` / `piece` / `hold` 形式は従来どおり。
- `startTimedRoute(route, meta)`: `{at_ms, action}` を検証・時刻順ソート。ルートの基準時刻 `routeStartMs` は `pieceStartedAtMs`（＝ピース出現時刻）。HOLD を挟んでもルートの基準時刻はリセットしない（fixtures の絶対時刻と同じ）。
- `processRouteActions()`: 毎フレーム、`performance.now() - routeStartMs` が `at_ms` 以上になった最初のフレームで、まだ実行していないアクションを順に実行（`update()` の重力・接地・ロック処理より前）。
- アクション: `L` / `R` は `move(±1,0)`、`CW` / `CCW` は `rotate(±1)`、`SOFT1` は1段ソフトドロップ、`HOLD` は `hold()`、`HARD` は AI のとき worker に `commit` を送って `hardDrop()`。
- route 実行中も AI ピースは update の重力・ロックダウン処理を通る。ロック時は `lockPiece()` が route を消し、AI の `isAiThinking` を false にして次のピースへ進む。route が HOLD を要求した場合は通常の HOLD と同じく新しいピースのロック状態になる。

## 3. チェックページ

- 開き方: `sim/tests/stall-check.html` をブラウザでローカルに開く。
  - `stall-fixtures.json` を `fetch`（失敗時は XHR）で読む。Chrome の `file://` ではブロックされることがあるため、その場合は組み込みの手書き10ケース (`stall-check-fixtures.js`) で実行しつつ、画面上の「ローカルの fixture を選ぶ」から `stall-fixtures.json` を選べば実ファイルを実行できる。
  - `test` 用の `localStorage` 等は使わず、固定フレーム（fixture の `frame_ms`、既定 16.67 ms）で `performance.now` を固定クロックに差し替え、`player.update(frame_ms)` を回すだけ。`requestAnimationFrame`・描画・Worker は使わない。
- 画面: ケースごと（route 単位）に 期待配置 / 期待ロック時刻 / 実際の配置 / 実際のロック時刻 / OK・NG を表で表示。末尾に `PASS n / N`（N はケース数、全 route が OK のケースを合格）と route 数の内訳を表示。ロック時刻は fixture の `frame_ms` 以内（±1フレーム）で判定。
- 座標変換: `simToV3Placement(player)` に集約。v3core は x=ピース中心列・y=下からの行、シミュレータは盤面配列が上から・y は下向き。T/L/J/S/Z/O は x そのまま、y は `39 - simY`。I は回転中心の差があり、rot 0/1/2/3 で `x += [1,2,2,1]`、`y += [0,0,-1,-1]`（`../core/src/piece.rs` の cells と SRS キックから導出し、エンジンで検証済み）。
- スピンはエンジンの `checkForTSpin()` の結果を `none` / `mini` / `full` に変換。HOLD 使用は `holdActionUsed`。
- 手書きケース: ハードドロップ、ソフトドロップ落下＋ロック猶予、重力のみ、HOLD（空HOLDで次ピース、ローテートI含む）、T-spin double、15回目リセットでの即ロック、下段更新によるカウンタリセット、段差へのJハードドロップ、Tを粘ってからHOLD、`max_resets=0` の即ロック。

## 検証と既知の制限

- この環境ではブラウザを起動できなかったため、チェックページの JS を Node + DOM スタブ + 固定クロックで実行して検証: 手書きケースは `PASS 10 / 10`（11 route すべて OK）。設定移行と UI 生成も Node で確認。`infinite` はオリジナル `../../simulator/app/player-engine.js` とフレーム単位で完全一致。
- 実ファイル `stall-fixtures.json`（別ワーカー生成）はまだ無いため、未検証。置かれればチェックページが読む（`file://` の fetch 制限時はファイル選択）。手書きケースは形式確認用。
- チェックページの HOLD で空ホールドの場合は、fixture に次ピース欄が無いため配置の `placement.piece` を次ピースとして使う（`ds-stall-algo` の `simulate` の `hold_target_piece` と同じ約束）。
- route の到着が `at_ms` より遅れた場合（AI思考待ちなど）は、そのフレームで期限切れのアクションを順にまとめて実行する。経路の再スケジュールはしない。
- ロックダウンの「15回目で接地即ロック」「`max_resets=0` は接地時即ロック」「HOLD/新規ピースで重力タイマーも初期化」は `ds-stall-algo` の `simulate` に合わせた解釈。`infinite` には影響しない。
- fake clock 差し替えをブラウザが拒否した場合はチェックページ上部にエラーを表示する。
