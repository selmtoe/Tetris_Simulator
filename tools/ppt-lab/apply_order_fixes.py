"""火力の照合で見つけた「置く順番の入れ替え」を、解析結果（autosave の labels）に書き込む道具。

使い方:
    py -3.11 tools/ppt-lab/apply_order_fixes.py <修正一覧.json>            # 試すだけ（何も書き換えない）
    py -3.11 tools/ppt-lab/apply_order_fixes.py <修正一覧.json> --apply    # 書き換える（先にバックアップ）

修正一覧.json の形（attack-repair-candidates.md を作るときに一緒に出す）:
    [{"autosave": "<latest_editing_autosave.v2.json のパス>",
      "side": "p1",
      "ops": [[53, [0, 1, 0]]]}]
    ops: [i, [k, ...]] は「i 番目の手から、隣どうしの入れ替えを i+k の位置で順に行う」。
    手の番号は、置いた手（place / place_skipped / spawn_skipped / end）だけを数えた 0 始まりの番号。

書き換えるもの（labels の各手）:
    - 設置情報 [ミノ, x, y, 回転, 消した段数, 回転フラグ] のミノ・位置・消した段数
    - 置いた直後の盤面（fullBoard）と、消去・せり上がり後の盤面（board）
    - 受けたおじゃま・時刻・操作中/HOLD/NEXT・動画から読んだ盤面（observed）は、その時刻の観測なので変えない

書き換えないもの:
    - simulator/*_recovered.json（盤面ビューワー用）と URL。必要なら、書き換えたあとに解析をやり直すか、
      レビュー画面（TetrisVideoRecovery_review.exe）で保存し直して作り直すこと。

安全のため:
    - 入れ替えた結果の最終盤面が元と一致し、どの手も出現位置から届く（合法手）ときだけ書き換える。
    - 書き換える前に、試合フォルダの autosave を backups/order-fixes/<日時>/ に丸ごとコピーする。
"""
from __future__ import annotations

import json
import shutil
import sys
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
import attack as A  # noqa: E402
import replay_validator as V  # noqa: E402

EMPTY = '_'
BACKUP_ROOT = HERE.parent.parent / 'backups' / 'order-fixes'


def encode_board(rows: list[str]) -> str:
    """40 段の行 → '11._L___...'（上の空き段数を 36 進数で）。全部空なら ''。"""
    empty = 0
    while empty < len(rows) and rows[empty] == EMPTY * 10:
        empty += 1
    if empty == len(rows):
        return ''
    digits = '0123456789abcdefghijklmnopqrstuvwxyz'
    n, text = empty, ''
    while True:
        text = digits[n % 36] + text
        n //= 36
        if not n:
            break
    return text + '.' + ''.join(rows[empty:])


def place(grid, cells, piece):
    for x, y in cells:
        if not (0 <= x < 10 and 0 <= y < 40) or grid[y][x] != EMPTY:
            return None
    g = [row[:] for row in grid]
    for x, y in cells:
        g[y][x] = piece
    if not any(y == 39 or (g[y + 1][x] != EMPTY and (x, y + 1) not in cells) for x, y in cells):
        return None
    full = [y for y in range(40) if EMPTY not in g[y]]
    kept = [g[y] for y in range(40) if y not in full]
    return g, [[EMPTY] * 10 for _ in full] + kept, full


def cleared_map(full):
    return {r: (None if r in full else r + sum(1 for c in full if c > r)) for r in range(40)}


def slots_of(rows):
    """置いた手ごとの情報（元の順）。row は labels の行そのもの。"""
    out, before = [], [EMPTY * 10] * 40
    for index, e in enumerate(rows):
        if (not isinstance(e, list) or len(e) < 13 or e[3] not in A.PLACED_ACTIONS
                or not isinstance(e[7], list) or not e[7][0] or e[7][0] not in 'IOTLJSZ'):
            continue
        placed, after = A.decode_board(e[12]), A.decode_board(e[11])
        g = int(e[6][0]) if isinstance(e[6], list) and e[6] and isinstance(e[6][0], (int, float)) else 0
        cells, ok = [], placed is not None and after is not None
        if ok:
            cells = [(x, y) for y in range(40) for x in range(10) if before[y][x] == EMPTY and placed[y][x] != EMPTY]
            ok = len(cells) == 4
        out.append({'row': index, 'piece': e[7][0], 'cells': cells, 'g': g, 'ok': ok,
                    'grows': [list(r) for r in after[40 - g:]] if (after is not None and g) else [],
                    'before': before, 'placement': list(e[7])})
        if after is not None:
            before = after
    return out


