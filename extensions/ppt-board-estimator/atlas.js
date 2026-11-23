// 動画のフレームから「両者の盤面（320x640 ずつ）」と「HOLD/NEXT 12枠（48x48）」を1枚の画像に切り出す。
// 座標は解析エンジンと同じ（tools/next-cnn/GEOMETRY.md, tetris_recover.ini）。
// content.js（拡張機能）と検証ページの両方から使う。
(() => {
    const QUEUE = [
        [87, 89, 41, 22], [309, 72, 46, 27], [309, 105, 46, 27], [309, 138, 46, 27], [309, 171, 46, 27], [309, 204, 46, 27],
        [507, 88, 38, 22], [727, 72, 46, 27], [727, 105, 46, 27], [727, 138, 46, 27], [727, 171, 46, 27], [727, 204, 46, 27],
    ];
    const BOARD = [[316, 157, 351, 713], [1253, 157, 354, 713]];
    const ATLAS_W = 640, ATLAS_H = 688, QUEUE_Y = 640;

    function contentMapping(w, h) {
        if (w / h > 16 / 9) {
            const cw = h * 16 / 9;
            return {x: (w - cw) / 2, y: 0, w: cw, h};
        }
        const ch = w * 9 / 16;
        return {x: 0, y: (h - ch) / 2, w, h: ch};
    }

    let canvas = null, ctx = null;

    // withBoards=false のときは HOLD/NEXT の帯（576x48）だけを返す
    function draw(video, withBoards) {
        const w = video.videoWidth, h = video.videoHeight;
        if (!w || !h) return null;
        if (!canvas) {
            canvas = new OffscreenCanvas(ATLAS_W, ATLAS_H);
            ctx = canvas.getContext('2d', {willReadFrequently: true});
        }
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = 'low';
        const m = contentMapping(w, h);
        ctx.fillStyle = '#000';
        ctx.fillRect(0, QUEUE_Y, ATLAS_W, ATLAS_H - QUEUE_Y);
        QUEUE.forEach(([rx, ry, rw, rh], i) => {
            const x0 = Math.round(m.x + rx * m.w / 850), y0 = Math.round(m.y + ry * m.h / 478);
            const x1 = Math.round(m.x + (rx + rw) * m.w / 850), y1 = Math.round(m.y + (ry + rh) * m.h / 478);
            const sw = x1 - x0, sh = y1 - y0;
            let ow = 48, oh = 48;
            if (sw > sh) oh = Math.round(sh / sw * 48); else if (sh > sw) ow = Math.round(sw / sh * 48);
            const px = Math.round((48 - ow) / 2), py = Math.round((48 - oh) / 2);
            ctx.drawImage(video, x0, y0, sw, sh, i * 48 + px, QUEUE_Y + py, ow, oh);
        });
        if (!withBoards) return ctx.getImageData(0, QUEUE_Y, 12 * 48, 48);
        const s = m.w / 1920;
        BOARD.forEach(([bx, by, bw, bh], i) => {
            const x0 = Math.round(m.x + bx * s), y0 = Math.round(m.y + by * s);
            const x1 = Math.round(m.x + (bx + bw) * s), y1 = Math.round(m.y + (by + bh) * s);
            ctx.drawImage(video, x0, y0, x1 - x0, y1 - y0, i * 320, 0, 320, 640);
        });
        return ctx.getImageData(0, 0, ATLAS_W, ATLAS_H);
    }

    globalThis.PPTAtlas = {draw};
})();
