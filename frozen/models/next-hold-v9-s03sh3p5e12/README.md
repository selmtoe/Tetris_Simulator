# next-hold-v9-s03sh3p5e12 (HOLD-slot reader, TR_QUEUE_HOLD_MODEL)
Fine-tuned from scratch/next360/final-v3 on merged-v7: --sticker 0.3 --shift 0.3 --shift-px 5 --epochs 12 --hold-boost 3 --empty-kind empty_hold --empty-weight 1.0, calibrated T1.0 bias 4.2.
Fixes zFXx #13 P2 HOLD under screen shake (L read as O) and keeps 5qAc #25 (emoji) fixed.
Eval: val ok 0.9972 / sticker ok 0.9595 / 5qAc 1.000; harvest P1 HOLD 99.0% (wrong 0.5%), P2 HOLD 99.7%; empty-hold 99.9% / 99.6%.
