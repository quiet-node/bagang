"""steps_f2.py <file with ACTS lines>: every history of which the condition changes a total: totals per step without and with it, and the real purchases."""
import io, contextlib, sys
with contextlib.redirect_stdout(io.StringIO()): import apd
A = int(__import__('os').environ['APART']); steps = hist = 0
for h in apd.H:
    a, wa = apd.play(h, 0); b, wb = apd.play(h, A)
    if isinstance(wa, str) or isinstance(wb, str): print('NOT PLAYABLE', h); continue
    d = [i for i in range(len(a)) if a[i][1] != b[i][1]]
    if not d: continue
    hist += 1; steps += len(d); print('HISTORY', h)
    for i in d: print('   ', a[i][0], '| without', a[i][1], '| with', b[i][1], '| real sum', a[i][3])
print('histories', hist, 'steps', steps)
