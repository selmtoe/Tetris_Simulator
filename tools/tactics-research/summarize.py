"""acc.json → results.md（仮説ごとの表）。"""
from __future__ import annotations
import json, math, statistics as S
from collections import defaultdict
import common as C

acc = json.load(open(C.HERE / 'acc.json', encoding='utf-8'))
out = []
def P(*a): out.append(' '.join(str(x) for x in a))
def pct(a, b): return f"{100.0 * a / b:.1f}%" if b else '-'
def m(x): return f"{S.fmean(x):.2f}" if x else '-'
def table(head, rows):
    P('| ' + ' | '.join(head) + ' |'); P('|' + '---|' * len(head))
    for r in rows: P('| ' + ' | '.join(str(c) for c in r) + ' |')
    P('')
def wilson(k, n):
    if not n: return '-'
    p = k / n; z = 1.96; d = 1 + z * z / n
    c = (p + z * z / (2 * n)) / d; h = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n)) / d
    return f"{100*p:.1f}% ({100*(c-h):.0f}-{100*(c+h):.0f})"

# ---------------- H1
P('## H1 両者のブロック数の合計と決着'); P('')
h1 = acc['h1']
buckets = [(0, 100), (100, 150), (150, 200), (200, 250), (250, 300), (300, 999)]
rows = []
for lo, hi in buckets:
    sel = [x for x in h1 if lo <= x[0] < hi]
    end10 = sum(1 for x in sel if x[1] <= 10)
    rows.append((f"{lo}-{hi}", len(sel), pct(end10, len(sel))))
table(['合計ブロック数（両盤面+待ちおじゃま×9）', '手数', '10秒以内に決着'], rows)
rows = []
for lo, hi in [(0, 5), (5, 10), (10, 20), (20, 40), (40, 80), (80, 9999)]:
    sel = [x[0] for x in h1 if lo <= x[1] < hi]
    rows.append((f"決着の{lo}-{hi}秒前", len(sel), m(sel)))
table(['時点', '手数', '合計ブロック数の平均'], rows)
rows = []
for lo, hi in [(0, 20), (20, 40), (40, 60), (60, 90), (90, 120), (120, 9999)]:
    sel = [x[0] for x in h1 if lo <= x[2] < hi]
    rows.append((f"試合開始{lo}-{hi}秒", len(sel), m(sel)))
table(['時点', '手数', '合計ブロック数の平均'], rows)

# ---------------- H2
P('## H2 相殺外し: 送った火力が相手の盤面まで届いた割合'); P('')
h2 = acc['h2']
def recv_rate(sel):
    p = sum(x['passed'] for x in sel); r = sum(x['passed'] * x['recvFrac'] for x in sel)
    return pct(r, p), p
rows = [('全部', *recv_rate(h2)[::-1])]
for name, f in [('相手が直前3秒以内に撃っていない', lambda x: not x['recent']),
                ('相手が直前3秒以内に撃った', lambda x: x['recent'])]:
    sel = [x for x in h2 if f(x)]; r, p = recv_rate(sel); rows.append((name, p, r))
for lo, hi in [(0, 500), (500, 1000), (1000, 2000), (2000, 3000)]:
    sel = [x for x in h2 if x['sinceOpp'] is not None and lo <= x['sinceOpp'] < hi]
    r, p = recv_rate(sel); rows.append((f"相手が撃ってから{lo/1000:.1f}-{hi/1000:.1f}秒後", p, r))
table(['撃ったタイミング', '送った段数（相殺後）', '届いた割合'], rows)
rows = []
for d in range(0, 6):
    sel = [x for x in h2 if (x['dist'] if x['dist'] < 5 else 5) == d]
    r, p = recv_rate(sel); rows.append((('ネクストにI/Tなし' if d == 5 else f"相手のI/Tがネクスト{d+1}番目"), p, r))
for flag in (True, False):
    sel = [x for x in h2 if x['holdIT'] == flag]; r, p = recv_rate(sel)
    rows.append((f"相手のHOLDがI/T: {'はい' if flag else 'いいえ'}", p, r))
