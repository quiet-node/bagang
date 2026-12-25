"""apd.py <file with ACTS lines> <n>: each history with the condition APART off, then as set: totals after the last step, and what the bank's messages allow."""
from engine import posted
import sys, collections, engine, run4 as r, cov_chk as c
T=r.T; T.MAXP=3; T.CONNS=3; T.PENDING=T.BACK=T.CHANGE=T.ANEW=T.SIGN=1; A=engine.APART
def play(h, apart):
    engine.APART=apart; labs=h.split('; '); w=c.start(''.join(sorted(eval(labs[0].split('listing ')[1])))); out=[]
    for lab in labs[1:]:
        f=next((f for l,f in T.steps(w,True,3) if l==lab),None)
        if f is None: return out, 'stops at '+lab
        w=w.clone()
        if lab.startswith('correct '): w.split()
        w.log.append(lab); f(w)
        hold={a:1 for a in range(9)}; e=w.eng['closed' if 'closed' in w.eng else 'base']
        real=sum(m for a,m in w.names.values() if m is not None and posted(m)); out.append((lab,{a:v for a,v in sorted(e.totals().items()) if v},{a:v for a,v in sorted(w.eng['main'].totals().items()) if v} if 'main' in w.eng else '-',real))
    return out, w
n=collections.Counter(); S=collections.Counter(); L=collections.Counter(); EX={}; shown=set(); H=sorted({l[5:].strip() for l in open(sys.argv[1]) if l.startswith('ACTS ')}, key=lambda h:(h.count(';'),len(h)))
for h in H:
    a,wa=play(h,0); b,wb=play(h,A)
    if isinstance(wa,str) or isinstance(wb,str): n['not playable']+=1; continue
    d=[i for i in range(len(a)) if a[i][1]!=b[i][1]]
    for i in d:
        x=[('below','equal','above')[(sum(z[i][1].values())>z[i][3])+(sum(z[i][1].values())>=z[i][3])] for z in (a,b)]; S[tuple(x)]+=1
    if d: L[tuple(('below','equal','above')[(sum(z[-1][1].values())>z[-1][3])+(sum(z[-1][1].values())>=z[-1][3])] for z in (a,b))]+=1; EX.setdefault(L.__class__ and tuple(x),h)
    if not d: n['same totals']+=1; continue
    e=wb.eng['closed' if 'closed' in wb.eng else 'base']
    try: m=wb.told({a:e.hold for a in ()} or None)
    except Exception: m=None
    i=d[0]; sa,sb=sum(a[i][1].values()),sum(b[i][1].values()); prev=sum(b[i-1][1].values()) if i else 0
    last='heals later' if len(a)-1 not in d and i!=len(a)-1 else 'still different at the end'
    k=('sum %+d'%(sb-sa), 'without it the sum fell' if sa<prev else '', last, b[i][0].split()[0]); n[k]+=1
    if k not in shown and len(shown)<int(sys.argv[2]):
        shown.add(k); print(k,'|',h[:420]); print('    step',i+1,b[i][0],'| off',a[i][1],'on',b[i][1],'main',b[i][2],'| end off',a[-1][1],'on',b[-1][1])
for k,v in n.most_common(): print(v,k)
print('SUM against the real purchases (without, with), per step', dict(S)); print('at the end of the history', dict(L))
for k,h in EX.items(): print(k,h[:330])
