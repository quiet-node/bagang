# Every "Old" quote of records.md: is it in the given commit, word for word? Default: the branch of #412.
import subprocess,re,sys
H=sys.argv[1] if len(sys.argv)>1 else 'origin/feat/329-correct-bank-account'
s=open(__import__('os').path.join(__import__('os').path.dirname(__file__),'records.md')).read()
f=None
for part in re.split(r'^(## docs/\S+|### .*)$',s,flags=re.M):
    if part.startswith('## docs/'): f=part[3:].strip(); txt=subprocess.run(['git','show',f'{H}:{f}'],capture_output=True,text=True).stdout; continue
    if part.startswith('### '): h=part; continue
    m=re.search(r'^Old:\n\n(.*?)\n\nNew:',part,flags=re.S|re.M)
    if m and f:
        if 'A limit' in h: f='docs/decisions/0006-duplicate-removal.md'; txt=subprocess.run(['git','show',f'{H}:{f}'],capture_output=True,text=True).stdout
        q='\n'.join(l[2:] if l.startswith('> ') else l.lstrip('>') for l in m[1].split('\n')).strip()
        print('ok ' if q in txt else 'GONE',f.split('/')[-1][:4],h[4:70],'' if q in txt else '| '+q[:110])