table(['撃った時の相手（凝視）', '送った段数', '届いた割合'], rows)
rows = []
for lo, hi in [(1, 2), (2, 4), (4, 6), (6, 9), (9, 99)]:
    sel = [x for x in h2 if lo <= x['passed'] < hi]; r, p = recv_rate(sel)
    rows.append((f"{lo}-{hi-1}段", len(sel), r))
table(['1回で送った段数（相殺後）', '回数', '届いた割合'], rows)
# 勝敗との関係（同じ試合の勝者と敗者を比べる）
hm = acc['h2match']
bym = defaultdict(dict)
for i in range(0, len(hm) - 1, 2):
    a, b = hm[i], hm[i + 1]
    if a['passRate'] is None or b['passRate'] is None: continue
    w, l = (a, b) if a['win'] else (b, a)
    bym[i] = (w, l)
pairs = list(bym.values())
hi_win = sum(1 for w, l in pairs if w['passRate'] > l['passRate'])
eq = sum(1 for w, l in pairs if w['passRate'] == l['passRate'])
P(f"- 同じ試合で、勝った側の「届いた割合」が負けた側より高い: {pct(hi_win, len(pairs))}（同じ {pct(eq, len(pairs))}、{len(pairs)} 試合）")
P(f"- 届いた割合の平均: 勝者 {m([w['passRate'] for w, l in pairs])} / 敗者 {m([l['passRate'] for w, l in pairs])}")
lw = sum(1 for w, l in pairs if w['landed'] > l['landed'])
P(f"- 相手の盤面に届いた段数が多い側が勝つ: {pct(lw, len(pairs))}")
sw = sum(1 for w, l in pairs if w['sent'] > l['sent'])
P(f"- 送った火力（相殺前）が多い側が勝つ: {pct(sw, len(pairs))}"); P('')

# ---------------- H4
P('## H4 まとめて受けると直列、バラバラに受けると穴バラ'); P('')
rows = []
for r in (1, 2, 3, 4, 5, 6, 8, 10):
    sel = [x for x in acc['h4chunk'] if x['rows'] == r]
    if sel: rows.append((r, len(sel), pct(sum(1 for x in sel if x['distinct'] == 1), len(sel)), m([x['distinct'] for x in sel])))
table(['1つの火力をまとめて受けた段数', '回数', '穴が全部同じ列', '穴の列の数（平均）'], rows)
rows = []
for r in (2, 3, 4, 5, 6, 8, 10):
    sel = [x for x in acc['h4'] if x['rows'] == r]
    if sel: rows.append((r, len(sel), pct(sum(1 for x in sel if x['distinct'] == 1), len(sel)), m([x['changes'] for x in sel])))
table(['1回のせり上がりの段数（複数の火力を含む）', '回数', '穴が全部同じ列', '列の変わり目（平均）'], rows)

# ---------------- H5
P('## H5 穴バラと火力効率（盤面の下のおじゃまが4段以上あるとき、その後20手）'); P('')
rows = []
for name, lo, hi in [('直列（変わり目0）', 0, 0.001), ('少し', 0.001, 0.34), ('中くらい', 0.34, 0.67), ('穴バラ', 0.67, 1.01)]:
    sel = [x for x in acc['h5'] if lo <= x['rate'] < hi]
    L = sum(x['lines'] for x in sel); Atk = sum(x['atk'] for x in sel); T = sum(x['dt'] for x in sel)
    rows.append((name, len(sel), f"{Atk / L:.2f}" if L else '-', f"{60 * Atk / T:.1f}" if T else '-', f"{L / max(1, len(sel)):.1f}"))
table(['下のおじゃまの穴の並び', '場面数', '火力効率（火力÷消した段）', 'その間のAPM', '20手で消した段'], rows)

