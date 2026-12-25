"""mcp.py <README> <folder> <port>: saves the README's .mcp.json for that port in the folder, then speaks MCP with exactly its address and header."""
import json
import os
import re
import sys
import urllib.error
import urllib.request

readme, folder, port = sys.argv[1:]
line = next(line for line in open(readme) if line.startswith('{"mcpServers"'))
line = line.replace("12507", port)
with open(os.path.join(folder, ".mcp.json"), "w") as file:
    file.write(line)
server = json.loads(line)["mcpServers"]["bagang"]
session = {}


def call(method, params=None, key=None, notify=False):
    headers = {name: re.sub(r"\$\{(\w+)\}", lambda match: os.environ[match[1]], value) for name, value in server["headers"].items()}
    if key:
        headers["Authorization"] = f"Bearer {key}"
    headers.update({"Content-Type": "application/json", "Accept": "application/json, text/event-stream", **session})
    body = {"jsonrpc": "2.0", "method": method, "params": params or {}}
    if not notify:
        body["id"] = 1
    request = urllib.request.Request(server["url"], json.dumps(body).encode(), headers)
    with urllib.request.urlopen(request, timeout=20) as answer:
        text = answer.read().decode()
        if answer.headers.get("Mcp-Session-Id"):
            session["Mcp-Session-Id"] = answer.headers["Mcp-Session-Id"]
    if notify:
        return None
    data = [part[5:].strip() for part in text.splitlines() if part.startswith("data:") and part[5:].strip()]
    return json.loads(data[-1] if data else text)


try:
    call("initialize", key="bagang_readonly_wrong")
    sys.exit("PROOF FAIL a wrong key was let in over MCP")
except urllib.error.HTTPError as error:
    print("a wrong key is refused with", error.code)
    assert error.code == 401
start = call("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "proof", "version": "1"}})
print("server:", start["result"]["serverInfo"])
session["MCP-Protocol-Version"] = start["result"]["protocolVersion"]
call("notifications/initialized", notify=True)
tools = [tool["name"] for tool in call("tools/list")["result"]["tools"]]
print("tools:", ", ".join(tools))
answer = call("tools/call", {"name": "history", "arguments": {}})
print("history:", json.dumps(answer)[:300])
assert "error" not in answer and not answer["result"].get("isError")
print("PROOF OK   MCP answers with the README's file and the key from BAGANG_API_KEY")
