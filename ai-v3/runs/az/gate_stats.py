#!/usr/bin/env python3
"""Paired-seed statistical gate for `runs/az/gate.sh` (Python 3 standard library only).

Input: two abortfork `games.csv` files (baseline and candidate) played on the EXACT SAME seeds/sides.
Rows are paired strictly by `(seed, side)`; any unpaired or duplicate row is an error (exit code 2).

abortfork games.csv columns (0-based):
  0 seed, 1 side, 2 result (+1 win / 0 draw / -1 loss), 3 sent_diff, 4 mode_end (2 = during REN),
  5 starts (REN starts), 6 aborts, 7 max_ren, 8 time_ms, 9 div, 10 last_ren_end_ms,
  11 last_ren_len, 12 vetoes

Usage:
  python runs/az/gate_stats.py <base_games.csv> <cand_games.csv>
         [--max-draw-delta 0.08] [--min-ren-ratio 0.50] [--json <stats.json>]
Exit code: 0 on PASS_*, 1 on FAIL, 2 on malformed/unpaired input.
"""
import argparse
import json
import math
import sys

COLS = ["seed", "side", "result", "sent_diff", "mode_end", "starts", "aborts", "max_ren",
        "time_ms", "div", "last_ren_end_ms", "last_ren_len", "vetoes"]
COL = {name: i for i, name in enumerate(COLS)}
Z95 = 1.959963984540054


class GateInputError(ValueError):
    pass


def load_games(path):
    """Read an abortfork games.csv file into a list of dicts. Header/blank/comment lines are skipped."""
    rows = []
    with open(path, "r", newline="") as f:
        for lineno, line in enumerate(f, 1):
            s = line.strip()
            if not s or s.startswith("#"):
                continue
            parts = [p.strip() for p in s.split(",")]
            if parts[0].lower() in ("seed", "seed0"):
                continue
            if len(parts) < len(COLS):
                raise GateInputError(f"{path}:{lineno}: expected {len(COLS)} columns, got {len(parts)}")
            try:
                vals = [int(p) for p in parts[:len(COLS)]]
            except ValueError as e:
                raise GateInputError(f"{path}:{lineno}: non-integer field ({e}): {s}") from e
            row = dict(zip(COLS, vals))
            rows.append(row)
    return rows


def pair_rows(base_rows, cand_rows):
    """Pair rows strictly by (seed, side). Raise GateInputError on duplicates/unpaired rows or N < 1."""
    def index(rows, label):
        d = {}
        for r in rows:
            k = (r["seed"], r["side"])
            if k in d:
                raise GateInputError(f"{label}: duplicate row for (seed={k[0]}, side={k[1]})")
            d[k] = r
        return d
    b = index(base_rows, "baseline")
    c = index(cand_rows, "candidate")
    if not b and not c:
        raise GateInputError("no rows in either games.csv")
    only_b = sorted(set(b) - set(c))
    only_c = sorted(set(c) - set(b))
    if only_b or only_c:
        msg = []
        if only_b:
            msg.append(f"{len(only_b)} baseline-only rows (e.g. seed={only_b[0][0]}, side={only_b[0][1]})")
        if only_c:
            msg.append(f"{len(only_c)} candidate-only rows (e.g. seed={only_c[0][0]}, side={only_c[0][1]})")
        raise GateInputError("unpaired rows: " + "; ".join(msg))
    keys = sorted(b.keys())
    if len(keys) < 1:
        raise GateInputError("fewer than 1 paired game")
    return [(b[k], c[k]) for k in keys]


def is_ren_loss(r):
    """REN-related loss: ended during REN (mode_end == 2) or within 20 s after the last REN ended."""
    if r["result"] >= 0:
        return False
    if r["mode_end"] == 2:
        return True
    return r["last_ren_end_ms"] > 0 and (r["time_ms"] - r["last_ren_end_ms"]) <= 20000


