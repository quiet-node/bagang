"""Plays every history of heal.txt alone on two programs of the real engine and prints, after each step: real totals | main | the program of #412. usage: play.py <folder of the programs>"""
import os, subprocess, sys, tempfile
here = os.path.dirname(os.path.abspath(__file__)); bad = 0
real = {}
for line in open(here + '/heal_real.txt'):
    h, step, want = line.rstrip('\n').split(' | '); real.setdefault(h, []).append((step, want))
for body in open(here + '/heal.txt').read().strip().split('\n\n'):
    name = body.split('\n')[0][2:]; seen = []
    with tempfile.NamedTemporaryFile('w', suffix='.txt', delete=False) as f: f.write(body + '\n')
    for program in ('tb_main', 'tb_fin'):
        r = subprocess.run([sys.argv[1] + '/' + program, 'the_engine_counts_what_the_model_counts', '--nocapture'], env=dict(os.environ, MODEL_PART='0', MODEL_HISTORIES=f.name), capture_output=True, text=True)
        rows = [' '.join(x.split('[')[1].strip(' ]').replace(',', '').split()) for x in r.stdout.splitlines() if 'total ' in x and '[' in x and 'totals' not in x]
        if len(rows) != len(real[name]) or r.returncode: bad = 1; print('NOT PLAYED WHOLE', program, name, len(rows), r.stdout[-600:], r.stderr[-600:])
        seen.append(rows + ['-'] * (len(real[name]) - len(rows)))
    print('# ' + name)
    for (step, want), a, b in zip(real[name], *seen):
        print('  %-26s real %-9s main %-9s 412 %-9s%s' % (step, want, a, b, '' if a == b else ' DIFFERENT PROGRAMS'))
sys.exit(bad)
