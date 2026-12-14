import json, gzip, base64, glob, csv
D="replays/renloss1/"
cat={int(l.split()[0]):int(l.split()[2]) for l in open(D+"list.txt")}
head=open(D+"viewer_head.txt",encoding="utf-8").read()
tail=open(D+"viewer_tail.txt",encoding="utf-8").read()
head=head[:head.index('<div style="font-size:14px')]
games=[]
for p in glob.glob(D+"g-*.json"):
    g=json.load(open(p))
    modes=[f.get("mode",0) for f in g["frames"]]
    starts=[i for i in range(len(modes)) if modes[i]==1 and (i==0 or modes[i-1]!=1)]
    g["starts"]=[g["frames"][i]["t"] for i in starts]; g["start_idx"]=starts
    games.append(g)
games.sort(key=lambda g:(-cat[g["seed"]], g["time"]))
opts=[]; blobs=[]
nw=nl=0
for k,g in enumerate(games):
    nl+=1; lab=f"{nl}. "+("REN中に死亡" if cat[g["seed"]]==2 else ("積み込み中に死亡" if cat[g["seed"]]==1 else "REN終了後20秒以内に死亡"))
    st="・".join(f"{t/1000:.0f}" for t in g["starts"]) or "なし"
    opts.append(f'<option value="{k}">{lab}・{g["time"]/1000:.0f}秒・積み込み開始 {st}秒・最大{g["maxren"]}REN</option>')
    d={"a":"me","b":"opp","seed":g["seed"],"time":g["time"],"winner":0 if g["result"]==1 else 1,"sent":g["sent"],"frames":g["frames"],"starts":g["start_idx"]}
    blobs.append(base64.b64encode(gzip.compress(json.dumps(d,separators=(",",":")).encode(),9)).decode())
intro=(f'<div style="font-size:14px;margin:4px 0">本番設定（2026-12-15、40手以内の組み直しだけ基準6）の400試合のうち、REN関連の負け{nl}試合：'
       f'REN中の死亡と、REN終了後20秒以内の死亡。左が自分（3万ノード）、右が火力型の相手（3万ノード）。一覧の「積み込み開始」は自分が積み込みを始めた時刻。</div>'
       '<select id="game" style="width:100%;font-size:13px;margin-bottom:6px">'+"".join(opts)+'</select>'
       '<div class="ctl" style="margin:4px 0"><button id="jst">最後の積み込み開始へ</button><button id="jend">最後の20手へ</button><span id="load" class="note"></span></div>')
rest=head.split("</style></head><body><div class=\"wrap\">")
body_start=head+intro
# controls / canvases part from the old page (between the select and <script>)
old=open("replays/takewins/replay-take-wins.html",encoding="utf-8").read()
mid=old[old.index('<h1 id="title">'):old.index("<script>\nconst ALL=")]
js=tail[tail.index("const COL"):]
js=js.replace("show(0);\ndocument.getElementById('game').onchange","")
js=js[:js.index("</script>")]
# remove the old onchange body (after the replaced marker)
js=js[:js.rfind("=function(){if(timer)")] if "=function(){if(timer)" in js else js
loader='''
const B=%s;
async function load(k){
 document.getElementById('load').textContent='読み込み中…';
 const bin=Uint8Array.from(atob(B[k]),c=>c.charCodeAt(0));
 const s=new Response(new Blob([bin]).stream().pipeThrough(new DecompressionStream('gzip')));
 const d=JSON.parse(await s.text());
 document.getElementById('load').textContent='';
 return d;
}
let D,N,i=0,timer=null;
const pos=document.getElementById('pos');
function stop(){if(timer){clearInterval(timer);timer=null;document.getElementById('play').textContent='▶ 再生';}}
async function pick(k){stop();D=await load(k);N=D.frames.length;pos.max=N-1;i=0;setTitle();show(0);}
document.getElementById('game').onchange=function(){pick(+this.value);};
document.getElementById('jst').onclick=()=>{if(D&&D.starts.length){i=Math.max(0,D.starts[D.starts.length-1]-3);show(i);}};
document.getElementById('jend').onclick=()=>{if(D){i=Math.max(0,N-20);show(i);}};
''' % json.dumps(blobs)
js=js.replace("let N=D.frames.length; const pos=document.getElementById('pos'); pos.max=N-1;","")
js=js.replace("setTitle();\ndocument.getElementById('na')","\ndocument.getElementById('na')")
js=js.replace("D.a.startsWith('switch:')?'自前（開幕から 4-wide を強制）':D.a.replace(/#theta=.*$/,' (学習した重み)')","'自分（学習モデルでREN開始）'")
js=js.replace("D.b.startsWith('cc')?'相手: '+D.b.replace('cc','Cold Clear ')+'k':'相手: 自前（普通の打ち方）'","'相手（火力型）'")
js=js.replace("let timer=null,i=0;","")
js=js.replace("'自前の勝ち':'相手の勝ち'","'自分の勝ち':'相手の勝ち'")
js=js.replace("document.getElementById('na')","window.addEventListener('load',()=>pick(0));document.getElementById('na')",1)
html=body_start+mid+"<script>"+loader+js+"</script></body></html>"
open(D+"replay-renloss.html","w",encoding="utf-8").write(html)
print(len(games),"games", round(len(html)/1e6,2),"MB")
