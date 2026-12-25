"""The totals of every rule at every compared step of a part file. usage: JOIN=2 rules.py <part file> [all]   (without `all`: only the last step of each history, and the lowest sum on the way is not shown)
main = the engine of main as it is; main+w = the same with the repair of withdrawals (6.00 for 0.00), which the column `main` of the long runs already has."""
import sys, collections, playfile as p
COL = ('main', 'main+w', 'base', 'join1', 'join2', 'join3'); init = p.P.__init__
def begin(self, *a, **k):
    init(self, *a, **k); m = self.eng['main'].clone(); m.o = frozenset(m.o | {'x-along'}); self.eng['real main'] = m
    for n in ('join1', 'join2', 'join3'):
        self.eng[n] = self.eng['base'].clone(); self.eng[n].o = frozenset(self.eng['base'].o - {'join1', 'join2', 'join3'} | {n})
    self.eng['base'].o = frozenset(self.eng['base'].o - {'join1', 'join2', 'join3'})
p.P.__init__ = begin
NAME = {'main': 'real main', 'main+w': 'main'}; stat = collections.Counter()
if __name__ == '__main__':
    for n, (head, body) in enumerate(p.histories(sys.argv[1])):
        rows = []
        try:
            for i, t, w in p.play(body):
                want = [int(x) for x in t[1:]]; got = {c: [w.eng[NAME.get(c, c)].totals()[a] for a in range(len(want))] for c in COL if NAME.get(c, c) in w.eng}
                rows.append((' '.join(body[i - 1]), want, got)); stat['totals'] += len(want)
                if w.files: stat['with a file, which the model does not know'] += 1; rows.pop(); continue
                stat['main and main+w differ'] += 'main+w' in got and got['main'] != got['main+w']
                for c in got: stat[c + ' low'] += sum(got[c]) < sum(want); stat[c + ' high'] += sum(got[c]) > sum(want); stat[c + ' other account'] += sum(got[c]) == sum(want) and got[c] != want
        except p.Refused: head += ' REFUSED'
        if len(sys.argv) > 2 and sys.argv[2] == 'count': continue
        print(head)
        for lab, want, got in rows if len(sys.argv) > 2 else rows[-1:]:
            print('   %-22s right %-12s' % (lab, want), ' '.join('%s %s' % (c, 'ok' if v == want else v) for c, v in got.items()))
    print({k: v for k, v in stat.items() if v})
