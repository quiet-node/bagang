"""A renamed purchase under a wrong answer that is put right: totals per version of APART."""
import engine
from engine import E
from cases412 import O
P1,N,C=('1','P1'),('1','P1n'),('2','Q1')
def base():
    e=E(O['closed'])
    e.begin('connect'); e.conn['2']=None; e.new_account(C); e.finish()
    e.begin('connect'); e.conn['1']=None; e.new_account(P1); e.finish()
    e.remove('2'); return e
def answer(e, a):
    e.swapped|={P1}; e.line={**e.line,N:(P1,)}
    e.begin('repair'); e.set_feed(1,None,False); e.set_feed(a,N,False); e.finish()
def show(n,e): print('   ',n,dict(e.totals()))
for A in (0,2,4):
    engine.APART=A; print('APART',A)
    e=base(); e.sync('1',[],[(P1,'p',100)]); answer(e,0); e.sync('1',[],[(N,'r',100)]); e.correct(N,1); show('renamed, wrong, put right (right: 1: 100)',e)
    e.sync('1',[],[(N,'r',9)]); show('changed to 9',e); e.sync('1',[],[(N,'r',100)]); show('and back',e)
    e=base(); e.sync('1',[],[(P1,'p',100)]); answer(e,0); e.correct(N,1); e.sync('1',[],[(N,'r',100)]); show('put right before it is sent',e)
    e=base(); e.sync('1',[],[(P1,'p',100)]); answer(e,1); e.sync('1',[],[(N,'r',100)]); e.sync('1',[],[(N,'r',9)]); show('no wrong answer, to 9',e); e.sync('1',[],[(N,'r',100)]); show('and back',e)
    # changed amount first seen under the new name, then the old amount again
    e=base(); e.sync('1',[],[(P1,'p',100)]); answer(e,1); e.sync('1',[],[(N,'r',9)]); show('new name says 9',e); e.sync('1',[],[(N,'r',100)]); show('then 100',e)
print('--- p late: q moves in, p is sent in a later update; and p really gone')
P3=('1','P3')
for A in (0,1,2):
    engine.APART=A
    for when in ('before','after'):
        for gone in (0,1):
            e=E(O['closed']); e.begin('connect'); e.conn['1']=None; e.new_account(C); e.new_account(P1); e.new_account(P3); e.finish()
            e.sync('1',[],[(P1,'p',100)]); T=[sum(e.totals().values())]
            if when=='before': e.sync('1',[],[(P3,'q',100)]); T.append(sum(e.totals().values()))
            answer(e,1)
            if when=='after': e.sync('1',[],[(P3,'q',100)]); T.append(sum(e.totals().values()))
            e.sync('1',[],[(N,'q',100)]); T.append(sum(e.totals().values()))
            if not gone: e.sync('1',[],[(N,'r',100)]); T.append(sum(e.totals().values()))
            print('  APART',A,'q first sent',when,'the replacement;','p really gone' if gone else 'p sent late','| sums',T,'| real now',100 if gone else 200)
