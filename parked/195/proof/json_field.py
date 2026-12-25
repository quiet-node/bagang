"""Prints one field of the JSON answer on standard input, such as data.key."""
import json
import sys

value = json.load(sys.stdin)
for part in sys.argv[1].split("."):
    value = value[int(part)] if part.isdigit() else value[part]
print(value if isinstance(value, str) else json.dumps(value))
