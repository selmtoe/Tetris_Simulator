"""従来の組み立て（ビームサーチ）と、操作モデル入りの組み立てを、同じ乱れた読み取りで比べる。

1) make:   学習に使っていない動画の読み取りに、乱れを混ぜたベンチ入力を作る
   py -3.11 bench_queue.py make <data.npz> <out_dir> [--seeds 3] [--strengths 0,0.5,1,1.5]
2) エンジン: <exe> --queue-bench <out_dir>/input.txt <result.txt> <settings.ini>
   （TR_EVENT_MODEL / TR_EVENT_MODEL_WEIGHT で新旧を切り替える）
3) score:  py -3.11 bench_queue.py score <out_dir> <result_old.txt> <result_new.txt>
   正解 = 乱れなし（強さ 0）を従来の組み立てで解いた手順。
"""
from __future__ import annotations
import json, random, sys
from pathlib import Path
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from train_events import corrupt, UNK  # noqa: E402

CH = '-IJLOSTZ'
VAL = ['YkPw_o7t6no', 'Z9Hj6ud7rzk', 'capqf_enmGk', 'e229I2aRf1A', 'fKjXe6O-Ur8',
       'video-51a614c9a6534345', 'video-9e1345b03b7b43a3', 'video-c193fa3d2c3c4417']


def rows(obs, flag, dt, rng):
    t = np.cumsum(dt.astype(np.int64)) / 1000.0
    out = []
    for i in range(len(obs)):
        h = obs[i, 1]
        hu = int(flag[i, 0])
        if h == UNK:                 # HOLD が読めない: 空として読み、不明の印
            h, hu = 0, 1
        nx = ''
        nu = ''
        for s in range(5):
            c = obs[i, 2 + s]
            u = int(flag[i, 1 + s])
            if c == UNK:             # NEXT が読めない: 何かのミノに読むが、不明の印
                c, u = rng.randint(1, 7), 1
            nx += CH[c]
            nu += str(u)
        out.append(f'{t[i]:.3f} {CH[h]} {nx} {hu} {nu}')
    return out


def make(src, dst, seeds, strengths):
    z = np.load(src)
    d = {k: z[k] for k in z.files}      # 一度だけ展開する（毎回読むと非常に遅い）
    dst.mkdir(parents=True, exist_ok=True)
    starts, meta = d['starts'], d['meta']
    cases = []
    with open(dst / 'input.txt', 'w', encoding='ascii', newline='\n') as f:
        for k, m in enumerate(meta):
            vid = str(m).split('|')[0]
            if vid not in VAL:
                continue
            a, b = int(starts[k]), int(starts[k + 1])
            for st in strengths:
                for seed in (range(seeds) if st > 0 else [0]):
                    rng = random.Random(hash((k, st, seed)) & 0xffffffff)
                    obs, flag, dt = d['obs'][a:b].copy(), d['flag'][a:b].copy(), d['dt'][a:b].copy()
                    if st > 0:
                        obs, flag, dt, _, _ = corrupt(obs, flag, dt, d['lock'][a:b].copy(), d['hold'][a:b].copy(), rng, st)
                    cid = f'{m}|{st}|{seed}'
                    f.write(f'CASE {cid}\n')
                    f.write('\n'.join(rows(obs, flag, dt, rng)) + '\nEND\n')
                    cases.append(cid)
    (dst / 'cases.json').write_text(json.dumps(cases), encoding='utf-8')
    print('cases', len(cases), 'sequences', len({c.rsplit('|', 2)[0] for c in cases}))


def load(path):
    res = {}
    lines = Path(path).read_text(encoding='ascii').splitlines()
    for i in range(0, len(lines) - 1, 2):
        cid = lines[i].split(' ', 2)[1]
        res[cid] = lines[i + 1].split()
    return res


def edit(a, b):
    prev = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        cur = [i]
        for j, y in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (x != y)))
        prev = cur
    return prev[-1]


def score(dst, old_path, new_path):
    old, new = load(old_path), load(new_path)
    truth = {c.rsplit('|', 2)[0]: v for c, v in old.items() if float(c.rsplit('|', 2)[1]) == 0}
    clean_new = {c.rsplit('|', 2)[0]: v for c, v in new.items() if float(c.rsplit('|', 2)[1]) == 0}
    same_clean = sum(clean_new.get(k) == v for k, v in truth.items())
    print(f'乱れなし: 新しい組み立てが従来と同じ手順 {same_clean}/{len(truth)}')
    table = {}
    for name, res in (('old', old), ('new', new)):
        for cid, toks in res.items():
            seq, st, _ = cid.rsplit('|', 2)
            if float(st) == 0 or seq not in truth:
                continue
            ref = truth[seq]
            e = edit(toks, ref)
            r = table.setdefault((st, name), [0, 0, 0, 0])
            r[0] += 1; r[1] += (e == 0); r[2] += e; r[3] += len(ref)
    print('強さ  手法  件数  手順が完全に一致  手ごとの一致率')
    for (st, name), (n, exact, e, L) in sorted(table.items()):
        print(f'{st:>4}  {name:>4}  {n:5d}  {exact / n * 100:6.1f}%          {100 - e / L * 100:6.2f}%')
    (Path(dst) / 'score.json').write_text(json.dumps({f'{k[0]}|{k[1]}': v for k, v in table.items()}), encoding='utf-8')


if __name__ == '__main__':
    if sys.argv[1] == 'make':
        args = sys.argv[2:]
        seeds = int(args[args.index('--seeds') + 1]) if '--seeds' in args else 3
        strengths = [float(x) for x in args[args.index('--strengths') + 1].split(',')] if '--strengths' in args else [0, 0.5, 1, 1.5]
        make(Path(args[0]), Path(args[1]), seeds, strengths)
    else:
        score(Path(sys.argv[2]), sys.argv[3], sys.argv[4])
