"""1P idle (pieces stack in the middle), 2P = ai-v3 attacking. Records both boards every frame (garbage rise near the top)."""
import importlib, threading, time, os, drive, pad as P
import common; importlib.reload(common)
import ppt2_bot as PB
from common import Rec
from exp_long import mkargs
def run(ctx, args):
    total = float(args[0]) if args else 200
    nodes = int(args[1]) if len(args) > 1 else 30000
    ctx.reopen(); drive.activate()
    here = os.path.dirname(os.path.abspath(__file__))
    d2 = PB.Driver(mkargs(1, nodes, os.path.join(here, "rise_2p.log")), pad=ctx.pads[2])
    d2.auto_continue = True
    th = threading.Thread(target=d2.run, daemon=True); th.start()
    rec = Rec(ctx, "rise"); t0 = time.time()
    try:
        while time.time() - t0 < total:
            if not ctx.sync.wait_frame(timeout=0.5):
                continue
            rec.frame((0, 0))
    finally:
        d2.stop(); th.join(timeout=5)
    return rec.close() + f" 2p W{d2.wins}-L{d2.losses}"
