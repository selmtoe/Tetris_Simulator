#!/usr/bin/env python3
"""focus スイート: 版によって結果が変わる試合だけを抜き出した短い精度テスト。

802 試合（main56 + labhalf 18 本）を毎回回す代わりに、過去の全実行で
「置き方が変わった / attack-bad になった / 警告が出た / 途中で切れた」試合と、
一度も変わらない試合から無作為の見張り用 30 試合だけを解析する。

    py -3.11 tools/focus_suite.py scan                 # 過去の全実行を集計（キャッシュあり）
    py -3.11 tools/focus_suite.py build                # frozen/focus/ に focus.json と区間ファイルを作る
    py -3.11 tools/focus_suite.py stats                # 選んだ試合の内訳
    py -3.11 tools/focus_suite.py compare BASE OTHER   # labcmp.py 相当（focus の試合だけ）
    py -3.11 tools/focus_suite.py verify BASE OTHER    # 802 試合の比較と focus の比較が同じ答えか（過去の結果だけで）
    py -3.11 tools/focus_suite.py backtest             # 未来の実行を見ずに選んだら何を見落としたか（時系列）
    py -3.11 tools/regress.py run --suites focus --label L --skip-build --exe X --no-deploy

仕組み: エンジンは出力先に有効な segments.matches.json（動画と場面モデルの
サイズ・更新時刻が一致）があれば場面検出を飛ばし、その中の試合だけを解析する
（range_batch_main.cpp の scene_cache=hit）。focus は過去の実行の検出結果から
選んだ試合だけを残したファイルを置くので、時刻は元の動画のまま、場面検出の
時間（1 本 40～100 秒）も要らない。試合番号は 1..N に振り直されるので
focus-map.json で元の番号に戻す。
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import random
import sys
import time
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REGRESS = Path(os.environ["REGRESS_WORK"]) if os.environ.get("REGRESS_WORK") else ROOT / "scratch" / "regress"
CACHE = ROOT / "scratch" / "focus-cache"
FOCUS = ROOT / "frozen" / "focus"
SUITES = ROOT / "frozen" / "golden" / "suites.json"
SIDES = ("p1", "p2")
# 書き込み中の結果は読まない（最終更新から 15 分以内の batch-results.json は飛ばす）。
SKIP_PREFIX = ("focus-",)
FRESH_SECONDS = 15 * 60

sys.path.insert(0, str(ROOT / "tools" / "ppt-lab"))


def load_json(p: Path):
    return json.loads(Path(p).read_text(encoding="utf-8-sig"))


def suites_cfg():
    return load_json(SUITES)


def file_ticks(p: Path) -> int:
    """Windows FILETIME (100 ns since 1601) = std::filesystem::file_time_type on MSVC."""
    return os.stat(p).st_mtime_ns // 100 + 116444736000000000


# ---------------------------------------------------------------- reading runs
def seg_signature(seg_path: Path):
    if not seg_path.is_file():
        return None
    d = load_json(seg_path)
    rngs = [(m["analysis_range"]["start_frame_inclusive"], m["analysis_range"]["end_frame_exclusive"])
            for m in d.get("matches") or [] if m.get("analysis_range")]
    return hashlib.sha1(json.dumps(rngs).encode()).hexdigest()[:12], rngs


def moves_of(labels):
    import attack as A
    return {s: [tuple(r[7][:4]) for r in labels.get(s) or [] if isinstance(r, list) and len(r) > 7
                and r[3] in A.PLACED_ACTIONS and isinstance(r[7], list) and r[7] and r[7][0]] for s in SIDES}


def read_suite_dir(d: Path):
    """One suite output dir -> {orig_index: record}. Handles focus runs via focus-map.json."""
    from playerstats import attack_entry
    br = load_json(d / "batch-results.json")
    remap = {}
    if (d / "focus-map.json").is_file():
        remap = {int(k): int(v) for k, v in load_json(d / "focus-map.json")["map"].items()}
    out = {}
    for m in br.get("matches") or []:
        idx = int(m["index"])
        idx = remap.get(idx, idx)
        rec = {"t": float(m.get("elapsed_seconds") or 0), "status": m.get("status"),
               "warn": bool((m.get("quality_warning") or {}).get("suspicious"))}
        auto = m.get("autosave")
        if auto and Path(auto).is_file():
            labels = load_json(Path(auto))["labels"]
            mv = moves_of(labels)
            rec["mv"] = {s: hashlib.sha1(repr(mv[s]).encode()).hexdigest()[:12] for s in SIDES}
            rec["n"] = {s: len(mv[s]) for s in SIDES}
            fire = attack_entry(labels)
            rec["bad"] = bool(fire and fire["bad"][""])
        out[idx] = rec
    return out


def run_dirs():
    """Every finished run: (label, suite, dir)."""
    cfg = suites_cfg()
    for run in sorted(REGRESS.iterdir()):
        if not run.is_dir() or run.name.startswith(SKIP_PREFIX):
            continue
        for sd in sorted(run.iterdir()):
            br = sd / "batch-results.json"
            if sd.name in cfg["suites"] and br.is_file() and time.time() - br.stat().st_mtime > FRESH_SECONDS:
                yield run.name, sd.name, sd


def load_run(label_dir: str, suite: str, sd: Path):
    """Cached read of one suite dir."""
    br = sd / "batch-results.json"
    key = f"{br.stat().st_mtime_ns}"
    cp = CACHE / label_dir / f"{suite}.json"
    if cp.is_file():
        c = load_json(cp)
        if c.get("key") == key:
            return c
    sig = seg_signature(sd / "segments.matches.json")
    if (sd / "focus-map.json").is_file():
        sig = (load_json(sd / "focus-map.json")["segsig"], None)
    m = read_suite_dir(sd)
    c = {"key": key, "segsig": sig[0] if sig else None, "matches": {str(k): v for k, v in m.items()}}
    cp.parent.mkdir(parents=True, exist_ok=True)
    cp.write_text(json.dumps(c), encoding="utf-8")
    return c


def scan(verbose=True):
    """{suite: {label: cache}}"""
    out = defaultdict(dict)
    t0 = time.time()
    for label, suite, sd in run_dirs():
        try:
            out[suite][label] = load_run(label, suite, sd)
        except Exception as e:  # noqa: BLE001 - a broken old run must not stop the scan
            if verbose:
                print(f"skip {label}/{suite}: {e}", file=sys.stderr)
    if verbose:
        n = sum(len(v) for v in out.values())
        print(f"scanned {n} suite runs in {time.time() - t0:.0f}s", file=sys.stderr)
    return out


def resolve_label(label: str) -> Path:
    # labhalf-<label> (all 19 suites) wins over a main56-only run with the same label.
    for cand in (REGRESS / f"labhalf-{label}", REGRESS / label):
        if cand.is_dir():
            return cand
    raise SystemExit(f"run not found: {label}")


def load_label(label: str):
    """{(suite, orig_index): record} for one run (full or focus)."""
    run = resolve_label(label)
    cfg = suites_cfg()
    out = {}
    for sd in sorted(run.iterdir()):
        if sd.name in cfg["suites"] and (sd / "batch-results.json").is_file():
            c = load_run(run.name, sd.name, sd)
            for k, v in c["matches"].items():
                out[(sd.name, int(k))] = v
    return out


# ---------------------------------------------------------------- aggregate
def current_groups(data):
    """Per suite: the segment signature whose detections are still valid for the
    current video + scene model (newest run with that signature wins)."""
    cfg = suites_cfg()
    ref = {}
    for suite, runs in data.items():
        sys.path.insert(0, str(ROOT / "tools"))
        import regress  # noqa: E402
        files = regress.runtime_files(cfg, suite)
        video = regress.resolve(cfg["suites"][suite]["video"])
        best = None
        for label in runs:
            sd = REGRESS / label / suite
            seg = sd / "segments.matches.json"
            if not seg.is_file() or (sd / "focus-map.json").is_file():
                continue
            d = load_json(seg)
            sf, md = d.get("source_file") or {}, d.get("model") or {}
            ok = (sf.get("source_bytes") == video.stat().st_size and sf.get("source_mtime_ticks") == file_ticks(video)
                  and md.get("model_bytes") == files["scene"].stat().st_size
                  and md.get("model_mtime_ticks") == file_ticks(files["scene"])
                  and d.get("engine") == "cpp-nvdec-cuda-onnx-v5")
            if ok:
                mt = seg.stat().st_mtime
                if best is None or mt > best[0]:
                    best = (mt, label, runs[label]["segsig"])
        if best:
            ref[suite] = {"label": best[1], "segsig": best[2]}
    return ref


def aggregate(data, ref, before=None):
    """{(suite, idx): stats} over all runs that share the reference segments.
    chg = how many times the moves changed between chronologically consecutive
    runs (the best predictor of "will change again"). before: only runs whose
    results are older than this time (leave-future-out checks)."""
    cfg = suites_cfg()
    stats = {}
    for suite, r in ref.items():
        limit = cfg["suites"][suite].get("matches")
        runs = []
        for lb, c in data[suite].items():
            if c["segsig"] != r["segsig"]:
                continue
            mt = (REGRESS / lb / suite / "batch-results.json").stat().st_mtime
            if before is None or mt < before:
                runs.append((mt, lb, c))
        prev = {}
        for _mt, lb, c in sorted(runs, key=lambda x: x[0]):
            for k, v in c["matches"].items():
                idx = int(k)
                if limit and idx > limit:
                    continue
                s = stats.setdefault((suite, idx), {"runs": 0, "mv": {"p1": set(), "p2": set()}, "bad": 0,
                                                    "badruns": 0, "warn": 0, "cut": 0, "t": [], "chg": 0})
                s["runs"] += 1
                s["t"].append(v["t"])
                s["warn"] += v["warn"]
                s["cut"] += v["status"] != "complete"
                if "mv" in v:
                    h = (v["mv"]["p1"], v["mv"]["p2"])
                    for side in SIDES:
                        s["mv"][side].add(v["mv"][side])
                    if (suite, idx) in prev and prev[(suite, idx)] != h:
                        s["chg"] += 1
                    prev[(suite, idx)] = h
                    s["badruns"] += 1
                    s["bad"] += v["bad"]
    for s in stats.values():
        s["variants"] = max(len(s["mv"]["p1"]), len(s["mv"]["p2"]))
        s["changed"] = s["variants"] > 1
        s["t_med"] = sorted(s["t"])[len(s["t"]) // 2]
    return stats


def select(stats, keys, budget, sentinels, seed):
    """must (ever attack-bad / warning flipped / cut) + matches that changed most
    often per second of analysis, until `budget` match-seconds (sentinels
    included; budget 0 = every match that ever changed) + random never-changed sentinels."""
    why = {k: reasons(stats[k]) for k in keys}
    must = [k for k in keys if {"bad", "warn-flip", "cut"} & set(why[k])]
    quiet = [k for k in keys if not stats[k]["changed"] and k not in must]
    rng = random.Random(seed)
    sent = rng.sample(quiet, min(sentinels, len(quiet)))
    chosen = set(must) | set(sent)
    t = sum(stats[k]["t_med"] for k in chosen)
    vol = sorted((k for k in keys if stats[k]["changed"] and k not in chosen),
                 key=lambda k: (-stats[k]["chg"] / max(stats[k]["t_med"], 1.0), k))
    for k in vol:
        if budget and t + stats[k]["t_med"] > budget:
            continue
        chosen.add(k)
        t += stats[k]["t_med"]
    for k in sent:
        why[k] = why[k] + ["sentinel"]
    return sorted(chosen), why, t


def reasons(s):
    r = []
    if s["changed"]:
        r.append("moves")
    if s["bad"]:
        r.append("bad")
    if 0 < s["warn"] < s["runs"]:
        r.append("warn-flip")
    elif s["warn"]:
        r.append("warn")
    if s["cut"]:
        r.append("cut")
    return r


# ---------------------------------------------------------------- build
def focus_paths(name):
    return FOCUS / f"{name}.json", FOCUS / name


def cmd_build(args):
    data = scan()
    ref = current_groups(data)
    cfg = suites_cfg()
    want = ["main56", *cfg["groups"]["labhalf"]]
    missing = [s for s in want if s not in ref]
    if missing:
        raise SystemExit(f"no valid reference detections for: {missing}")
    stats = aggregate(data, ref)
    keys = sorted(k for k in stats if k[0] in want)
    chosen, why, est = select(stats, keys, args.budget, args.sentinels, args.seed)
    fjson, fdir = focus_paths(args.name)
    fdir.mkdir(parents=True, exist_ok=True)
    suites = {}
    for suite in want:
        idxs = [i for (s, i) in chosen if s == suite]
        if not idxs:
            continue
        src = REGRESS / ref[suite]["label"] / suite / "segments.matches.json"
        d = load_json(src)
        d["matches"] = [d["matches"][i - 1] for i in idxs]
        # The engine only checks that the key exists (sceneDetectionCacheValid);
        # the per-frame runs are ~200 KB per video and unused on a cache hit.
        d["classification_runs"]["items"] = []
        d["focus"] = {"from": str(src.relative_to(ROOT)).replace("\\", "/"), "indices": idxs}
        dst = fdir / f"{suite}.segments.json"
        dst.write_text(json.dumps(d, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
        suites[suite] = {"indices": idxs, "segsig": ref[suite]["segsig"], "from": ref[suite]["label"],
                         "segments": str(dst.relative_to(ROOT)).replace("\\", "/")}
    labels = sorted({lb for suite in want for lb, c in data[suite].items() if c["segsig"] == ref[suite]["segsig"]})
    total_t = sum(stats[k]["t_med"] for k in keys)
    doc = {
        "name": args.name, "builtAt": time.strftime("%Y-%m-%dT%H:%M:%S"), "seed": args.seed,
        "budgetMatchSeconds": args.budget, "sentinels": args.sentinels, "reference": args.reference,
        "fromRuns": labels, "totalMatches": len(keys), "focusMatches": len(chosen),
        "estimatedMatchSeconds": round(est), "fullMatchSeconds": round(total_t), "suites": suites,
        "matches": [{"suite": k[0], "index": k[1], "why": why[k], "variants": stats[k]["variants"],
                     "changes": stats[k]["chg"], "bad": stats[k]["bad"], "badRuns": stats[k]["badruns"],
                     "warn": stats[k]["warn"], "cut": stats[k]["cut"], "runs": stats[k]["runs"],
                     "t": round(stats[k]["t_med"], 1)} for k in chosen],
    }
    fjson.write_text(json.dumps(doc, ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"{args.name}: {len(chosen)}/{len(keys)} matches from {len(labels)} runs; match time ~{est:.0f}s of "
          f"{total_t:.0f}s (2 workers ~{est / 2:.0f}s) -> {fjson.relative_to(ROOT)}")
    return 0


def cmd_stats(args):
    doc = load_json(focus_paths(args.name)[0])
    cnt = defaultdict(int)
    for m in doc["matches"]:
        for w in m["why"]:
            cnt[w] += 1
    print(f"{doc['focusMatches']}/{doc['totalMatches']} matches from {len(doc['fromRuns'])} runs; why: {dict(cnt)}")
    for s, v in doc["suites"].items():
        print(f"  {s:20s} {len(v['indices']):3d}  ref={v['from']}")
    return 0


# ---------------------------------------------------------------- compare
def focus_keys(name="focus"):
    doc = load_json(focus_paths(name)[0])
    return {(m["suite"], m["index"]) for m in doc["matches"]}


def diff(base, other, keys=None):
    common = [k for k in base if k in other and (keys is None or k in keys)]
    res = {"matches": len(common), "t": sum(other[k]["t"] for k in common),
           "tb": sum(base[k]["t"] for k in common), "sides": 0, "same": 0, "changed": [],
           "bad": sorted(k for k in common if other[k].get("bad")),
           "new": sorted(k for k in common if other[k].get("bad") and not base[k].get("bad")),
           "fixed": sorted(k for k in common if base[k].get("bad") and not other[k].get("bad")),
           "warn": sum(1 for k in common if other[k]["warn"]),
           "warn_new": sorted(k for k in common if other[k]["warn"] and not base[k]["warn"]),
           "warn_gone": sorted(k for k in common if base[k]["warn"] and not other[k]["warn"]),
           "notok": sorted(k for k in common if other[k]["status"] != "complete")}
    for k in sorted(common):
        a, b = base[k].get("mv"), other[k].get("mv")
        if a and b:
            ch = False
            for s in SIDES:
                res["sides"] += 1
                res["same"] += a[s] == b[s]
                ch |= a[s] != b[s]
            if ch:
                res["changed"].append(k)
    return res


def print_diff(name, r, limit=40):
    tb = r["tb"] or 1
    print(f"{name}: matches {r['matches']} time {r['t']:.0f}s (base {r['tb']:.0f}s, {100 * (r['t'] / tb - 1):+.1f}%) "
          f"same sides {r['same']}/{r['sides']} changed matches {len(r['changed'])} attack-bad {len(r['bad'])} "
          f"(fixed {len(r['fixed'])}, new {len(r['new'])}) warn {r['warn']} (+{len(r['warn_new'])} -{len(r['warn_gone'])}) "
          f"not-complete {len(r['notok'])}")
    for f in ("new", "fixed", "warn_new", "warn_gone", "notok", "changed"):
        if r[f]:
            print(f"   {f:9s}: {[f'{s}#{i}' for s, i in r[f][:limit]]}{' ...' if len(r[f]) > limit else ''}")


def cmd_compare(args):
    keys = focus_keys(args.name)
    base = load_label(args.base)
    for o in args.other:
        print_diff(o, diff(base, load_label(o), keys))
    return 0


def cmd_verify(args):
    """Answer the question 'did focus see the same thing as 802?' from saved results only."""
    keys = focus_keys(args.name)
    base = load_label(args.base)
    fails = 0
    for o in args.other:
        other = load_label(o)
        full, foc = diff(base, other), diff(base, other, keys)
        print(f"== {args.base} -> {o}")
        print_diff("  802  ", full, limit=10)
        print_diff("  focus", foc, limit=10)
        for f in ("new", "fixed", "warn_new", "warn_gone", "notok", "changed"):
            miss = [k for k in full[f] if k not in keys]
            if miss:
                fails += f in ("new", "fixed")
                more = " ..." if len(miss) > 12 else ""
                print(f"   MISSED {f} {len(miss)}/{len(full[f])}: {[f'{s}#{i}' for s, i in miss[:12]]}{more}")
        print(f"  time: 802 {full['t']:.0f}s match-time, focus {foc['t']:.0f}s ({100 * foc['t'] / max(full['t'], 1):.0f}%)")
    return 1 if fails else 0


def cmd_backtest(args):
    """Honest check: for every full 802 run R (in time order), choose the focus
    matches from the runs older than R only, then ask how many of the matches
    that changed between R's predecessor and R the focus set would have seen."""
    data = scan(False)
    ref = current_groups(data)
    cfg = suites_cfg()
    want = ["main56", *cfg["groups"]["labhalf"]]
    full = []
    for lb in {lb for s in want for lb in data[s]}:
        if all(lb in data[s] and data[s][lb]["segsig"] == ref[s]["segsig"] for s in want):
            mts = [(REGRESS / lb / s / "batch-results.json").stat().st_mtime for s in want]
            full.append((min(mts), max(mts), lb))
    full.sort(key=lambda x: x[1])
    tot = defaultdict(int)
    for i in range(args.skip, len(full)):
        start, _end, lb = full[i]
        prev = full[i - 1][2]
        stats = aggregate(data, ref, before=start)
        keys = sorted(k for k in stats if k[0] in want)
        chosen, _why, est = select(stats, keys, args.budget, args.sentinels, args.seed)
        chosen = set(chosen)
        r = diff(load_label(prev), load_label(lb))
        line = [f"{lb} vs {prev}: focus {len(chosen)} ({est:.0f}s)"]
        for f in ("changed", "new", "fixed", "warn_new", "warn_gone"):
            hit = [k for k in r[f] if k in chosen]
            tot[f] += len(r[f])
            tot[f + "_hit"] += len(hit)
            line.append(f"{f} {len(hit)}/{len(r[f])}")
            if f in ("new", "fixed"):
                miss = [f"{s}#{n}" for s, n in r[f] if (s, n) not in chosen]
                if miss:
                    line.append(f"(missed {miss})")
        print("  ".join(line))
    print("total: " + "  ".join(f"{f} {tot[f + '_hit']}/{tot[f]}"
                                 for f in ("changed", "new", "fixed", "warn_new", "warn_gone")))
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("scan")
    b = sub.add_parser("build")
    b.add_argument("--name", default="focus", help="frozen/focus/<name>.json (regress.py --suites <name>)")
    b.add_argument("--budget", type=float, default=1600,
                   help="match-seconds to spend (sum of per-match elapsed, sentinels included); 0 = every changed match")
    b.add_argument("--sentinels", type=int, default=30)
    b.add_argument("--seed", type=int, default=20261205)
    b.add_argument("--reference", default="v92i-hm9", help="default baseline for regress.py --suites focus")
    st = sub.add_parser("stats")
    st.add_argument("--name", default="focus")
    for name in ("compare", "verify"):
        c = sub.add_parser(name)
        c.add_argument("--name", default="focus")
        c.add_argument("base")
        c.add_argument("other", nargs="+")
    bt = sub.add_parser("backtest")
    bt.add_argument("--budget", type=float, default=1600)
    bt.add_argument("--sentinels", type=int, default=30)
    bt.add_argument("--seed", type=int, default=20261205)
    bt.add_argument("--skip", type=int, default=6, help="first N full runs only train the selection")
    args = ap.parse_args(argv)
    if args.cmd == "scan":
        data = scan()
        ref = current_groups(data)
        for s, r in sorted(ref.items()):
            same = sum(1 for c in data[s].values() if c["segsig"] == r["segsig"])
            print(f"{s:20s} ref={r['label']:32s} runs with same detections {same}/{len(data[s])}")
        return 0
    return {"build": cmd_build, "stats": cmd_stats, "compare": cmd_compare, "verify": cmd_verify,
            "backtest": cmd_backtest}[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())
