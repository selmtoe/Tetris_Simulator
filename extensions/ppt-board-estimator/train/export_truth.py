"""ブラウザ検証用: 試す時刻と正解盤面を JSON に書き出す。"""
import glob, json, os, random, sys

BATCH, OUT, N = sys.argv[1], sys.argv[2], int(sys.argv[3])
SEED = int(sys.argv[4]) if len(sys.argv) > 4 else 5
TAIL = 5
random.seed(SEED)


def truth_rows(text):
    if '.' in text:
        head, cells = text.split('.', 1)
        empty = int(head, 36)
    else:
        empty, cells = (40, '') if not text else (0, text)
    rows = ['_' * 10] * empty + [cells[i:i + 10] for i in range(0, len(cells), 10)]
    rows = [r for r in rows if '_' in r]
    rows = rows[-40:] if len(rows) >= 40 else ['_' * 10] * (40 - len(rows)) + rows
    return rows[20:]


samples = {'random': [], 'clear-end': []}
for auto in glob.glob(os.path.join(glob.escape(BATCH), 'match_*', 'autosave', 'latest_editing_autosave.v2.json')):
    d = json.load(open(auto, encoding='utf-8'))
    if d.get('recoveryQuality', {}).get('suspicious'):
        continue
    start = d['session']['sourceStartSeconds']
    for side, key in ((1, 'p1'), (2, 'p2')):
        rows = d['labels'][key][:-TAIL]
        for i in range(1, len(rows) - 1):
            a, b = rows[i][0] / 1000, rows[i][1] / 1000
            if a < 7 or b - a < 0.1:
                continue
            later = [truth_rows(r[12]) for r in rows[i + 1:i + 4]]
            item = {'side': side, 'phaseStart': start + a, 'truth': truth_rows(rows[i][12]), 'later': later}
            samples['random'].append(dict(item, kind='random', t=start + random.uniform(a, b)))
            if isinstance(rows[i + 1][7], list) and rows[i + 1][7][4]:
                samples['clear-end'].append(dict(item, kind='clear-end', t=start + max(a, b - random.uniform(0.05, 0.6))))
chosen = random.sample(samples['random'], N) + random.sample(samples['clear-end'], N)
chosen.sort(key=lambda s: s['t'])
json.dump(chosen, open(OUT, 'w', encoding='utf-8'))
print(len(chosen), 'samples')
