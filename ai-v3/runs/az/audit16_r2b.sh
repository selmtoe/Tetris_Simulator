#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

source runs/long1/env.sh
unset V3_VNET V3_VNET_SCOPE V3_VNET_LAMBDA V3_VNET_EPS V3_VNET_MAX_DLOSS V3_VNET_POL_W V3_VNET_WAIT V3_VNET_PC
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000

OUT="data/mf_p2a_r2b_audit"
LOG="logs/mf_p2a_r2b_audit.log"
rm -rf "$OUT"
mkdir -p "$OUT" logs

echo "=== [G6-R2b audit] start $(date '+%F %T') ===" | tee "$LOG"
./run/modefork-a451c8936761.exe 80 16 2095000 "$OUT" \
  --me "own30#theta=runs/tune5/theta_snap_0850.json;ren=20" \
  --opp-weights "switch=25,openren=15,strong=25,atk=20,prod=15" \
  --policy-vnet "models/az/p2a/r1/v2a_stage2.az" \
  --policy-scope mode --policy-lambda 10.0 --policy-eps 0.15 --policy-max-dloss 0.0 \
  --policy-game-prob 0.75 --policy-rollout \
  --score emp --k 1 --horizon-ms 25000 --rollout-nodes 6000 \
  --rollout-pred-stride 4 --opp-pred-stride 4 --rollout-surv-min-h 0 --rollout-no-new-start \
  --normal-skip-n 6 --max-pc-per-game 0 --boundary-sample \
  --max-per-game 6 --start-rule-limit 2 --fire-rule-limit 2 --max-per-stack 2 \
  --early-start-prob 0.25 --normal-t-min 5000 --late-normal-min-t 30000 --normal-t-max 240000 \
  --stack-min-sp 5 --rand-stack-sp --shard-games 40 >> "$LOG" 2>&1
echo "=== [G6-R2b audit] modefork done rc=$? $(date '+%F %T') ===" | tee -a "$LOG"

# GPU offline eval of R1 Arm C on the new closed-loop DAgger audit set (~5s)
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data "$OUT" --all-records \
  --wdl-horizon-ms 25000 --lambda-val 10.0 --max-dloss 0.0 --device cuda \
  --out models/az/p2a/r1/eval_on_r2b_audit_l10_d0.00.json \
  > logs/eval_r1s2_on_r2b_audit_l10_d0.00.log 2>&1

# Opponent / clock / stack-depth cross-tab (~2s)
py -3.11 - "$OUT" <<'PY' | tee logs/audit16_r2b_crosstab.txt
import sys, numpy as np
from collections import defaultdict
sys.path.insert(0, "train")
import az_data

ds = az_data.open_dataset(sys.argv[1], valid_only=True)
N = len(ds)
b = ds.fetch_batch(np.arange(N, dtype=np.int64))
flags = ds.flags.astype(np.uint64)
tags = (flags >> 12) & 0x7
t_ms = ds.t_ms
state = b["state"]
cands = b["cands"]; cw = b["cand_wdl"]; owner = b["owner"]; chosen_row = b["chosen_row"]
opp_names = {1:"switch", 2:"prod", 3:"atk", 4:"openren", 5:"strong", 0:"unknown"}
mode_names = {0:"Normal", 1:"StartStack", 2:"Stack", 3:"Fire", 5:"Abort"}

per_opp = defaultdict(lambda: [0, 0])
cell = defaultdict(lambda: defaultdict(lambda: [0, 0.0, 0.0]))
sp_cell = defaultdict(lambda: defaultdict(lambda: [0, 0.0, 0.0]))

for i in range(N):
    tag = int(tags[i])
    grp = "ren" if tag in (1, 4) else "nonren"
    clk = "ge30" if t_ms[i] >= 30000 else "lt30"
    oname = opp_names.get(tag, str(tag))
    per_opp[oname][0] += 1
    per_opp[oname][1] += int(t_ms[i] >= 30000)
    sl = np.where(owner == i)[0]
    vm = cw[sl, 0] >= 0.0
    if not np.any(vm): continue
    rows = sl[vm]
    modes = np.argmax(cands[rows, :7], axis=1)
    kind = "normal_start" if (0 in modes and 1 in modes) else "stack_step"
    cr = int(chosen_row[i])
    rmode = int(np.argmax(cands[cr, :7])) if cr >= 0 else -1
    rname = mode_names.get(rmode, str(rmode))
    sp = int(round(float(state[i, 748]) * 20.0))
    spb = "sp>=12" if sp >= 12 else "sp<12"
    for r, m in zip(rows, modes):
        mname = mode_names.get(int(m), str(int(m)))
        for rk in ("all", rname):
            e = cell[(grp, clk, kind, rk)][mname]
            e[0] += 1; e[1] += float(cw[r, 0]); e[2] += float(cw[r, 2])
            if kind == "stack_step":
                se = sp_cell[(grp, spb, rk)][mname]
                se[0] += 1; se[1] += float(cw[r, 0]); se[2] += float(cw[r, 2])

print(f"TOTAL_RECORDS={N}")
print("PER_OPP:")
for k in ("switch", "openren", "strong", "atk", "prod", "unknown"):
    n, g = per_opp[k]
    print(f"  {k:<8} n={n:3d} ({(100*n/N if N else 0):5.1f}%)  ge30={g:3d} ({(100*g/n if n else 0):5.1f}%)")
print("CROSS_TAB (grp, clk, kind, rule):")
for key in sorted(cell):
    grp, clk, kind, rk = key
    if rk != "all" and not (kind == "stack_step" and rk == "Fire") and not (kind == "normal_start" and rk == "Normal"):
        continue
    parts = [f"{mn}:n={n},K={100*k/n:.1f}%,D={100*d/n:.1f}%" for mn, (n, k, d) in sorted(cell[key].items())]
    print(f"  {grp:<6} {clk:<4} {kind:<12} rule={rk:<6} | " + " ; ".join(parts))
print("STACK_DEPTH_TAB (grp, sp_bucket, rule):")
for key in sorted(sp_cell):
    grp, spb, rk = key
    if rk not in ("all", "Fire", "Stack"):
        continue
    parts = [f"{mn}:n={n},K={100*k/n:.1f}%,D={100*d/n:.1f}%" for mn, (n, k, d) in sorted(sp_cell[key].items())]
    print(f"  {grp:<6} {spb:<6} rule={rk:<5} | " + " ; ".join(parts))
ds.close()
PY