def _lower_tail_exact(n, k):
    """P(Bin(n, 0.5) <= k), exact integer sum (small/medium n)."""
    if k < 0:
        return 0.0
    if k >= n:
        return 1.0
    total = 0
    for i in range(0, k + 1):
        total += math.comb(n, i)
    return total / float(1 << n)


def _lower_tail_log(n, k):
    """P(Bin(n, 0.5) <= k) in log-space (stable for large n)."""
    if k < 0:
        return 0.0
    if k >= n:
        return 1.0
    # Sum the smaller side for numerical efficiency; k <= n/2 normally for our calls.
    if k > n - k:
        return 1.0 - _lower_tail_log(n, k + 1)
    log2 = math.log(2.0)
    logp = -n * log2  # i = 0
    terms = [logp]
    for i in range(1, k + 1):
        logp += math.log(n - i + 1) - math.log(i)
        terms.append(logp)
    m = max(terms)
    s = sum(math.exp(t - m) for t in terms)
    p = math.exp(m + math.log(s))
    return min(1.0, max(0.0, p))


def binom_lower_tail(n, k):
    if n <= 0:
        return 1.0 if k >= 0 else 0.0
    if n <= 500:
        return _lower_tail_exact(n, k)
    return _lower_tail_log(n, k)


def binom_ge(n, b):
    """P(Bin(n, 0.5) >= b)."""
    if n <= 0:
        return 1.0 if b <= 0 else 0.0
    if b <= 0:
        return 1.0
    if b > n:
        return 0.0
    if b == n:
        return 2.0 ** (-n) if n <= 500 else math.exp(-n * math.log(2.0))
    if b <= n - b:
        return 1.0 - binom_lower_tail(n, b - 1)
    return binom_lower_tail(n, n - b)


def mcnemar_exact(b, c):
    """Exact two-sided McNemar p-value and one-sided improvement p-value for discordant (b, c).

    Two-sided: min(1, 2 * sum_{k=0}^{min(b,c)} C(b+c, k) * 0.5^(b+c)).
    One-sided improvement (fewer losses / more wins when b > c): P(Bin(b+c, 0.5) >= b).
    """
    n = b + c
    if n == 0:
        return {"b": 0, "c": 0, "n": 0, "p_two_sided": 1.0, "p_one_sided_improvement": 1.0}
    tail = binom_lower_tail(n, min(b, c))
    p_two = min(1.0, 2.0 * tail)
    p_one = binom_ge(n, b)
    return {"b": int(b), "c": int(c), "n": int(n), "p_two_sided": float(p_two),
            "p_one_sided_improvement": float(p_one)}


def wilson_ci(k, n, z=Z95):
    """Wilson score 95% CI for a proportion."""
    if n <= 0:
        return [0.0, 1.0]
    p = k / n
    den = 1.0 + z * z / n
    center = (p + z * z / (2.0 * n)) / den
    half = z * math.sqrt(max(0.0, p * (1.0 - p) / n + z * z / (4.0 * n * n))) / den
    return [max(0.0, center - half), min(1.0, center + half)]


def paired_wald_ci(b, c, n, z=Z95):
    """Paired Wald 95% CI for delta = (c - b) / N (candidate loss rate minus baseline loss rate)."""
    if n <= 0:
        return {"delta": 0.0, "se": 0.0, "lo": 0.0, "hi": 0.0}
    d = (c - b) / float(n)
    # Var(Y - X) / N = ((b + c) / N - d^2) / N
    var_mean = max(0.0, (b + c) / float(n) - d * d) / float(n)
    se = math.sqrt(var_mean)
    return {"delta": d, "se": se, "lo": max(-1.0, d - z * se), "hi": min(1.0, d + z * se)}


def _arm_stats(rows):
    n = len(rows)
    w = sum(1 for r in rows if r["result"] == 1)
    d = sum(1 for r in rows if r["result"] == 0)
    l = sum(1 for r in rows if r["result"] == -1)
    ren_l = sum(1 for r in rows if is_ren_loss(r))
    starts = sum(r["starts"] for r in rows)
    avg_t = sum(r["time_ms"] for r in rows) / float(n) if n else 0.0
    return {
        "games": n, "W": w, "D": d, "L": l,
        "win_rate": w / float(n), "draw_rate": d / float(n), "loss_rate": l / float(n),
        "ren_losses": ren_l, "ren_starts_total": starts, "ren_starts_per_game": starts / float(n),
        "avg_time_ms": avg_t,
        "loss_wilson95": wilson_ci(l, n),
        "win_wilson95": wilson_ci(w, n),
    }


