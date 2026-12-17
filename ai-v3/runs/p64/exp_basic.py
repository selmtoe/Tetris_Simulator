"""Natural fall, HOLD spawn/gravity, lock delay with move/rotate resets (player 1 = idx 0)."""
import drive, pad as P
import common
from common import Rec, run_loop

def run(ctx, args):
    ctx.reopen(); drive.activate()
    rec = Rec(ctx, "basic")
    state = {"phase": {}, "moves": {}}
    def ctl(st, k):
        s0 = st.get(0)
        if s0 is None: return (0, 0)
        n, age = s0["n"], s0["tick"] - (s0["spawn"] or s0["tick"])
        b = 0
        if n in (4,) and age == 30: b = P.LEFT_BUMPER            # hold from a falling piece (empty hold)
        if n in (6,) and age == 60: b = P.LEFT_BUMPER            # swap hold
        if n in (8, 9, 10) and s0["grounded"]:
            gap = {8: 8, 9: 20, 10: 8}[n]
            m = state["moves"].setdefault(n, [0, -100])
            if k - m[1] >= gap:
                if n == 10: b = P.B if m[0] % 2 == 0 else P.A   # rotate CW/CCW alternately
                else: b = P.LEFT if m[0] % 2 == 0 else P.RIGHT
                m[0] += 1; m[1] = k
        if n >= 13: return None
        return (b, 0)
    path = run_loop(ctx, rec, ctl, 60 * 120)
    return path
