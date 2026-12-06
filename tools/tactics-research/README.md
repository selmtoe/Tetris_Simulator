# 戦術論の検証（PPT Lab の手ごとのデータ）

結果のまとめ: `docs/TACTICS-RESEARCH-2026-12-07.md`。データと出力は `scratch/research/`（git に入れない）。
ここのスクリプトは `scratch/research/` にコピーして実行する（`common.py` が自分の場所の `moves/` を読むため）。

1. `build_moves.py [workers]` — PPT Lab（127.0.0.1:8790）の全試合 → `moves/<video>__<index>.json.gz`（読むだけ）
2. `analyze.py` → `acc.json`、`summarize.py` → `results.md`（H1-H7・消し方ごとの時間）
3. `h4b.py`（穴の列が変わる確率）、`h78.py`（REN 開始時の相手・中開けの強さ）、`h2b.py`（凝視の交絡チェック）
4. `winfeat.py` → `wintrain.py`（勝敗予想、動画単位の 5 分割）
5. `valuefeat.py` → `valuetrain.py`（その後 20 手の火力と負ける確率の CNN）
