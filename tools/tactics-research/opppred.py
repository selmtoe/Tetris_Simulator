"""実験 3: 相手の次の攻撃（いつ・何段）を、その人の盤面・ネクストからどこまで予測できるか（AI 設計 第 3 版 §11.4）。

局面（置いた直後）ごとに、その後 1 秒・2 秒で出した火力を当てる。動画単位で 2 割を確認用にする。
特徴: 積み込み特徴、REN 計算機（見えている 5 個）、次の 1 手で出せる最大火力、来ているおじゃま、直近の手の速さなど。
scratch/research/ にコピーして実行する。"""
import gzip, json, random
import numpy as np, torch
from concurrent.futures import ProcessPoolExecutor
import common as C, rencalc as R, stackfeat as SF

SAMPLE = 0.12
LINE_ATK = [0, 0, 1, 2, 4]


def best_now(board, nxt, hold, ren):
    """次の 1 手（HOLD 込み）で出せる最大火力（回し入れ・T スピン無し）。"""
    best = 0
    for p in {nxt[:1], hold or nxt[1:2]}:
        if not p:
            continue
        for nb, lines in R.placements(board, p):
            if lines:
                best = max(best, LINE_ATK[lines] + R.REN_BONUS[min(ren + 1, 13)])
    return best


def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    rnd = random.Random(path.name)
    out = []
    for s in ('p1', 'p2'):
        mv = d['sides'][s]
        last = C.last_index(mv)
        last_fire = 0
        for n in range(3, last - 10):
            if mv[n]['attack'] > 0:
                last_fire = mv[n]['t']
            if rnd.random() > SAMPLE:
                continue
            rows = C.board_rows(mv[n]['board'])
            if rows is None:
                continue
            t0 = mv[n]['t']
            fut = [m for m in mv[n + 1:n + 30] if m['t'] - t0 <= 3000]
            if not fut or mv[min(n + 29, len(mv) - 1)]['t'] - t0 < 3000:
                continue
            a1 = sum(m['attack'] for m in fut if m['t'] - t0 <= 1000)
            a2 = sum(m['attack'] for m in fut if m['t'] - t0 <= 2000)
            nf = next((m['t'] - t0 for m in fut if m['attack'] > 0), 3500)
            b = R.to_bits(rows)
            q = (mv[n]['next'] or '')[:5]
            ren = max(mv[n]['ren'], -1)
            nren, aren = R.max_ren(b, q, mv[n]['hold'], ren)
            now = best_now(b, q, mv[n]['hold'], ren)
            pf = SF.plan_features(rows)
            pace = (t0 - mv[n - 3]['t']) / 3
            x = pf + [nren, aren, now, mv[n]['inBefore'], ren, float(mv[n]['b2b']), q.count('I'), q.count('T'),
                      float(mv[n]['hold'] == 'I'), float(mv[n]['hold'] == 'T'), min(t0 - last_fire, 20000) / 1000, pace / 1000,
                      float(mv[n]['lines'] > 0)]
            out.append((d['video'], x, a1, a2, nf))
    return out


if __name__ == '__main__':
    O = []
    with ProcessPoolExecutor(16) as pool:
        for o in pool.map(one, sorted(C.MOVES.glob('*.json.gz')), chunksize=8):
            O += o
    G = np.array([o[0] for o in O]); X = np.array([o[1] for o in O], np.float32)
    A1 = np.array([o[2] for o in O], np.float32); A2 = np.array([o[3] for o in O], np.float32)
    NF = np.array([o[4] for o in O], np.float32)
    random.seed(0); torch.manual_seed(0); torch.set_num_threads(16)
    vids = sorted(set(G.tolist())); random.shuffle(vids); ev_v = set(vids[:len(vids) // 5])
    ev = np.array([g in ev_v for g in G]); tr = ~ev

    def auc(p, lab):
        o = np.argsort(p); r = np.empty(len(p)); r[o] = np.arange(len(p))
        pos = lab; n1, n0 = pos.sum(), (~pos).sum()
        return (r[pos].sum() - n1 * (n1 - 1) / 2) / (n1 * n0)

    def r2(p, y): return 1 - ((p - y) ** 2).sum() / ((y - y.mean()) ** 2).sum()

    def mlp(Xa, y, cls):
        mu, sd = Xa[tr].mean(0), Xa[tr].std(0) + 1e-6
        Z = torch.tensor((Xa - mu) / sd); yt = torch.tensor(y)
        net = torch.nn.Sequential(torch.nn.Linear(Z.shape[1], 64), torch.nn.ReLU(), torch.nn.Linear(64, 32), torch.nn.ReLU(), torch.nn.Linear(32, 1))
        opt = torch.optim.Adam(net.parameters(), 1e-3); idx = np.where(tr)[0]
        for ep in range(8):
            np.random.shuffle(idx)
            for k in range(0, len(idx), 512):
                i = torch.tensor(idx[k:k + 512]); o = net(Z[i]).squeeze(1)
                loss = torch.nn.functional.binary_cross_entropy_with_logits(o, yt[i]) if cls else ((o - yt[i]) ** 2).mean()
                opt.zero_grad(); loss.backward(); opt.step()
        with torch.no_grad():
            return net(Z[torch.tensor(np.where(ev)[0])]).squeeze(1).numpy()

    L = [f'## 実験 3: 相手の次の攻撃を予測できるか（人間、{len(X)} 局面、確認用 {int(ev.sum())}）', '',
         f'- 1 秒以内に撃つ割合 {np.mean(A1 > 0) * 100:.1f}%、2 秒以内 {np.mean(A2 > 0) * 100:.1f}%、2 秒以内の火力の平均 {A2.mean():.2f}', '',
         '| 予測に使うもの | 1 秒以内に撃つか（AUC） | 2 秒以内の火力（R²） |', '|---|---|---|']
    names = SF.NAMES + ['nren', 'aren', 'now', 'incoming', 'ren', 'b2b', 'nI', 'nT', 'holdI', 'holdT', 'since_fire', 'pace', 'cleared']
    j = {nm: k for k, nm in enumerate(names)}
    simple = {'次の 1 手で出せる最大火力だけ': [j['now']],
              'REN 計算機（見えている 5 個）だけ': [j['nren'], j['aren']],
              '最大火力 + REN 計算機 + 今 REN 中か': [j['now'], j['nren'], j['aren'], j['ren'], j['cleared']],
              '全部（積み込み特徴・来ているおじゃま・速さなど）': list(range(len(names)))}
    for nm, cols in simple.items():
        p1 = mlp(X[:, cols], (A1 > 0).astype(np.float32), True)
        p2 = mlp(X[:, cols], A2, False)
        L.append(f'| {nm} | {auc(p1, A1[ev] > 0):.3f} | {r2(p2, A2[ev]):.3f} |')
    # 「全力」仮定（撃てるなら撃つ）がどれだけ当たるか
    can = X[:, j['now']] > 0
    L += ['', f'- 「次の 1 手で火力が出せるなら撃つ」と仮定した場合: 撃てる局面 {can.mean() * 100:.1f}% のうち、実際に 1 秒以内に撃った {np.mean(A1[can] > 0) * 100:.1f}%。'
          f'撃てない局面で 1 秒以内に撃った {np.mean(A1[~can] > 0) * 100:.1f}%', '']
    open(C.HERE / 'results_opp.md', 'w', encoding='utf-8').write('\n'.join(L))
