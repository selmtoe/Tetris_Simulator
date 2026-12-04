"""v5 が「正解が誤り」と強く疑う手（suspect.analyze の need = 学習で使う正解でも 40 点以上）を、自動で直す／除外する。

    py -3.11 autofix.py <データフォルダー>...      # 各 <動画>.npz に <動画>.fixes.json を書く（既にある手は触らない）

規則: need の手はすべて学習と評価から外す（status=exclude）。v5 の盤面で置き換えはしない。
（最初は「v5 のほうがゴミ段が多ければ v5 を正解にする」としたが、画像と見比べると、ライン消去の途中では
 v5 がゴミ段を多く数えている手があった（gGD3BESXbDY #10554）。置き換えは人がレビューアプリで行う。）
人が直した手（via が auto でないもの）は上書きしない。via='claude-auto' で印を付けるので、レビューアプリで見直せる。
"""
import glob, json, os, sys, time
import numpy as np
from fixes import fixes_path, load_fixes, encode
from suspect import analyze, load_v5

def run(npz):
    v5 = load_v5(npz)
    if v5 is None:
        print('no v5', npz); return
    with np.load(npz) as d:
        a = analyze(d['truth'], d['side'], d['match'], v5)
    fixes = load_fixes(npz)
    stamp = time.strftime('%Y-%m-%d %H:%M:%S')
    nf = ne = 0
    for n in np.where(a['need'])[0]:
        n = int(n)
        if n in fixes and fixes[n].get('via') != 'claude-auto':
            continue
        fixes[n] = {'truth': None, 'status': 'exclude', 'at': stamp, 'via': 'claude-auto'}; ne += 1
    with open(fixes_path(npz), 'w', encoding='utf-8') as f:
        json.dump({str(k): v for k, v in sorted(fixes.items())}, f, ensure_ascii=False)
    print(f'{os.path.basename(npz)}: fixed {nf} exclude {ne} of {len(a["need"])}', flush=True)

if __name__ == '__main__':
    for folder in sys.argv[1:]:
        for npz in sorted(glob.glob(os.path.join(folder, '*.npz'))):
            if npz.endswith('.v5.npz'):
                continue
            run(npz)
