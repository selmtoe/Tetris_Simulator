const palette = {I:'#55d4ec',L:'#f59d47',O:'#efd35c',Z:'#e86a77',T:'#b884ed',J:'#6b91ee',S:'#7bcc7a',G:'#9ba6b5'};
export function expandBoard(compact) {
  if (!compact) return '_'.repeat(400);
  const dot = compact.indexOf('.'), rows = parseInt(compact.slice(0, dot), 36);
  if (dot < 1 || !Number.isFinite(rows) || rows < 0 || rows > 40) throw new Error('Invalid compact board');
  const board = '_'.repeat(rows * 10) + compact.slice(dot + 1);
  if (board.length !== 400 || /[^_EILOSZTJG]/.test(board)) throw new Error('Invalid board cells');
  return board;
}
function draw(canvas, board) {
  const ctx = canvas.getContext('2d'); ctx.fillStyle = '#101722'; ctx.fillRect(0,0,200,400);
  for (let y=0;y<20;y++) for (let x=0;x<10;x++) {
    ctx.fillStyle = palette[board[(y+20)*10+x]] || '#1d2939'; ctx.fillRect(x*20+1,y*20+1,18,18);
  }
}
export function addViewer(container, result) {
  const details=document.createElement('details'), summary=document.createElement('summary');
  summary.textContent='盤面を確認する'; details.append(summary); container.append(details);
  const player=document.createElement('select'); player.setAttribute('aria-label','確認するプレイヤー');
  for (const side of ['p1','p2']) {
    const option=document.createElement('option'); option.value=side;
    const name=result.autosave.playerNames?.[side]?.text;
    option.textContent=side.toUpperCase()+(name ? ` · ${name}` : ''); player.append(option);
  }
  const slider=document.createElement('input'); slider.type='range'; slider.min='0'; slider.value='0'; slider.step='1'; slider.setAttribute('aria-label','確認する手順');
  const caption=document.createElement('p'), boards=document.createElement('div'); boards.className='boards';
  const canvases=[];
  for (const title of ['読み取った盤面','復元した盤面']) {
    const wrapper=document.createElement('div'), label=document.createElement('p'), canvas=document.createElement('canvas');
    label.textContent=title; canvas.width=200; canvas.height=400; canvas.setAttribute('aria-label',title);
    wrapper.append(label,canvas); boards.append(wrapper); canvases.push(canvas);
  }
  // Large step buttons: a range slider alone is hard to move by one step on a phone.
  const steps=document.createElement('div'); steps.className='steps';
  const step=(label,delta)=>{
    const button=document.createElement('button'); button.type='button'; button.className='secondary'; button.textContent=label;
    button.onclick=()=>{slider.value=String(Math.max(0,Math.min(Number(slider.max),Number(slider.value)+delta)));update();};
    steps.append(button);
  };
  step('◀ 前の手',-1); step('次の手 ▶',1);
  details.append(player,slider,steps,caption,boards);
  const update=()=>{
    const labels=result.autosave.labels[player.value] || []; slider.max=String(Math.max(0,labels.length-1));
    if (!labels.length) { caption.textContent='このプレイヤーの解析結果はありません。'; canvases.forEach(c=>draw(c,'_'.repeat(400))); return; }
    const index=Math.min(Number(slider.value),labels.length-1), row=labels[index];
    const seconds=result.autosave.session.sourceStartSeconds+row[1]/1000;
    caption.textContent=`${index+1} / ${labels.length} · 動画 ${seconds.toFixed(2)} 秒 · 保持 ${row[4] || 'なし'} · 次 ${row[5]}${row[9]&8 ? ' · 修正が必要です' : ''}`;
    draw(canvases[0],expandBoard(row[10])); draw(canvases[1],expandBoard(row[11]));
  };
  slider.oninput=update; player.onchange=()=>{slider.value='0';update();}; update();
}