def swap(slots, i):
    """i と i+1 を入れ替えた列（無効なら None）。'placement' の位置もずらす。"""
    a, b = slots[i], slots[i + 1]
    if not (a['ok'] and b['ok']):
        return None
    S = [list(r) for r in a['before']]
    r1 = place(S, a['cells'], a['piece'])
    if r1 is None:
        return None
    S1 = r1[1][a['g']:] + [r[:] for r in a['grows']] if a['g'] else r1[1]
    r2 = place(S1, b['cells'], b['piece'])
    if r2 is None:
        return None
    S2 = r2[1][b['g']:] + [r[:] for r in b['grows']] if b['g'] else r2[1]
    inv = {v: k for k, v in cleared_map(r1[2]).items() if v is not None}
    bc = []
    for x, y in b['cells']:
        if y + a['g'] not in inv:
            return None
        bc.append((x, inv[y + a['g']]))
    if frozenset(bc) not in V.reachable_locks([''.join(r) for r in S], b['piece']):
        return None
    t1 = place(S, bc, b['piece'])
    if t1 is None:
        return None
    T1 = t1[1][a['g']:] + [r[:] for r in a['grows']] if a['g'] else t1[1]
    fwd = cleared_map(t1[2])
    ac = []
    for x, y in a['cells']:
        if fwd[y] is None:
            return None
        ac.append((x, fwd[y] - a['g']))
    if frozenset(ac) not in V.reachable_locks([''.join(r) for r in T1], a['piece']):
        return None
    t2 = place(T1, ac, a['piece'])
    if t2 is None:
        return None
    T2 = t2[1][b['g']:] + [r[:] for r in b['grows']] if b['g'] else t2[1]
    if T2 != S2:
        return None

    def moved(slot, cells, old_cells):
        dys = {ny - oy for (nx, ny), (ox, oy) in zip(sorted(cells), sorted(old_cells))}
        if len(dys) != 1:
            return None
        p = list(slot['placement'])
        p[2] = int(p[2]) + dys.pop()
        return p

    pb, pa = moved(b, bc, b['cells']), moved(a, ac, a['cells'])
    if pb is None or pa is None:
        return None
    na = dict(a, piece=b['piece'], cells=bc, placement=pb, before=[''.join(r) for r in S])
    nb = dict(b, piece=a['piece'], cells=ac, placement=pa, before=[''.join(r) for r in T1])
    out = list(slots)
    out[i], out[i + 1] = na, nb
    return out


def rewritten_rows(rows, slots):
    """並べ替えた手の列から、labels の行を作り直す（各手の行の位置＝時刻は元のまま）。"""
    rows = [list(e) if isinstance(e, list) else e for e in rows]
    grid = None
    for s in slots:
        before = [list(r) for r in s['before']] if grid is None else grid
        result = place(before, s['cells'], s['piece'])
        if result is None:
            raise ValueError('並べ替えた手が置けません（行 %d）' % s['row'])
        full_board, cleared, full = result
        after = cleared[s['g']:] + [r[:] for r in s['grows']] if s['g'] else cleared
        e = rows[s['row']]
        placement = list(s['placement'])
        placement[0] = s['piece']
        placement[4] = len(full)
        e[7] = placement
        e[12] = encode_board([''.join(r) for r in full_board])
        e[11] = encode_board([''.join(r) for r in after])
        grid = after
    return rows


def main(argv):
    if not argv or argv[0] in ('-h', '--help'):
        print(__doc__)
        return 0
    fixes = json.loads(Path(argv[0]).read_text(encoding='utf-8'))
    apply = '--apply' in argv
    stamp = datetime.now().strftime('%Y%m%d-%H%M%S')
    done = 0
    for fix in fixes:
        path = Path(fix['autosave'])
        payload = json.loads(path.read_text(encoding='utf-8'))
        side = fix['side']
        rows = payload['labels'][side]
        slots = slots_of(rows)
        for start, ops in fix['ops']:
            for k in ops:
                slots = swap(slots, start + k)
                if slots is None:
                    break
            if slots is None:
                break
        if slots is None:
            print('NG（合法な入れ替えになりません）', path)
            continue
        new_rows = rewritten_rows(rows, slots)
        before_check = A.resolve_match(payload['labels'])['check']['unexplained']
        trial = dict(payload['labels'])
        trial[side] = new_rows
        after_check = A.resolve_match(trial)['check']['unexplained']
        print(('書き換え' if apply else '試算'), path.parent.parent.name, side,
              '矛盾の段数', before_check, '->', after_check)
        if apply:
            backup = BACKUP_ROOT / stamp / path.parent.parent.parent.name / path.parent.parent.name
            backup.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, backup / path.name)
            payload['labels'][side] = new_rows
            tmp = path.with_suffix('.tmp')
            tmp.write_text(json.dumps(payload, ensure_ascii=False, separators=(',', ':')), encoding='utf-8')
            tmp.replace(path)
        done += 1
    print('対象', len(fixes), '件のうち', done, '件', '書き換えました' if apply else '試算しました（--apply で書き換え）')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
