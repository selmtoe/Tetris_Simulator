#!/usr/bin/env python3
"""Generate 300 realistic 4-wide (REN) Tetris start boards.

Board format (see BRIEF.md):
  * 10 columns x 40 rows, ``rows[y]`` with ``y = 0`` the bottom row.
  * bit ``x`` (value ``1 << x``) set means column ``x`` is filled; ``x = 0`` is left.
  * a full row is 1023; no row may be full.

The generator is deterministic: a single fixed random seed drives everything.
Standard library only.
"""

import json
import random

WIDTH = 10
HEIGHT = 40
FULL = (1 << WIDTH) - 1
N_BOARDS = 300
RANDOM_SEED = 20261207

WELL_MIDDLE = (3, 4, 5, 6)
WELL_LEFT = (0, 1, 2, 3)
WELL_RIGHT = (6, 7, 8, 9)

MIN_SIDE = 7
MAX_SIDE = 19
MAX_HEIGHT = 20       # no cells at y >= 20


def clamp(value, lo, hi):
    return max(lo, min(hi, value))


def walk_side(rng, base, ncols, spread=2):
    """Return ``ncols`` side-stack heights, flat (within base +/- spread, steps <= 1)."""
    lo = max(MIN_SIDE, base - spread)
    hi = min(MAX_SIDE, base + spread)
    h = clamp(base + rng.choice((-1, 0, 1)), lo, hi)
    heights = []
    for _ in range(ncols):
        heights.append(h)
        h = clamp(h + rng.choice((-1, -1, 0, 0, 0, 1, 1)), lo, hi)
    return heights


def adjacent_pairs(cols):
    cols = sorted(cols)
    return [(a, b) for a, b in zip(cols, cols[1:]) if b == a + 1]


def choose_seed(rng, well, garbage, hole, kind):
    """Return seed cells as ``[(column, dy), ...]``, with ``y = garbage + dy``.

    ``hole`` is the garbage hole column (inside the well) or ``None`` when there
    is no garbage.  Seed cells are only placed on columns whose cell directly
    below is filled, so nothing floats and no empty well cell gets covered.
    """
    # A garbage hole leaves the cell at (hole, garbage - 1) empty, so that
    # column cannot support a seed cell.  With no garbage all four are usable.
    allowed = [c for c in well if not (garbage > 0 and c == hole)]

    if kind == "none":
        return []

    if kind == "3":
        if rng.random() < 0.6:
            # Flat 3-residual: three of the four well cells in the bottom row.
            if garbage > 0:
                cols = list(allowed)          # exactly the three supported ones
            else:
                cols = rng.sample(allowed, 3)
            return [(c, 0) for c in cols]
        # L / J shaped three-cell residue over two rows.
        a, b = rng.choice(adjacent_pairs(allowed))
        top = rng.choice((a, b))
        return [(a, 0), (b, 0), (top, 1)]

    # kind == "4": a four-cell residue that never fills a whole row.
    pairs = adjacent_pairs(allowed)
    if pairs and rng.random() < 0.5:
        # 2x2 block over two rows.
        a, b = rng.choice(pairs)
        return [(a, 0), (b, 0), (a, 1), (b, 1)]
    # Three cells in the bottom row plus one on top of one of them.
    if garbage > 0:
        cols = list(allowed)
    else:
        cols = rng.sample(allowed, 3)
    top = rng.choice(cols)
    return [(c, 0) for c in cols] + [(top, 1)]


def build_board(rng, well, seed_kind, garbage):
    """Build one board and its metadata entry."""
    base = rng.randint(max(MIN_SIDE, 14 - garbage), min(MAX_SIDE, 18 - garbage))

    if well == WELL_MIDDLE:
        left = walk_side(rng, base, 3, spread=1)
        right = walk_side(rng, base, 3, spread=1)
        heights = {
            0: left[0], 1: left[1], 2: left[2],
            7: right[0], 8: right[1], 9: right[2],
        }
    elif well == WELL_LEFT:
        hs = walk_side(rng, base, 6)
        heights = {4 + i: h for i, h in enumerate(hs)}
    else:  # WELL_RIGHT
        hs = walk_side(rng, base, 6)
        heights = {i: h for i, h in enumerate(hs)}

    hole = rng.choice(well) if garbage else None

    board = [0] * HEIGHT
    if garbage:
        garbage_row = FULL ^ (1 << hole)
        for y in range(garbage):
            board[y] = garbage_row

    # Side stacks: solid columns from the floor up, resting on the garbage.
    for x, h in heights.items():
        for y in range(garbage + h):
            board[y] |= 1 << x

    seed = choose_seed(rng, well, garbage, hole, seed_kind)
    for x, dy in seed:
        board[garbage + dy] |= 1 << x

    assert FULL not in board, "generated a full row"
    assert all(v == 0 for v in board[MAX_HEIGHT:]), "stack above y=19"

    meta = {
        "well": list(well),
        "side_h": max(heights.values()),
        "seed": seed_kind,
        "garbage": garbage,
    }
    return board, meta


def draw_board(board):
    """Draw a board top row first, down to row 0 (no rows above the stack)."""
    top = max(y for y in range(HEIGHT) if board[y])
    return [
        "".join("#" if (board[y] >> x) & 1 else "." for x in range(WIDTH))
        for y in range(top, -1, -1)
    ]


def write_preview(boards, metas, count, path="preview-tall.txt"):
    chunks = []
    for i in range(count):
        meta = metas[i]
        chunks.append(
            "board {}  well={}-{}  seed={}  garbage={}  side_h={}".format(
                i + 1, meta["well"][0], meta["well"][3],
                meta["seed"], meta["garbage"], meta["side_h"],
            )
        )
        chunks.extend(draw_board(boards[i]))
        chunks.append("")
    with open(path, "w", encoding="utf-8") as fh:
        fh.write("\n".join(chunks))


def main():
    rng = random.Random(RANDOM_SEED)

    # Exact category counts: 210 middle + 45 + 45 side wells, 210/60/30 seeds,
    # 120 boards (40%) with 1..6 garbage rows (20 of each height).
    wells = [WELL_MIDDLE] * 210 + [WELL_LEFT] * 45 + [WELL_RIGHT] * 45
    seed_kinds = ["3"] * 210 + ["4"] * 60 + ["none"] * 30
    garbage_counts = [0] * 180 + [k for k in range(1, 7) for _ in range(20)]

    rng.shuffle(wells)
    rng.shuffle(seed_kinds)
    rng.shuffle(garbage_counts)

    boards = []
    metas = []
    for well, seed_kind, garbage in zip(wells, seed_kinds, garbage_counts):
        while True:
            try:
                board, meta = build_board(rng, well, seed_kind, garbage)
            except AssertionError:
                continue
            side = [x for x in range(10) if x not in well]
            tops = [max([y for y in range(40) if board[y] >> x & 1], default=-1) + 1 for x in side]
            fuel = min(tops)  # rows where every side column is filled (garbage included)
            if 13 <= fuel <= 18 and max(tops) <= 20:
                meta["fuel"] = fuel
                break
        boards.append(board)
        metas.append(meta)
    assert len(boards) == N_BOARDS

    with open("starts-tall.json", "w", encoding="utf-8") as fh:
        json.dump({"boards": boards, "meta": metas}, fh, separators=(",", ":"))

    write_preview(boards, metas, 12)

    print("wrote starts.json ({} boards) and preview.txt".format(len(boards)))
    print("random seed: {}".format(RANDOM_SEED))


if __name__ == "__main__":
    main()
