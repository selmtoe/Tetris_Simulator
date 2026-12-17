"""Per-frame recorder and helpers for the P6-4 experiments."""
import csv, os, time
import ppt2_bot as PB
HERE = os.path.dirname(os.path.abspath(__file__))
EMPTY = 0xFF

def occ(board, c, r):
    if c < 0 or c >= 10 or r < 0: return True
    if r >= len(board[0]): return False
    return board[c][r] != EMPTY

def piece_cells(t, rot, x, y):
    return PB.cells(PB.GAME2CHAR[t], rot, x, y)

def grounded(board, rp):
    x, y, rot, _d, t, _a = rp
    if t > 6: return False
    return any(occ(board, cx, cy - 1) for cx, cy in piece_cells(t, rot, x, y))

class Rec:
    """Reads both players every frame; tracks piece changes (new struct address) for player idx."""
    def __init__(self, ctx, name):
        self.ctx, self.g = ctx, ctx.g
        self.path = os.path.join(HERE, f"{name}_{time.strftime('%H%M%S')}.csv")
        self.f = open(self.path, "w", newline="")
        self.w = csv.writer(self.f)
        self.w.writerow(["tick", "i", "piece_n", "addr", "x", "y", "rot", "dropped", "type", "hold", "filled", "incoming", "grounded", "btn1", "btn2", "note", "rows"])
        self.last_addr = {0: None, 1: None}
        self.n = {0: 0, 1: 0}
        self.spawn_tick = {0: None, 1: None}
    def frame(self, btn=(0, 0), note=""):
        tick = self.ctx.sync.tick
        out = {}
        for i in (0, 1):
            rp = self.g.raw_piece(i)
            b = self.g.board(i)
            if rp is None or b is None:
                out[i] = None; continue
            if rp[5] != self.last_addr[i]:
                self.last_addr[i] = rp[5]; self.n[i] += 1; self.spawn_tick[i] = tick
            filled = sum(1 for c in b for v in c if v != EMPTY)
            gr = grounded(b, rp)
            h = self.g.hold(i)
            inc = self.g.garbage_incoming(i)
            rows = ".".join(format(sum(1 << c for c in range(10) if b[c][r] != EMPTY), "x") for r in range(len(b[0])))
            self.w.writerow([tick, i, self.n[i], hex(rp[5]), rp[0], rp[1], rp[2], rp[3], rp[4], h, filled, inc, int(gr), btn[0], btn[1], note, rows])
            out[i] = dict(rp=rp, board=b, n=self.n[i], spawn=self.spawn_tick[i], tick=tick, grounded=gr, hold=h, filled=filled, inc=inc)
        return out
    def close(self):
        self.f.close(); return self.path

def run_loop(ctx, rec, controller, max_frames):
    """controller(state, frame_no) -> (buttons1, buttons2) or None to stop. One button state per frame."""
    prev = (0, 0)
    for k in range(max_frames):
        ctx.sync.wait_frame()
        st = rec.frame(prev)
        r = controller(st, k)
        if r is None: break
        b1, b2 = r
        if b1 != prev[0]: ctx.pads[1].set(b1)
        if b2 != prev[1]: ctx.pads[2].set(b2)
        prev = (b1, b2)
    ctx.pads[1].set(0); ctx.pads[2].set(0)
    return rec.close()
