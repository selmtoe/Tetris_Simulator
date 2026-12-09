"""Export an oracle_pred .pt to the text format the Rust Switch reads (V3_PRED).
lines: n_in_raw / kept column indices / mu / sd / then per layer: 'out in', weights row-major, bias."""
import sys, torch, numpy as np
src, dst = sys.argv[1], sys.argv[2]
d = torch.load(src, weights_only=False)
st = d["state"]; keep = np.asarray(d["keep"])
L = [l for l in out_lines] if False else []
with open(dst, "x") as f:
    f.write(f"{len(keep)}\n")
    f.write(" ".join(str(i) for i in np.nonzero(keep)[0]) + "\n")
    f.write(" ".join(f"{x:.9g}" for x in d["mu"]) + "\n")
    f.write(" ".join(f"{x:.9g}" for x in d["sd"]) + "\n")
    layers = sorted({k.rsplit(".", 1)[0] for k in st}, key=lambda s: int(s.split(".")[1]))
    for l in layers:
        W = st[l + ".weight"].cpu().numpy(); b = st[l + ".bias"].cpu().numpy()
        f.write(f"{W.shape[0]} {W.shape[1]}\n")
        f.write(" ".join(f"{x:.9g}" for x in W.reshape(-1)) + "\n")
        f.write(" ".join(f"{x:.9g}" for x in b) + "\n")
print("layers", layers, "in", int(keep.sum()), "of", len(keep))
