import sys, numpy as np
sys.path.insert(0,'train'); import az_data
ds=az_data.open_dataset(['data/az_p1_main'], valid_only=True)
own=(ds.flags & az_data.FLAG_OPP_SIDE)==0
idx=np.nonzero(own)[0]
st=ds.fetch_batch(idx, state_only=True)["state"]
S=358; B=270
def gsum(o): return st[:,o+B+59:o+B+64].sum(1)*10      # incoming garbage lines (all buckets)
def hmax(o): return st[:,o+B+71]*20
def grows(o): return st[:,o+B+84]*10
feat={"garbage_in(opp-me)":gsum(S)-gsum(0),"height(opp-me)":hmax(S)-hmax(0),"garbage_rows(opp-me)":grows(S)-grows(0)}
feat["combo"]=feat["height(opp-me)"]+feat["garbage_rows(opp-me)"]
g=ds.game_id[idx].astype(np.int64); t=ds.t_ms[idx].astype(np.int64); r=ds.result[idx]
end={}
for gi,ti in zip(g,t): end[gi]=max(end.get(gi,0),ti)
tte=np.array([end[gi]-ti for gi,ti in zip(g,t)])/1000
order=np.lexsort((t,g)); 
def auc(y,s):
    y=np.asarray(y,bool); 
    if y.all() or (~y).all(): return float('nan')
    s=np.asarray(s,float); o=np.argsort(s,kind='mergesort'); rk=np.empty(len(s)); rk[o]=np.arange(1,len(s)+1)
    u,inv,cnt=np.unique(s,return_inverse=True,return_counts=True); sums=np.bincount(inv,rk); rk=(sums/cnt)[inv]; n1=y.sum(); return (rk[y].sum()-n1*(n1+1)/2)/(n1*(~y).sum())
print("records",len(idx),"games",len(end))
dec=r!=0
print("\n[A] does the feature at time t predict the WINNER?  AUC(win | feature), decided games, by time-to-end")
bins=[(0,10),(10,20),(20,40),(40,80),(80,1e9)]
print("feature".ljust(24)+"".join(f"{f'{a}-{b if b<1e9 else 999}s':>10s}" for a,b in bins))
for k,v in feat.items():
    print(k.ljust(24)+"".join(f"{auc(r[dec&(tte>=a)&(tte<b)]==1, v[dec&(tte>=a)&(tte<b)]):10.3f}" for a,b in bins))
print("\n[B] persistence: corr(feature at t, same feature at t+D) within a game, records with >=D+5 s left")
gs=g[order]; ts=t[order]
for k,v in feat.items():
    vs=v[order]; out=[]
    for D in (5,10,30,60):
        j=np.searchsorted(gs*10**9+ts, gs*10**9+ts+D*1000)
        ok=(j<len(gs)); jj=np.minimum(j,len(gs)-1)
        ok&=(gs[jj]==gs)&(np.abs(ts[jj]-ts-D*1000)<3000)
        out.append(np.corrcoef(vs[ok],vs[jj][ok])[0,1] if ok.sum()>100 else float('nan'))
    print(k.ljust(24)+"  ".join(f"+{D}s {c:.3f}" for D,c in zip((5,10,30,60),out)))
print("\n[C] big leads: share of records with combo lead >= 6 rows whose game was WON, by time-to-end")
for a,b in bins:
    m=dec&(tte>=a)&(tte<b)&(feat['combo']>=6)
    print(f"  {a}-{b if b<1e9 else 999}s  n={m.sum():6d}  win%={100*(r[m]==1).mean() if m.sum() else float('nan'):.1f}")
