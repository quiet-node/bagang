import os, sqlite3, subprocess
REPO = os.environ.get('REPO', '.'); REF = os.environ.get('REF', '9b6b4f2')
def show_file(path): return subprocess.run(['git', '-C', REPO, 'show', REF + ':' + path], capture_output=True, text=True, check=True).stdout
def db():
    c = sqlite3.connect(':memory:'); c.isolation_level = None
    names = subprocess.run(['git', '-C', REPO, 'ls-tree', '--name-only', REF, 'src/storage/upgrade/'], capture_output=True, text=True, check=True).stdout.split()
    for f in sorted((n for n in names if n.endswith('.sql')), key=lambda n: int(os.path.basename(n)[:-4])): c.executescript(show_file(f))
    return c
