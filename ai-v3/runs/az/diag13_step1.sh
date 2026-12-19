cd "$(dirname "$0")/../.."

# 1a) Check 11 推論設定 (lambda=3.0, max_dloss=0.04) で未見 R2 監査データを層別評価
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r2_audit --all-records \
  --wdl-horizon-ms 25000 --lambda-val 3.0 --max-dloss 0.04 --device cuda \
  --out models/az/p2a/r1/eval_on_r2audit_l3_d0.04.json > logs/eval_r1s2_on_r2audit_l3_d0.04.log 2>&1

# 1b) 敗戦重視設定 (lambda=10.0, max_dloss=0.0) で未見 R2 監査データを層別評価
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r2_audit --all-records \
  --wdl-horizon-ms 25000 --lambda-val 10.0 --max-dloss 0.0 --device cuda \
  --out models/az/p2a/r1/eval_on_r2audit_l10_d0.00.json > logs/eval_r1s2_on_r2audit_l10_d0.00.log 2>&1

# 1c) 敗戦重視設定 (lambda=10.0, max_dloss=0.0) で R1 検証分割を評価（Step 2 Arm C/D の eps 決定用）
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r1 --val-mod 10 \
  --wdl-horizon-ms 25000 --lambda-val 10.0 --max-dloss 0.0 --device cuda \
  --out models/az/p2a/r1/eval_stage2_l10_d0.00.json > logs/p2a_r1_eval_stage2_l10_d0.00.log 2>&1

# 1d) data/mf_p2a_r2_audit の (opp_group x clock x kind) クロス集計（nonren stack_step die=0% の原因確認）
py -3.11 - <<'PY'
import sys, numpy as np
sys.path.insert(0, "train")
import az_data
ds = az_data.open_dataset("data/mf_p2a_r2_audit", valid_only=True)
N = len(ds)
b = ds.fetch_batch(np.arange(N, dtype=np.int64))
flags = ds.flags.astype(np.uint64)
tags = (flags >> 12) & 0x7
t_ms = ds.t_ms
cands = b["cands"]; cw = b["cand_wdl"]; owner = b["owner"]; chosen_row = b["chosen_row"]
opp_names = {1:"switch", 2:"prod", 3:"atk", 4:"openren", 0:"unknown"}
mode_names = {0:"Normal", 1:"StartStack", 2:"Stack", 3:"Fire", 5:"Abort"}
from collections import defaultdict
per_opp = defaultdict(lambda: [0, 0])  # [n, ge30]
cell = defaultdict(lambda: defaultdict(lambda: [0, 0.0, 0.0]))  # (grp,clk,kind,rule) -> mode -> [n, k, d]
for i in range(N):
    tag = int(tags[i]); grp = "ren" if tag in (1, 4) else "nonren"
    clk = "ge30" if t_ms[i] >= 30000 else "lt30"
    per_opp[opp_names.get(tag, str(tag))][0] += 1
    per_opp[opp_names.get(tag, str(tag))][1] += int(t_ms[i] >= 30000)
    sl = np.where(owner == i)[0]
    vm = cw[sl, 0] >= 0.0
    if not np.any(vm): continue
    rows = sl[vm]
    modes = np.argmax(cands[rows, :7], axis=1)
    kind = "normal_start" if (0 in modes and 1 in modes) else "stack_step"
    cr = int(chosen_row[i])
    rmode = int(np.argmax(cands[cr, :7])) if cr >= 0 else -1
    rname = mode_names.get(rmode, str(rmode))
    for r, m in zip(rows, modes):
        mname = mode_names.get(int(m), str(int(m)))
        for rk in ("all", rname):
            e = cell[(grp, clk, kind, rk)][mname]
            e[0] += 1; e[1] += float(cw[r, 0]); e[2] += float(cw[r, 2])
print("PER_OPP:")
for k in ("switch", "openren", "prod", "atk"):
    n, g = per_opp[k]
    print(f"  {k:<8} n={n:3d} ge30={g:3d} ({(100*g/n if n else 0):.1f}%)")
print("CROSS_TAB (grp, clk, kind, rule):")
for key in sorted(cell):
    grp, clk, kind, rk = key
    if rk != "all" and not (kind == "stack_step" and rk == "Fire") and not (kind == "normal_start" and rk == "Normal"):
        continue
    parts = []
    for mn, (n, k, d) in sorted(cell[key].items()):
        parts.append(f"{mn}:n={n},K={100*k/n:.1f}%,D={100*d/n:.1f}%")
    print(f"  {grp:<6} {clk:<4} {kind:<12} rule={rk:<6} | " + " ; ".join(parts))
ds.close()
PY
