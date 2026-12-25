"""A made-up Plaid for the practice run (#195). It answers from the repository's own test fixtures and never calls out.

Usage: stand_in.py <fixtures folder> <scene file> <log file>

The scene file holds one word, read again at each request:
  loading   the first purchase is there, the older history still loads
  complete  the rest of the history arrives, with a purchase of an account the bank does not list
  posts     the pending purchase posts under a new identifier
  login     the bank wants a new sign-in, until a repair was started after the scene began
  trial     one purchase, and the history is complete at once
Each new sign-in is a bank of its own: 1, 2, and so on, told apart by the number at the end of its identifiers.
"""
import json
import re
import socketserver
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

FIXTURES, SCENE, LOG = (Path(argument) for argument in sys.argv[1:4])
KEYS = ("made-up-client-id", "made-up-plaid-secret")
connects = 0
repaired = False


def fixture(name, bank="1"):
    """The fixture as the bank with this number would send it."""
    text = (FIXTURES / name).read_text()
    if bank != "1":
        text = re.sub(r"((?:item|access-token|public-token|link-token|institution|session)-placeholder-)1\b", rf"\g<1>{bank}", text)
        text = re.sub(r'"(account-(?:checking|card|unknown)-\d+|transaction-\d+)"', rf'"{bank}-\1"', text)
        text = text.replace("Placeholder Bank", f"Placeholder Bank {bank}")
    return json.loads(text)


def number(token):
    """The number of the bank a token belongs to."""
    return re.fullmatch(r"(?:access-token|public-token|link-token)-placeholder-(\d+)(?:-repair)?", token)[1]


def sync(bank, cursor, scene):
    page = None
    if cursor == "":
        page = fixture("sync/first_loading.json", bank)
    elif cursor == "cursor-1" and scene in ("complete", "posts"):
        page = fixture("sync/history_complete.json", bank)
    elif cursor == "cursor-2" and scene == "posts":
        page = fixture("sync/pending_posts.json", bank)
    if page is None:
        page = fixture("transactions_sync_empty.json", bank)
        page["next_cursor"] = cursor
    # While the history loads the engine reads again after 2 minutes, not after 4 hours.
    page["transactions_update_status"] = "HISTORICAL_UPDATE_COMPLETE" if scene == "trial" else "INITIAL_UPDATE_COMPLETE"
    return 200, page


def answer(path, body, scene):
    global connects, repaired
    if path == "/link/token/create":
        page = fixture("link_token_create.json")
        page["expiration"] = "2999-01-01T00:00:00Z"
        if body.get("access_token"):
            repaired = True
            page["link_token"] = f"link-token-placeholder-{number(body['access_token'])}-repair"
        else:
            connects += 1
            page["link_token"] = f"link-token-placeholder-{connects}"
        return 200, page
    if path == "/link/token/get":
        token = body["link_token"]
        name = "link_token_get_repaired.json" if token.endswith("-repair") else "link_token_get_connected.json"
        page = fixture(name, number(token))
        page["link_token"] = token
        return 200, page
    if path == "/item/public_token/exchange":
        return 200, fixture("item_public_token_exchange.json", number(body["public_token"]))
    bank = number(body["access_token"])
    broken = scene == "login" and not repaired
    if path == "/item/get":
        return 200, fixture("item_get_login_required.json" if broken else "item_get_healthy.json", bank)
    if path == "/item/remove":
        return 200, fixture("item_remove.json", bank)
    if broken:
        return 400, fixture("error_item_login_required.json", bank)
    if path == "/accounts/get":
        return 200, fixture("accounts_get.json", bank)
    if path == "/transactions/sync":
        return sync(bank, body.get("cursor") or "", scene)
    return 404, {}


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))))
        scene = SCENE.read_text().strip()
        keys = (self.headers.get("PLAID-CLIENT-ID"), self.headers.get("PLAID-SECRET"))
        if keys == KEYS:
            status, page = answer(self.path, body, scene)
        else:
            status, page = 400, {"error_type": "INVALID_INPUT", "error_code": "INVALID_API_KEYS", "error_message": "invalid keys", "request_id": "r"}
        with LOG.open("a") as log:
            log.write(f"{self.path} scene={scene} cursor={body.get('cursor') or '-'} status={status}\n")
        data = json.dumps(page).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


class Plaid(ThreadingHTTPServer):
    def server_bind(self):
        # Without the look-up of the machine's name that HTTPServer adds: it can take many seconds on a Mac, with the port taken and nobody listening.
        socketserver.TCPServer.server_bind(self)


Plaid(("127.0.0.1", 9000), Handler).serve_forever()
