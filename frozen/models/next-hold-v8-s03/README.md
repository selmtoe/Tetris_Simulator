# next-hold-v8-s03（HOLD 欄用、配信の重ね絵に強い版）
- v7b と同じ手順（final-v3 から、merged-v7、8 エポック、--keep-last、空の HOLD あり）に `--sticker 0.3` を足した。
- 絵文字を貼った検証データ: 正しい 96.2%（v7b 87.3%）、誤り 1.2%（v7b 6.1%）。5qAc #25 P1 の HOLD 実画像は全部正しい。
- 本物のデータ（harvest 20,097 枚・空の HOLD 19,094 枚）: HOLD は v7b とほぼ同じ。NEXT の誤りがわずかに増えるので、使うのは HOLD 欄だけ（エンジンの `TR_QUEUE_HOLD_MODEL`）。
