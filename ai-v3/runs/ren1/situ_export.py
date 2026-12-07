# fit ridge on situ CSV(s) and write a plain-text model for the Switch (V3_TMODEL): mean / std / weight lines (49 values) + bias
import csv,sys,numpy as np
out=sys.argv[1]; lam=float(sys.argv[2]); R=[]
for f in sys.argv[3:]: R+=[r for r in csv.reader(open(f)) if r and len(r)>20]
X=np.array([[float(x) for x in r[15:63]]+[int(r[3])/100000] for r in R])
nf=np.array([int(r[4]) for r in R],float)
sw,sl,pw,pl=[np.array([int(r[i]) for r in R],float) for i in (5,6,8,9)]
y=((sw-sl)-(pw-pl))/nf
mu=X.mean(0); sd=X.std(0); ok=sd>1e-6; sd[~ok]=1
Z=np.c_[(X-mu)/sd*ok,np.ones(len(X))]
w=np.linalg.solve(Z.T@Z+lam*np.eye(Z.shape[1]),Z.T@y)
wf=w[:-1]*ok
with open(out,'w') as f:
    for v in (mu,sd,wf): f.write(' '.join(f'{x:.6g}' for x in v)+'\n')
    f.write(f'{w[-1]:.6g}\n')
p=Z@w; print("n",len(y),"train corr %.3f"%np.corrcoef(p,y)[0,1],"stack share at p>0: %.2f"%(p>0).mean())
