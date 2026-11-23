// 盤面1枚をテト譜（v115）にする。エディタ（F/app/60-fumen-codec.js の encodePage）と同じ符号化。
const TABLE = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
const TO_FUMEN = {I: 1, L: 2, O: 3, Z: 4, T: 5, J: 6, S: 7, G: 8};

function encodeInt(num, length) {
    let s = '';
    for (let i = 0; i < length; i++) {
        s += TABLE[num % 64];
        num = Math.floor(num / 64);
    }
    return s;
}

// rows: 上の段から 20 本の文字列（'_' = 空）
export function boardToFumen(rows) {
    const field = new Array(240).fill(0);
    rows.forEach((row, r) => {
        for (let c = 0; c < 10; c++) field[(r + 3) * 10 + c] = TO_FUMEN[row[c]] || 0;
    });
    let data = '';
    let i = 0;
    while (i < 240) {
        const value = field[i] + 8;          // 空の盤面との差
        let count = 0;
        while (i + count < 240 && field[i + count] + 8 === value) count++;
        data += encodeInt(value * 240 + (count - 1), 2);
        i += count;
    }
    if (data === 'vh') data += encodeInt(0, 1);
    // ミノなし・接着済み・色付き
    let mino = 0;            // lock フラグは反転して 0
    mino = mino * 2 + 0;     // comment
    mino = mino * 2 + 1;     // colorize
    mino = mino * 2 + 0;     // mirror
    mino = mino * 2 + 0;     // raise
    mino = mino * 240 + 0;   // location
    mino = mino * 4 + 0;     // rotation
    mino = mino * 8 + 0;     // piece
    data += encodeInt(mino, 3);
    return 'v115@' + data;
}

export function editorLink(rows) {
    const base64 = btoa(boardToFumen(rows)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
    return 'https://selmtoe.github.io/Tetris_Simulator/F/#' + base64;
}
