"""Both players idle for N seconds (pieces stack in the middle; deaths by top out). Presses A on result screens."""
import time, importlib, drive, pad as P
import common; importlib.reload(common)
from common import Rec
def run(ctx, args):
    total = float(args[0]) if args else 300
    ctx.reopen(); drive.activate()
    rec = Rec(ctx, "idle"); t0 = time.time(); stalled = 0
    while time.time() - t0 < total:
        if not ctx.sync.wait_frame(timeout=0.5):
            stalled += 1
            if stalled % 6 == 0:
                ctx.pads[1].set(P.A); time.sleep(0.08); ctx.pads[1].set(0)
            continue
        stalled = 0
        rec.frame((0, 0))
    return rec.close()