# ---------------- H6
P('## H6 REN（3手以上続けて消した連鎖）'); P('')
h6 = acc['h6']
apm = S.median([x['apm'] for x in acc['apm']])
rate = apm / 60
P(f"- 比較に使う「普通の火力ペース」: 全プレイヤーの APM の中央値 {apm:.1f}（1秒あたり {rate:.2f} 段、REN・パフェ込み、パフェ除く）"); P('')
rows = []
for L in range(3, 16):
    sel = [x for x in h6 if (x['len'] == L if L < 15 else x['len'] >= 15)]
    if not sel: continue
    atk = [x['atk'] for x in sel]; lines = sum(x['lines'] for x in sel)
    tot = [x['buildSec'] + x['fireSec'] for x in sel]
    beat = sum(1 for x in sel if x['atk'] > rate * (x['buildSec'] + x['fireSec']))
    rows.append((f"{L}{'+' if L == 15 else ''}", len(sel), m(atk), f"{sum(atk) / lines:.2f}", m([x['buildSec'] for x in sel]),
                 m([x['fireSec'] for x in sel]), m(tot), pct(beat, len(sel)),
                 pct(sum(1 for x in sel if x['finish']), len(sel))))
table(['消した手数', '回数', '火力（平均）', '火力効率', '貯め（前回の消しから, 秒）', '発火の長さ(秒)',
       '合計(秒)', '同じ時間の普通ペースを上回った', '15秒以内に相手が終わった'], rows)

# 損益分岐: 消した手数ごとの「火力 − 普通ペース×(貯め+発火)」
rows = []
for L in range(3, 16):
    sel = [x for x in h6 if (x['len'] == L if L < 15 else x['len'] >= 15)]
    if not sel: continue
    gain = [x['atk'] - rate * (x['buildSec'] + x['fireSec']) for x in sel]
    rows.append((f"{L}{'+' if L == 15 else ''}", f"{S.median(gain):+.1f}", f"{S.fmean(gain):+.1f}"))
table(['消した手数', '得（中央値, 段）', '得（平均, 段）'], rows)

# ---------------- H7
P('## H7 RENを組むときの相手の状態（5手以上続いた連鎖）'); P('')
big = [x for x in h6 if x['len'] >= 5 and x['win'] is not None]
rows = []
for name, f in [('相手のネクスト+HOLDに I/T 0-1個', lambda x: x['oIT'] <= 1), ('2個', lambda x: x['oIT'] == 2),
                ('3個以上', lambda x: x['oIT'] >= 3),
                ('相手がB2B中', lambda x: x['oB2B']), ('相手がB2Bなし', lambda x: not x['oB2B']),
                ('相手の盤面の高さ 0-7', lambda x: (x['oMaxh'] or 0) <= 7), ('8-11', lambda x: 8 <= (x['oMaxh'] or 0) <= 11),
                ('12以上', lambda x: (x['oMaxh'] or 0) >= 12),
                ('相手に自分の火力が届く前（待ち）あり', lambda x: x['oIn'] > 0), ('なし', lambda x: x['oIn'] == 0),
                ('自分に届く前のおじゃまあり', lambda x: x['inBefore'] > 0)]:
    sel = [x for x in big if f(x)]
    rows.append((name, len(sel), wilson(sum(1 for x in sel if x['win']), len(sel)),
                 pct(sum(1 for x in sel if x['finish']), len(sel)), m([x['atk'] for x in sel])))
table(['REN開始時の相手', '回数', 'その試合に勝った（95%の幅）', '15秒以内に相手が終わった', '火力（平均）'], rows)

# ---------------- 消し方ごとの時間
P('## 消し方ごとの1手の時間と火力'); P('')
by = defaultdict(list)
for kind, dt, a, l in acc['kind']:
    by[kind].append((dt, a, l))
rows = []
for kind in ['none', 'L1', 'L2', 'L3', 'L4', 'TS1', 'TS2', 'TS3', 'TSM1', 'TSM2', 'PC']:
    v = by.get(kind) or []
    if not v: continue
    rows.append((kind, len(v), f"{S.median([x[0] for x in v]):.2f}", m([x[1] for x in v]),
                 f"{sum(x[1] for x in v) / sum(x[0] for x in v):.2f}"))
table(['消し方（none=消さずに置いた）', '手数', '前の手からの時間（中央値, 秒）', '火力（平均、B2B・REN込み）', '火力÷時間'], rows)
(C.HERE / 'results.md').write_text('\n'.join(out), encoding='utf-8')
print('\n'.join(out)[:3000])
