import sys,gzip,math,cmath,collections,random
def load(p):
    op=gzip.open if p.endswith(".gz") else open
    with op(p,"rt") as f: return [l.split() for l in f if l.strip()]
def main(path,thr=23,q=0.7793,win=8.0):
    fr=[];cur=None
    for s in load(path):
        if s[0] not in ("F","R","D"): continue
        t=int(s[1])
        if s[0]=="R":
            if cur and cur.get("F") and cur.get("ok"): cur["n"]=(t-cur["R"])/1e6/q;fr.append(cur)
            cur={"R":t}
        elif cur is None: continue
        elif s[0]=="F": cur["F"]=t
        else: cur["ok"]=int(s[3])>0 and int(s[4])==3;cur["off"]=(t-cur.get("F",t))/1e6
    fr=[x for x in fr if x["n"]<60]
    if len(fr)<100: print("too few touched frames");return
    t0=fr[0]["F"];T=[(x["F"]-t0)/1e9 for x in fr];L=[round(x["n"])>=thr for x in fr]
    h=collections.Counter(round(x["n"]) for x in fr)
    print("touched frames %d, mean %.2f q, long (>=%d q) share %.3f"%(len(fr),sum(x["n"] for x in fr)/len(fr),thr,sum(L)/len(L)))
    print("histogram:"," ".join("%d:%d"%(k,h[k]) for k in sorted(h)))
    def pw(lab,a):
        tl=[t for t,l in zip(T,lab) if l and a<=t<a+win]
        if len(tl)<10: return None
        return max(abs(sum(cmath.exp(2j*math.pi*(99.85+0.004*k)*t) for t in tl))**2/len(tl) for k in range(76))
    random.seed(1);P=[];N=[]
    a=0.0
    while a<T[-1]-win/2:
        p=pw(L,a)
        if p is not None:
            P.append(p);sh=L[:];random.shuffle(sh);n=pw(sh,a)
            if n is not None: N.append(n)
        a+=win
    if P: print("100 Hz Rayleigh power of long frames per %.0f s window: median %.1f (windows %d); shuffled-label control median %.1f"%(win,sorted(P)[len(P)//2],len(P),sorted(N)[len(N)//2] if N else float('nan')))
    offs=collections.defaultdict(list)
    for x,l in zip(fr,L): offs[min(12,int(x["off"]))].append(l)
    print("long share by read start after INT low (ms):"," ".join("%d:%.2f/%d"%(k,sum(v)/len(v),len(v)) for k,v in sorted(offs.items())))
main(sys.argv[1],*(float(a) for a in sys.argv[2:]))
