"""Compares an answer of the program with what the made-up bank reported (#195). Amounts are in cents.

Usage: check.py purchases <counted amounts...>   reads `bagang find`
       check.py connection <id> <field>=<json>... reads `bagang sync-status --owner`
       check.py refused <count>                  reads `bagang sync-status --owner`
       check.py overview <income> <uncategorized total> <uncategorized count> <pending count>
"""
import json
import sys

kind, *wanted = sys.argv[1:]
data = json.load(sys.stdin)["data"]
if kind == "purchases":
    got = sorted(row["amount"] for row in data["transactions"] if row["counted"])
    want = sorted(int(amount) for amount in wanted)
elif kind == "connection":
    number = int(wanted.pop(0))
    found = [row["connection"] for row in data["accounts"] if row["connection"] and row["connection"]["id"] == number]
    want = {name: json.loads(value) for name, value in (pair.split("=", 1) for pair in wanted)}
    got = [{name: row[name] for name in want} for row in found]
    want = [want] * max(1, len(found))
elif kind == "refused":
    got = [(row["reason"], row["count"]) for row in data["refused"]]
    want = [("unknown_account", int(wanted[0]))]
else:
    got = [data["income"], data["uncategorized"]["total"], data["uncategorized"]["count"], data["pending"]["count"]]
    want = [int(value) for value in wanted]
if got != want:
    sys.exit(f"expected {want}, got {got}")
print(f"as expected: {got}")
