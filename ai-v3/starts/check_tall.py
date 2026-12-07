#!/usr/bin/env python3
"""Verify ``starts.json`` against every rule in BRIEF.md and print category counts.

Exit code 0 and a final ``OK`` line only when every board passes.
"""

import json
import sys
from collections import Counter

WIDTH = 10
HEIGHT = 40
FULL = (1 << WIDTH) - 1
N_BOARDS = 300
MAX_HEIGHT = 20

VALID_WELLS = {
    (0, 1, 2, 3): "left",
    (3, 4, 5, 6): "middle",
    (6, 7, 8, 9): "right",
}

# Adjacent side-stack column groups, per well placement.
SIDE_GROUPS = {
    (0, 1, 2, 3): [[4, 5, 6, 7, 8, 9]],
    (3, 4, 5, 6): [[0, 1, 2], [7, 8, 9]],
    (6, 7, 8, 9): [[0, 1, 2, 3, 4, 5]],
}

SEED_CELLS = {"3": 3, "4": 4, "none": 0}


def bit(board, x, y):
    return (board[y] >> x) & 1


def column_top(board, x):
    """Highest filled y in column x (within the legal 20 rows), or -1."""
    for y in range(MAX_HEIGHT - 1, -1, -1):
        if bit(board, x, y):
            return y
    return -1


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "starts.json"
    try:
        with open(path, "r", encoding="utf-8") as fh:
            data = json.load(fh)
    except (OSError, ValueError) as exc:
        print("FAIL: cannot read {}: {}".format(path, exc))
        return 1

    boards = data.get("boards")
    metas = data.get("meta")
    if not isinstance(boards, list) or not isinstance(metas, list):
        print("FAIL: starts.json needs list fields 'boards' and 'meta'")
        return 1

    errors = []
    if len(boards) != N_BOARDS:
        errors.append("expected {} boards, found {}".format(N_BOARDS, len(boards)))
    if len(metas) != len(boards):
        errors.append("boards and meta have different lengths")

    well_counts = Counter()
    seed_counts = Counter()
    garbage_hist = Counter()
    hole_shared_boards = 0
    hole_shared_pairs = 0
    hole_pairs_total = 0
    max_stack = 0
    min_side_h = 99
    max_side_h = 0

    for i, (board, meta) in enumerate(zip(boards, metas)):
        tag = "board {}".format(i)

        def err(msg):
            errors.append("{}: {}".format(tag, msg))

        # --- basic shape -------------------------------------------------
        if not isinstance(board, list) or len(board) != HEIGHT:
            err("board must be a list of {} rows".format(HEIGHT))
            continue
        bad_value = False
        for y, value in enumerate(board):
            if not isinstance(value, int) or isinstance(value, bool):
                err("row {} is not an integer".format(y))
                bad_value = True
                continue
            if value < 0 or value > FULL:
                err("row {} out of range: {}".format(y, value))
                bad_value = True
            if value == FULL:
                err("row {} is full (1023)".format(y))
            if y >= MAX_HEIGHT and value != 0:
                err("row {} above y=19 is not empty".format(y))
        if bad_value:
            continue
        if not isinstance(meta, dict):
            err("missing metadata entry")
            continue
        for key in ("well", "side_h", "seed", "garbage"):
            if key not in meta:
                err("metadata missing {!r}".format(key))
        if not all(key in meta for key in ("well", "side_h", "seed", "garbage")):
            continue

        well_raw = meta["well"]
        if (not isinstance(well_raw, list) or len(well_raw) != 4
                or not all(isinstance(c, int) for c in well_raw)):
            err("well must be four integers")
            continue
        well = tuple(well_raw)
        if well not in VALID_WELLS:
            err("well {} is not 0-3, 3-6 or 6-9".format(well_raw))
            continue
        well_counts[VALID_WELLS[well]] += 1

        garbage = meta["garbage"]
        if not isinstance(garbage, int) or isinstance(garbage, bool) or not 0 <= garbage <= 6:
            err("garbage count must be 0..6")
            continue

        seed_kind = meta["seed"]
        if not isinstance(seed_kind, str) or seed_kind not in SEED_CELLS:
            err("seed must be '3', '4' or 'none'")
            continue

        meta_side_h = meta["side_h"]
        if not isinstance(meta_side_h, int) or isinstance(meta_side_h, bool):
            err("side_h must be an integer")
            continue

        tops = [column_top(board, x) for x in range(WIDTH)]
        max_stack = max(max_stack, max(tops) + 1)

        # --- no covered empty cell anywhere ------------------------------
        # Every empty cell below the highest filled cell of its column is
        # unreachable from above.  This covers well reachability and also
        # forbids holes inside the side stacks.
        for x in range(WIDTH):
            for y in range(tops[x]):
                if not bit(board, x, y):
                    err("cell ({},{}) is covered (empty below a filled cell)".format(x, y))
                    break

        # --- garbage block ----------------------------------------------
        holes = []
        for y in range(garbage):
            empties = [x for x in range(WIDTH) if not bit(board, x, y)]
            if len(empties) != 1:
                err("garbage row {} has {} empty cells, need exactly 1".format(y, len(empties)))
                holes.append(None)
            else:
                holes.append(empties[0])
                if empties[0] not in well:
                    err("garbage row {} hole column {} is outside the well".format(y, empties[0]))
        if garbage:
            garbage_hist[garbage] += 1
            valid_holes = [h for h in holes if h is not None]
            if len(valid_holes) == garbage and len(set(valid_holes)) == 1:
                hole_shared_boards += 1
            for a, b in zip(holes, holes[1:]):
                if a is not None and b is not None:
                    hole_pairs_total += 1
                    if a == b:
                        hole_shared_pairs += 1

        # --- side stacks -------------------------------------------------
        side_cols = [x for x in range(WIDTH) if x not in well]
        side_h = {}
        for x in side_cols:
            height = tops[x] + 1          # solid columns, checked above
            if sum(bit(board, x, y) for y in range(MAX_HEIGHT)) != height:
                err("side column {} is not solid".format(x))
            above = height - garbage
            if not 1 <= above <= 20:
                err("side column {} has {} rows above garbage, need 6..14".format(x, above))
            side_h[x] = above

        for group in SIDE_GROUPS[well]:
            for x, y in zip(group, group[1:]):
                if abs(side_h.get(x, 0) - side_h.get(y, 0)) > 2:
                    err("side columns {} and {} differ by more than 2".format(x, y))

        if side_h:
            observed_side_h = max(side_h.values())
            min_side_h = min(min_side_h, observed_side_h)
            max_side_h = max(max_side_h, observed_side_h)
            if meta_side_h != observed_side_h:
                err("meta side_h={} but observed {}".format(meta_side_h, observed_side_h))
            if not 1 <= meta_side_h <= 20:
                err("meta side_h={} outside 6..14".format(meta_side_h))

        # --- seed --------------------------------------------------------
        seed_cells = []
        for x in well:
            for y in range(garbage, MAX_HEIGHT):
                if bit(board, x, y):
                    seed_cells.append((x, y))
        for x, y in seed_cells:
            if y > garbage + 1:
                err("seed cell ({},{}) is above the bottom two well rows".format(x, y))
        count = len(seed_cells)
        seed_counts[seed_kind] += 1
        if SEED_CELLS[seed_kind] != count:
            err("seed={} needs {} cells, found {}".format(seed_kind, SEED_CELLS[seed_kind], count))
        for x, y in seed_cells:
            if y > 0 and not bit(board, x, y - 1):
                err("seed cell ({},{}) floats".format(x, y))

    # --- summary ---------------------------------------------------------
    if errors:
        print("FAIL: {} problem(s)".format(len(errors)))
        for line in errors[:20]:
            print("  " + line)
        if len(errors) > 20:
            print("  ... and {} more".format(len(errors) - 20))
        return 1

    total = len(boards)
    print("boards: {}".format(total))

    parts = []
    for name in ("middle", "left", "right"):
        c = well_counts[name]
        parts.append("{}={} ({:.1f}%)".format(name, c, 100.0 * c / total))
    print("wells: " + ", ".join(parts))

    parts = []
    for name in ("3", "4", "none"):
        c = seed_counts[name]
        parts.append("{}={} ({:.1f}%)".format(name, c, 100.0 * c / total))
    print("seeds: " + ", ".join(parts))

    garbage_boards = sum(garbage_hist.values())
    print("garbage: {} boards ({:.1f}%), rows 1..6: {}".format(
        garbage_boards, 100.0 * garbage_boards / total,
        ", ".join("{}={}".format(k, garbage_hist[k]) for k in range(1, 7))))

    print("side_h (above garbage): {}..{}".format(min_side_h, max_side_h))
    print("max stack height: {}".format(max_stack))
    if garbage_boards:
        print("garbage hole column shared by every row: {}/{} boards".format(
            hole_shared_boards, garbage_boards))
    if hole_pairs_total:
        print("consecutive garbage-row hole pairs shared: {}/{} ({:.1f}%)".format(
            hole_shared_pairs, hole_pairs_total,
            100.0 * hole_shared_pairs / hole_pairs_total))

    print("OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