def _contingency(pairs, predicate):
    both_ok = both_event = b = c = 0
    for base, cand in pairs:
        eb, ec = bool(predicate(base)), bool(predicate(cand))
        if eb and ec:
            both_event += 1
        elif eb and not ec:
            b += 1          # base event, candidate not = saved event (for losses: saved loss)
        elif (not eb) and ec:
            c += 1          # base not, candidate event = added event (for losses: added loss)
        else:
            both_ok += 1
    st = mcnemar_exact(b, c)
    st.update({"both_ok": both_ok, "both_event": both_event})
    return st


def sample_size_note(b, c, n_pairs, verdict):
    if verdict == "PASS_STRONG":
        return ""
    if b <= c:
        return ("no discordant net improvement in losses (b<=c); more paired games alone cannot make this "
                "PASS_STRONG unless losses fall below baseline")
    z_cur = (b - c) / math.sqrt(float(b + c))
    if z_cur <= 0:
        return ""
    z_need = 1.6448536269514722  # one-sided 0.05
    n_need = int(math.ceil(n_pairs * (z_need / z_cur) ** 2))
    n_need = max(n_need, n_pairs + 1)
    d_need = int(math.ceil((b + c) * (z_need / z_cur) ** 2))
    return (f"current b+c={b + c} discordant pairs gives one-sided p={mcnemar_exact(b, c)['p_one_sided_improvement']:.4f}; "
            f"about {n_need} paired games (~{d_need} discordant pairs) would be needed for p<0.05 at the same effect size")


def evaluate(pairs, max_draw_delta=0.08, min_ren_ratio=0.50):
    base_rows = [p[0] for p in pairs]
    cand_rows = [p[1] for p in pairs]
    base = _arm_stats(base_rows)
    cand = _arm_stats(cand_rows)
    n = len(pairs)
    loss_ct = _contingency(pairs, lambda r: r["result"] == -1)
    ren_loss_ct = _contingency(pairs, is_ren_loss)
    win_ct = _contingency(pairs, lambda r: r["result"] == 1)

    base["ren_loss_rate"] = base["ren_losses"] / float(n)
    cand["ren_loss_rate"] = cand["ren_losses"] / float(n)
    delta = {
        "win_rate": cand["win_rate"] - base["win_rate"],
        "draw_rate": cand["draw_rate"] - base["draw_rate"],
        "loss_rate": cand["loss_rate"] - base["loss_rate"],
        "ren_losses": cand["ren_losses"] - base["ren_losses"],
        "ren_starts_per_game": cand["ren_starts_per_game"] - base["ren_starts_per_game"],
    }

    fail_reasons = []
    if cand["L"] > base["L"]:
        fail_reasons.append(f"candidate losses increased: {cand['L']} > {base['L']}")
    if cand["ren_losses"] > base["ren_losses"]:
        fail_reasons.append(f"REN-related losses increased: {cand['ren_losses']} > {base['ren_losses']}")
    if cand["draw_rate"] > base["draw_rate"] + max_draw_delta + 1e-12:
        fail_reasons.append(
            f"draw rate rose by {cand['draw_rate'] - base['draw_rate']:+.4f} "
            f"(> max_draw_delta {max_draw_delta:.2f})")
    if base["ren_starts_per_game"] > 0.1 and \
            cand["ren_starts_per_game"] < min_ren_ratio * base["ren_starts_per_game"] - 1e-12:
        fail_reasons.append(
            f"REN starts/game dropped to {cand['ren_starts_per_game']:.4f} "
            f"(< {min_ren_ratio:.2f} x baseline {base['ren_starts_per_game']:.4f})")

    if fail_reasons:
        verdict = "FAIL"
    elif cand["L"] < base["L"] and loss_ct["p_one_sided_improvement"] < 0.05:
        verdict = "PASS_STRONG"
    elif cand["L"] <= base["L"]:
        verdict = "PASS_TIE_OR_TREND"
    else:
        verdict = "FAIL"
        fail_reasons.append("candidate losses are not <= baseline losses")

    notes = []
    if verdict == "PASS_TIE_OR_TREND":
        note = sample_size_note(loss_ct["b"], loss_ct["c"], n, verdict)
        if note:
            notes.append(note)
    if base["L"] == 0:
        notes.append("baseline has zero losses: loss comparisons are uninformative")

    loss_delta_ci = paired_wald_ci(loss_ct["b"], loss_ct["c"], n)
    ren_loss_delta_ci = paired_wald_ci(ren_loss_ct["b"], ren_loss_ct["c"], n)
    win_delta_ci = paired_wald_ci(win_ct["b"], win_ct["c"], n)

    return {
        "n_pairs": n,
        "seeds": sorted({p[0]["seed"] for p in pairs}),
        "base": base,
        "cand": cand,
        "delta": delta,
        "losses": loss_ct,
        "ren_losses": ren_loss_ct,
        "wins": win_ct,
        "delta_loss_rate": loss_delta_ci,
        "delta_ren_loss_rate": ren_loss_delta_ci,
        "delta_win_rate": win_delta_ci,
        "max_draw_delta": max_draw_delta,
        "min_ren_ratio": min_ren_ratio,
        "verdict": verdict,
        "fail_reasons": fail_reasons,
        "notes": notes,
    }


