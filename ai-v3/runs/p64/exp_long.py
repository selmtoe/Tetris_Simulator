"""AI on both sides (ppt2_bot Driver); 1P is paused at set times so one piece falls on its own (gravity over time).
args: total_seconds pause_every_seconds [nodes]"""
import threading, time, types, os, csv
import drive
import ppt2_bot as PB
from common import Rec

def mkargs(player, nodes, log):
    return types.SimpleNamespace(player=player, nodes=nodes, bot="v3", speed=100, pad=4, pieces=0, seconds=0,
                                 log=log, verbose=False, keep_pad=True, press_a=False, timing=False,
                                 debug_garbage=False, no_prethink=False, auto_continue=True)

def run(ctx, args):
    total = float(args[0]) if args else 300
    every = float(args[1]) if len(args) > 1 else 60
    nodes = int(args[2]) if len(args) > 2 else 30000
    ctx.reopen(); drive.activate()
    here = os.path.dirname(os.path.abspath(__file__))
    d1 = PB.Driver(mkargs(0, nodes, os.path.join(here, "long_1p.log")), pad=ctx.pads[1])
    d2 = PB.Driver(mkargs(1, nodes, os.path.join(here, "long_2p.log")), pad=ctx.pads[2])
    for d in (d1, d2): d.keep_foreground = True
    ts = [threading.Thread(target=d.run, daemon=True) for d in (d1, d2)]
    for t in ts: t.start()
    rec = Rec(ctx, "long")
    t0 = time.time(); next_pause = t0 + every; state = "play"; pn = None; events = []
    try:
        while time.time() - t0 < total:
            if not ctx.sync.wait_frame(timeout=0.5):
                continue
            st = rec.frame((0, 0), state)
            s0 = st.get(0)
            if s0 is None: continue
            now = time.time()
            if state == "play" and now >= next_pause:
                d1.paused = True; state = "wait_spawn"; pn = s0["n"]; events.append(("pause", round(now - t0, 1), s0["tick"]))
            elif state == "wait_spawn" and s0["n"] != pn:
                state = "falling"; pn = s0["n"]; events.append(("fall_start", round(now - t0, 1), s0["tick"]))
            elif state == "falling" and s0["n"] != pn:
                d1.paused = False; state = "play"; next_pause = now + every; events.append(("resume", round(now - t0, 1), s0["tick"]))
    finally:
        d1.stop(); d2.stop()
        for t in ts: t.join(timeout=5)
        path = rec.close()
    return f"{path} events={events} 1p W{d1.wins}-L{d1.losses}"
