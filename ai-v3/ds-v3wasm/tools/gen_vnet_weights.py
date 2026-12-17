"""Generate a deterministic V3AZ weight file for the wasm VNet benchmark.

The real chooser net is not trained in this copy (and PyTorch is not installed here), so this
writes random weights with the exact layout and shapes of `train/az_model.py`'s AzNet defaults:
the Rust `VNet::from_bytes`/`azcheck` can load it, and it is only used to time `v3core::vnet`.

  python tools/gen_vnet_weights.py [out.az]
"""
import os
import struct
import sys

# train/az_model.py AzNet defaults
C1, C2, HS, HC, HJ, NAUX = 32, 32, 256, 128, 128, 4
# core/src/encode.rs layout (ENCODE_VERSION 2; `azcheck layout`)
ENCODE_VERSION = 2
ROWS, COLS, COL_FEATS = 24, 10, 3
PLANE = ROWS * COLS
COLSUM = COLS * COL_FEATS
GARBAGE_BUCKETS = 5
PACKETS = 3
SIDE_SCALARS = (7 + 8 + 5 * 7 + 7 + 1 + 1 + GARBAGE_BUCKETS + 2 * PACKETS + 1 + 1 + 1
                + 11 + 1 + 1 + 1)
SIDE = PLANE + COLSUM + SIDE_SCALARS
TOOLS = 2 + 2 * 10 + 1 + 4 + 2 + 3 + 1 + 11
GLOBAL = 2
STATE = 2 * SIDE + TOOLS + GLOBAL
CAND_MODES = 6
CAND = CAND_MODES + 1 + 1 + 5 + 1 + PLANE + COLSUM + 4 + 2
COL_IN = ROWS + COL_FEATS
CAND_PRE = CAND_MODES + 1 + 1 + 5 + 1
CAND_POST = CAND - CAND_PRE - PLANE - COLSUM
SIDE_SCALARS = SIDE - PLANE - COLSUM
STATE_REST = STATE - 2 * SIDE
TR = C2 * COLS
IN_S = 2 * TR + 2 * SIDE_SCALARS + STATE_REST
IN_C = TR + CAND_PRE + CAND_POST


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "weights", "az_selftest.az")
    out = os.path.abspath(out)
    if STATE != 760 or CAND != 290 or SIDE != 357:
        raise SystemExit(f"layout changed: STATE={STATE} CAND={CAND} SIDE={SIDE}")
    shapes = [
        ("conv1.w", C1 * COL_IN * 3), ("conv1.b", C1),
        ("conv2.w", C2 * C1 * 3), ("conv2.b", C2),
        ("state.w", HS * IN_S), ("state.b", HS),
        ("cand.w", HC * IN_C), ("cand.b", HC),
        ("joint.w", HJ * (HS + HC)), ("joint.b", HJ),
        ("wdl.w", 3 * HJ), ("wdl.b", 3),
        ("aux.w", NAUX * HJ), ("aux.b", NAUX),
        ("pol.w", HJ), ("pol.b", 1),
    ]
    x = 12345
    data = bytearray()
    for _name, n in shapes:
        for _ in range(n):
            x = (x * 1664525 + 1013904223) & 0xFFFFFFFF
            v = ((x >> 8) / float(1 << 24) - 0.5) * 0.2
            data += struct.pack("<f", v)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "wb") as f:
        f.write(b"V3AZ")
        for v in [1, ENCODE_VERSION, STATE, CAND, C1, C2, HS, HC, HJ, NAUX]:
            f.write(struct.pack("<I", v))
        f.write(data)
    print(f"wrote {out}: {4 + 40 + len(data)} bytes, {sum(n for _, n in shapes)} f32 weights")


if __name__ == "__main__":
    main()