def _fmt_ci(ci):
    if isinstance(ci, dict):
        lo, hi = ci["lo"], ci["hi"]
    else:
        lo, hi = ci[0], ci[1]
    return f"[{lo:+.4f}, {hi:+.4f}]"


def render_report(st):
    b, c = st["base"], st["cand"]
    n = st["n_pairs"]
    lines = []
    lines.append("=== AZ paired-seed gate (abortfork games.csv) ===")
    lines.append(f"paired games: {n}   unique seeds: {len(st['seeds'])}   "
                 f"pairs by (seed, side) with no unpaired rows")
    lines.append("")
    lines.append(f"{'metric':<22}{'baseline':>14}{'candidate':>14}{'delta':>14}")
    lines.append("-" * 64)
    base_wdl = f"{b['W']} / {b['D']} / {b['L']}"
    cand_wdl = f"{c['W']} / {c['D']} / {c['L']}"
    lines.append(f"{'W / D / L':<22}{base_wdl:>14}{cand_wdl:>14}{c['L'] - b['L']:+14d}")
    for label, key in [("win_rate", "win_rate"), ("draw_rate", "draw_rate"), ("loss_rate", "loss_rate")]:
        lines.append(f"{label:<22}{b[key]:>14.4f}{c[key]:>14.4f}{c[key] - b[key]:>+14.4f}")
    lines.append(f"{'REN-related losses':<22}{b['ren_losses']:>14d}{c['ren_losses']:>14d}"
                 f"{c['ren_losses'] - b['ren_losses']:>+14d}")
    lines.append(f"{'REN starts/game':<22}{b['ren_starts_per_game']:>14.4f}"
                 f"{c['ren_starts_per_game']:>14.4f}{c['ren_starts_per_game'] - b['ren_starts_per_game']:>+14.4f}")
    lines.append(f"{'avg time_ms':<22}{b['avg_time_ms']:>14.1f}{c['avg_time_ms']:>14.1f}"
                 f"{c['avg_time_ms'] - b['avg_time_ms']:>+14.1f}")
    lines.append("")
    lines.append("Paired loss contingency (loss = result == -1):")
    L = st["losses"]
    lines.append(f"  both_ok={L['both_ok']}  both_loss={L['both_event']}  b(base lost, cand did not)={L['b']}  "
                 f"c(base did not, cand lost)={L['c']}")
    lines.append(f"  exact McNemar two-sided p={L['p_two_sided']:.6g}   "
                 f"one-sided improvement P(Bin(b+c,0.5)>=b)={L['p_one_sided_improvement']:.6g}")
    lines.append(f"  delta_loss_rate=(c-b)/N={st['delta_loss_rate']['delta']:+.4f}  "
                 f"95% paired Wald CI {_fmt_ci(st['delta_loss_rate'])}  (SE={st['delta_loss_rate']['se']:.4f})")
    lines.append(f"  Wilson 95% CI loss_rate: baseline {b['loss_wilson95'][0]:.4f}..{b['loss_wilson95'][1]:.4f}  "
                 f"candidate {c['loss_wilson95'][0]:.4f}..{c['loss_wilson95'][1]:.4f}")
    lines.append("")
    R = st["ren_losses"]
    lines.append("Paired REN-related loss contingency:")
    lines.append(f"  both_ok={R['both_ok']}  both_ren_loss={R['both_event']}  b={R['b']}  c={R['c']}  "
                 f"p_two_sided={R['p_two_sided']:.6g}  p_one_improve={R['p_one_sided_improvement']:.6g}")
    lines.append(f"  delta_ren_loss_rate={st['delta_ren_loss_rate']['delta']:+.4f}  "
                 f"95% paired Wald CI {_fmt_ci(st['delta_ren_loss_rate'])}")
    W = st["wins"]
    lines.append("Paired wins contingency (win = result == +1):")
    lines.append(f"  both_ok={W['both_ok']}  both_win={W['both_event']}  b={W['b']}  c={W['c']}  "
                 f"p_two_sided={W['p_two_sided']:.6g}  (delta_win_rate={st['delta_win_rate']['delta']:+.4f}, "
                 f"95% CI {_fmt_ci(st['delta_win_rate'])})")
    lines.append("")
    lines.append("Guards: "
                 f"draw rate delta {st['delta']['draw_rate']:+.4f} (max +{st['max_draw_delta']:.2f}); "
                 f"REN starts ratio "
                 f"{(c['ren_starts_per_game'] / b['ren_starts_per_game']):.3f}"
                 if b["ren_starts_per_game"] > 0 else
                 "Guards: "
                 f"draw rate delta {st['delta']['draw_rate']:+.4f} (max +{st['max_draw_delta']:.2f}); "
                 "REN starts ratio n/a (baseline starts 0)")
    lines.append("")
    lines.append(f"VERDICT: {st['verdict']}")
    if st["fail_reasons"]:
        lines.append("FAIL reasons:")
        for r in st["fail_reasons"]:
            lines.append(f"  - {r}")
    if st["notes"]:
        lines.append("Notes:")
        for note in st["notes"]:
            lines.append(f"  - {note}")
    return "\n".join(lines)


def parse_args(argv):
    ap = argparse.ArgumentParser(description="Paired-seed McNemar gate statistics for abortfork games.csv files")
    ap.add_argument("base_games_csv")
    ap.add_argument("cand_games_csv")
    ap.add_argument("--max-draw-delta", type=float, default=0.08)
    ap.add_argument("--min-ren-ratio", type=float, default=0.50)
    ap.add_argument("--json", default=None, help="optional path to write the statistics as JSON")
    return ap.parse_args(argv)


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    try:
        base_rows = load_games(args.base_games_csv)
        cand_rows = load_games(args.cand_games_csv)
        pairs = pair_rows(base_rows, cand_rows)
    except (OSError, GateInputError) as e:
        print(f"gate_stats: {e}", file=sys.stderr)
        return 2
    st = evaluate(pairs, max_draw_delta=args.max_draw_delta, min_ren_ratio=args.min_ren_ratio)
    report = render_report(st)
    print(report)
    if args.json:
        with open(args.json, "w") as f:
            json.dump(st, f, indent=2)
            f.write("\n")
    return 0 if st["verdict"].startswith("PASS") else 1


if __name__ == "__main__":
    sys.exit(main())
