"""Move-reset count restart on a new lowest row: piece 1 hard-dropped as a ledge; piece 2 lands on it, makes 10
moves, slides off to the right onto the floor, then alternates L/R until it locks."""
import importlib, drive, pad as P
import common; importlib.reload(common)
from common import Rec, run_loop
def run(ctx, args):
    ctx.reopen(); drive.activate()
    rec = Rec(ctx, "lowest")
    S = {"base": None, "phase": "a", "moves": 0, "last": -100, "rights": 0, "miny": None}
    def ctl(st, k):
        s0 = st.get(0)
        if s0 is None: return (0, 0)
        age = s0["tick"] - (s0["spawn"] or s0["tick"])
        if S["base"] is None:
            if s0["filled"] == 0 and age <= 1 and s0["rp"][1] == 19: S["base"] = s0["n"]
            else: return (0, 0)
        n = s0["n"] - S["base"] + 1
        b = 0
        if n == 1 and age == 3: b = P.UP
        if n == 2 and s0["grounded"]:
            if S["phase"] == "a" and k - S["last"] >= 6:
                b = P.LEFT if S["moves"] % 2 == 0 else P.RIGHT; S["moves"] += 1; S["last"] = k
                if S["moves"] >= 8: S["phase"] = "b"; S["miny"] = s0["rp"][1]
            elif S["phase"] == "b" and k - S["last"] >= 4 and s0["rp"][1] >= S["miny"] and S["rights"] < 6:
                b = P.RIGHT; S["rights"] += 1; S["last"] = k
                if S["rights"] >= 6: S["phase"] = "c"
            elif S["phase"] in ("b", "c") and s0["rp"][1] < S["miny"] and k - S["last"] >= 6:
                b = P.LEFT if S["moves"] % 2 == 0 else P.RIGHT; S["moves"] += 1; S["last"] = k
        if n >= 3 and age > 10: return None
        return (b, 0)
    return run_loop(ctx, rec, ctl, 60 * 180)
