"""区間読み取りモデルの学習データ（dataset-phase/<動画ID>.npz）に、目で直した正解（<動画ID>.fixes.json）を当てる。

    from fixes import apply_fixes
    truth, exclude = apply_fixes('dataset-phase/1vn5jQGzTHY.npz')

truth: (N,200) uint8（直した手は直した盤面）、exclude: (N,) bool（「学習から除外」の手が True）。
fixes.json が無ければ元の truth と全部 False を返す。元の npz は書き換えない。
"""
import json
import os
import numpy as np

CELLS = '_GSZLJOIT'
INDEX = {c: i for i, c in enumerate(CELLS)}


def fixes_path(npz_path):
    return npz_path[:-4] + '.fixes.json' if npz_path.endswith('.npz') else npz_path + '.fixes.json'


def load_fixes(npz_path):
    p = fixes_path(npz_path)
    if not os.path.exists(p):
        return {}
    with open(p, encoding='utf-8') as f:
        return {int(k): v for k, v in json.load(f).items()}


def decode(text):
    if len(text) != 200 or any(c not in INDEX for c in text):
        raise ValueError('truth must be 200 chars of ' + CELLS)
    return np.array([INDEX[c] for c in text], np.uint8)


def encode(board):
    return ''.join(CELLS[int(v)] for v in board)


def apply_fixes(npz_path, truth=None):
    """修正を当てた truth (N,200) と除外マスク (N,) を返す。truth を渡せば npz を読み直さない。"""
    if truth is None:
        with np.load(npz_path) as d:
            truth = d['truth']
    truth = truth.copy()
    exclude = np.zeros(len(truth), bool)
    for n, fx in load_fixes(npz_path).items():
        if not 0 <= n < len(truth):
            continue
        if fx.get('truth'):
            truth[n] = decode(fx['truth'])
        if fx.get('status') == 'exclude':
            exclude[n] = True
    return truth, exclude
