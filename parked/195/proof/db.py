"""dump <database> <file>: writes every row of every table as JSON. compare <before> <after>: every row before must be there after, in every column that existed before."""
import json
import os
import sqlite3
import sys


def dump(database, target):
    # The SQLite of macOS cannot open a write-ahead database read-only while no server has it open. With no -shm file and no waiting -wal rows, the one file holds everything.
    alone = not os.path.exists(database + "-shm") and not (os.path.exists(database + "-wal") and os.path.getsize(database + "-wal"))
    connection = sqlite3.connect(f"file:{database}?mode=ro" + ("&immutable=1" if alone else ""), uri=True)
    connection.row_factory = sqlite3.Row
    check = connection.execute("PRAGMA integrity_check").fetchone()[0]
    assert check == "ok", check
    names = [row[0] for row in connection.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")]
    tables = {}
    for name in names:
        rows = []
        for row in connection.execute(f'SELECT * FROM "{name}"'):
            rows.append({key: value.hex() if isinstance(value, bytes) else value for key, value in dict(row).items()})
        tables[name] = rows
    version = connection.execute("PRAGMA user_version").fetchone()[0]
    with open(target, "w") as file:
        json.dump({"version": version, "tables": tables}, file)
    print(f"schema {version}:", ", ".join(f"{name} {len(rows)}" for name, rows in tables.items() if rows))


# The times of the scheduled jobs move while a server runs, so they are not data that can be lost.
MOVES = {"scheduled_jobs"}


def compare(before_file, after_file):
    before, after = (json.load(open(name)) for name in (before_file, after_file))
    lost = 0
    for name, rows in before["tables"].items():
        if name in MOVES:
            continue
        found = after["tables"].get(name)
        if found is None:
            print(f"LOST TABLE {name} with {len(rows)} rows")
            lost += 1
            continue
        for row in rows:
            if not any(all(other.get(key, "<no column>") == value for key, value in row.items()) for other in found):
                print(f"LOST OR CHANGED in {name}: id {row.get('id')}, columns {sorted(row)}")
                lost += 1
    new = {name: len(rows) - len(before["tables"].get(name, [])) for name, rows in after["tables"].items() if name not in MOVES}
    print("rows more than before:", {name: count for name, count in new.items() if count} or "none")
    print(f"schema {before['version']} to {after['version']}: {sum(len(r) for n, r in before['tables'].items() if n not in MOVES)} rows compared, {lost} lost or changed")
    sys.exit(1 if lost else 0)


{"dump": dump, "compare": compare}[sys.argv[1]](sys.argv[2], sys.argv[3])
