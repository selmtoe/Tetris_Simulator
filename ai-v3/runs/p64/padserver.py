"""P6-4 real-PPT2 experiments: keeps the virtual pads plugged and runs experiment modules on request.
Run in the background; send commands with client.py (one line per TCP connection on 127.0.0.1:8977).
  tap <pad> <BUTTONS> [ms]      pad = 1 (SCP slot 4) or 2 (slot 3); buttons like A, B, UP, LB, START joined by +
  exp <module> [args...]        importlib.reload(module) and run module.run(ctx, args); reply = its return text
  quit
"""
import importlib, os, socket, sys, time, traceback
HERE = os.path.dirname(os.path.abspath(__file__))
RE = r"C:\Users\hirom\Documents\AI-Agent-Workspace\ppt-re"
sys.path.insert(0, HERE); sys.path.insert(0, RE)
import pad as padmod, drive
from ppt2_bot import Game
from ppt2_sync import FrameSync

NAMES = {"UP": padmod.UP, "DOWN": padmod.DOWN, "LEFT": padmod.LEFT, "RIGHT": padmod.RIGHT, "START": padmod.START,
         "BACK": padmod.BACK, "LB": padmod.LEFT_BUMPER, "RB": padmod.RIGHT_BUMPER, "A": padmod.A, "B": padmod.B,
         "X": padmod.X, "Y": padmod.Y}
def buttons(s):
    v = 0
    for n in s.split("+"):
        if n and n != "0": v |= NAMES[n]
    return v

class Ctx:
    def __init__(self):
        self.pads = {1: padmod.Pad(4), 2: padmod.Pad(3)}
        self.g = Game()
        self.sync = FrameSync()
        self.buttons = buttons
    def reopen(self):
        try: self.g.close()
        except Exception: pass
        self.g = Game(); self.sync = FrameSync()

def main():
    ctx = Ctx()
    s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind(("127.0.0.1", 8977)); s.listen(1)
    print("padserver ready", flush=True)
    while True:
        c, _ = s.accept()
        line = c.makefile().readline().strip()
        out = ""
        try:
            a = line.split()
            if not a: out = "empty"
            elif a[0] == "quit":
                c.sendall(b"bye\n"); c.close(); break
            elif a[0] == "tap":
                p = ctx.pads[int(a[1])]; ms = float(a[3]) if len(a) > 3 else 80
                drive.activate(); p.set(buttons(a[2])); time.sleep(ms / 1000); p.set(0); out = "ok"
            elif a[0] == "exp":
                if a[1] in sys.modules: m = importlib.reload(sys.modules[a[1]])
                else: m = importlib.import_module(a[1])
                out = str(m.run(ctx, a[2:]))
            else: out = "unknown"
        except Exception:
            out = traceback.format_exc()
        try:
            c.sendall((out + "\n").encode("utf-8")); c.close()
        except Exception: pass
    for p in ctx.pads.values(): p.close()

if __name__ == "__main__":
    main()
