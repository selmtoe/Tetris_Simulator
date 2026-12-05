# PPT Lab 新着巡回（watch.py）

PPT Lab に登録済みの配信者の YouTube チャンネルを巡回し、新しい動画・配信アーカイブを見つけたら
「解析する？」と本人に聞き、「する」と答えたものを PPT Lab に登録して **名前確認（needs-names）の手前まで** 進める。
名前の確定・公開はしない（本人が PPT Lab でやる）。

## 流れ

1. **巡回**（`pollMinutes` ごと、既定 60 分）
   - 見るチャンネル: PPT Lab のデータベースにある動画のチャンネル（読み取り専用）＋ `extraChannels`
   - チャンネルの RSS（最新 15 本）と動画ページだけを見る。yt-dlp は使わないので取得制限に当たりにくい
   - 初めて見るチャンネルは、今ある動画を全部「見た」にする（過去分は聞かない）
   - 配信中・予約枠は終わるまで待つ。`minSeconds`（既定 10 分）より短い動画は聞かない
2. **質問**: `%LOCALAPPDATA%\PPTLab\watch\outbox\` に通知 JSON を置き、`notifyCommand` があれば実行する（標準入力に通知 JSON）
   - 答えが無ければ `askAgainHours`（12 時間）ごとに再送、`expireDays`（7 日）で打ち切り
3. **答え**: HTTP 窓口 `POST /answer` か `python watch.py answer <ID> yes|no`
4. **解析**: 「する」の動画を古い順に 1 本ずつ `POST /api/videos` で登録する。次のときは待つ:
   GPU-HOLD がある／PPT Lab が止まっている／PPT Lab が別の解析中。
   終わったら（needs-names）「解析が終わったよ。名前の確認待ち」を通知する（kind は `needs-names`）。失敗も通知する

## 起動

```
python tools\ppt-lab\watch\watch.py all     # 窓口＋巡回を常駐（ログオン時に起動する想定）
```

## HTTP 窓口（既定 127.0.0.1:8796）

認証: `Authorization: Bearer <token>`（`%LOCALAPPDATA%\PPTLab\watch\token.txt`。中身は人に見せない）

| | |
|---|---|
| `GET /health` | 生きているか（認証なし） |
| `GET /questions?status=asking` | 答え待ちの質問。`status=all` で全部 |
| `GET /outbox?since=<cursor>` | 通知の取り出し（取りに来る方式の橋渡し用）。各通知に `cursor` が付く |
| `POST /answer` | `{"id": "<YouTube ID>", "answer": "yes" or "no", "via": "muse"}` |

## 通知 JSON

```json
{"kind": "ask", "id": "aHzyrQjZV9A", "text": "【PPT Lab】… を解析する？ …",
 "url": "https://www.youtube.com/watch?v=…", "title": "…", "channel": "…",
 "createdAt": "2026-12-04 08:47:26", "answers": ["yes", "no"]}
```

`kind` は `ask`（質問）／`needs-names`（解析完了・名前確認待ち）／`done`（名前まで確定済み）／`failed`（失敗）の 4 種類。
解析が終わった動画は `needs-names` のまま見守り、PPT Lab で名前を確定（動画が ready）したときだけ状態を `done` にする。

## 設定

`tools\ppt-lab\watch\config.json`、または `%LOCALAPPDATA%\PPTLab\watch\config.json`（こちらが優先）。
項目と既定値は `watch.py` の `DEFAULT_CONFIG` を参照。MUSE との接続方法が決まったら `notifyCommand` を設定する。
