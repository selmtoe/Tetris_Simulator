import json,sys,os,glob,numpy as np
root=sys.argv[1]
fs=sorted(glob.glob(os.path.join(root,'*','match_*','simulator','*_recovered.json')))
# winners per (video dir, match number)
W={}
for wf in glob.glob(os.path.join(root,'*','winner-detection.json')):
    d=os.path.dirname(wf)
    for e in json.load(open(wf,encoding='utf-8-sig')).get('matches') or []:
        if str(e.get('status'))=='ok' and e.get('winner') in ('p1','p2'): W[(d,int(e['match']))]=e['winner']
def feats(board):
    rows=[r for r in board]
    # orientation: rows[0] is top if the last rows hold more cells
    if sum(c!='_' for c in rows[0]) > sum(c!='_' for c in rows[-1]): rows=rows[::-1]
    filled=[i for i,r in enumerate(rows) if r.strip('_')]
    h=(len(rows)-filled[0]) if filled else 0
    g=sum(1 for r in rows if 'G' in r)
    return h,g
X=[]  # (match, t, tte, p1win, dh, dg)
nm=0
for f in fs:
    d=os.path.dirname(os.path.dirname(os.path.dirname(f))); m=int(os.path.basename(os.path.dirname(os.path.dirname(f))).split('_')[1])
    w=W.get((d,m))
    if w is None: continue
    j=json.load(open(f,encoding='utf-8'))
    p1,p2=j['p1'],j['p2']
    if len(p1)<20 or len(p2)<20: continue
    end=max(p1[-1]['time'],p2[-1]['time'])
    T1=np.array([e['time'] for e in p1]); T2=np.array([e['time'] for e in p2])
    F1=[feats(e['board']) for e in p1]; F2=[feats(e['board']) for e in p2]
    nm+=1
    for t in np.arange(3.0,end,2.0):
        i=np.searchsorted(T1,t,'right')-1; k=np.searchsorted(T2,t,'right')-1
        if i<0 or k<0: continue
        X.append((nm,t,end-t,w=='p1',F2[k][0]-F1[i][0],F2[k][1]-F1[i][1]))
X=np.array(X,dtype=float); print("matches used",nm,"samples",len(X))
def auc(y,s):
    y=y.astype(bool)
    if y.all() or (~y).all(): return float('nan')
    o=np.argsort(s,kind='mergesort'); rk=np.empty(len(s)); rk[o]=np.arange(1,len(s)+1)
    u,inv,cnt=np.unique(s,return_inverse=True,return_counts=True); rk=(np.bincount(inv,rk)/cnt)[inv]
    n1=y.sum(); return (rk[y].sum()-n1*(n1+1)/2)/(n1*(~y).sum())
bins=[(0,10),(10,20),(20,40),(40,80),(80,1e9)]
print("[A] AUC(p1 wins | opp-minus-me feature), by time-to-end (human)")
print("feature".ljust(24)+"".join(f"{f'{a}-{b if b<1e9 else 999}s':>10s}" for a,b in bins))
for name,col in (("height(opp-me)",4),("garbage_rows(opp-me)",5),("combo",None)):
    v=X[:,4]+X[:,5] if col is None else X[:,col]
    print(name.ljust(24)+"".join(f"{auc(X[(X[:,2]>=a)&(X[:,2]<b),3], v[(X[:,2]>=a)&(X[:,2]<b)]):10.3f}" for a,b in bins), " n:",[int(((X[:,2]>=a)&(X[:,2]<b)).sum()) for a,b in bins])
print("[B] persistence corr(feature t, t+D) within a match")
key=X[:,0]*1e6+X[:,1]
for name,col in (("height(opp-me)",4),("garbage_rows(opp-me)",5),("combo",None)):
    v=X[:,4]+X[:,5] if col is None else X[:,col]; out=[]
    for D in (6,10,30,60):
        j=np.searchsorted(key,key+D); ok=j<len(X); jj=np.minimum(j,len(X)-1); ok&=(X[jj,0]==X[:,0])&(np.abs(X[jj,1]-X[:,1]-D)<1.5)
        out.append(np.corrcoef(v[ok],v[jj][ok])[0,1] if ok.sum()>100 else float('nan'))
    print(name.ljust(24)+"  ".join(f"+{D}s {c:.3f}" for D,c in zip((6,10,30,60),out)))
print("[C] combo lead >= 6 rows: p1-perspective win% (lead held by p1), by time-to-end")
for a,b in bins:
    m=(X[:,2]>=a)&(X[:,2]<b)&((X[:,4]+X[:,5])>=6)
    print(f"  {a}-{b if b<1e9 else 999}s n={int(m.sum())} win%={100*X[m,3].mean() if m.sum() else float('nan'):.1f}")
print("match length median s", np.median([X[X[:,0]==i,1].max()+X[X[:,0]==i,2].min() for i in range(1,nm+1,max(1,nm//500))]))
