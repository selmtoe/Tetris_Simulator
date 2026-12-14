# dodge1: rule-based cancel dodge (2026-12-14) — rejected

val A 400 seeds (7,000,000+), production env (re6, a1 0.4), V3_CANCEL_CSV counters.

| arm | W-L-D | REN-rel death | my landed/min | dwin vs off |
|---|---|---|---|---|
| off (production) | 237-27-136 | 1.0% | 30.99 | — |
| own-side d14g300 (`dodge=14;dodgegap=300`) | 228-37-135 | 1.0% | 31.18 (paired −0.21) | −2.4 (se 1.5) |
| own-side d16g1000 | 207-155-38 | 1.8% | 30.15 | −19.8 |
| opp-side od1g300 (`odren=1;odgap=300`) | 208-35-157 | 1.0% | 29.96 (paired −1.54) | −4.6 |
| opp-side od2g300 | 226-25-149 | 1.2% | 30.61 (paired −0.57) | −1.1 (se 1.4) |
| opp-side od1g1000 | 155-169-76 | 1.5% | 24.94 | −28.0 |

## Why it cannot work (identity)
Cancelling is 1 line for 1 line on both sides, so for every game

    my landed − opp landed = my attack − opp attack − (garbage still waiting at the end)

(off: 55391 − 50890 = 4501 = 187286 − 182187 − (759 − 161)). Dodging changes only *when* lines are
cancelled, not the net garbage difference. Every extra line of mine that lands is matched by an extra
line of the opponent's that lands on me (d14g300: me +0.9k, opp +5.5k landed). The only way to gain is
to make more attack yourself (or make the opponent make less); timing rules just make games more
volatile and cost tempo (non-clearing moves). Rejected; code stays (off by default, bit-identical).
