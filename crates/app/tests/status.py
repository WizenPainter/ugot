"""Takes the mail server away and back while the window is open, and reads what the window says.
Build first: ./check.sh build --features driver.   Usage: status.py [SCREENSHOT_DIR]"""
import json, os, subprocess, sys, tempfile, time
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
raw = lambda id: f"From: Dan <dan@people.dev>\r\nTo: me@test.dev\r\nSubject: {id}\r\nMessage-ID: <{id}@x>\r\nDate: {formatdate()}\r\nContent-Type: text/plain\r\n\r\nHello"
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": [{"raw": raw("first"), "internaldate": formatdate()}]}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Drafts": box("\\Drafts")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush()
    r = json.loads(srv.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
gate = lambda what, mode: ask("gate", what=what, mode=mode)

# This file stands for the Mac's network connection.
net = os.path.join(tempfile.mkdtemp(), "network"); open(net, "w").close()
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                       stderr=subprocess.DEVNULL, text=True, env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840", "UGOT_TEST_NETWORK": net})
def do(line):
    app.stdin.write(line + "\n"); app.stdin.flush()
    while not (r := app.stdout.readline()).startswith('{"ok"'):
        if not r: raise SystemExit("the app ended")
    return json.loads(r)
def labels():
    """Everything the window offers to a screen reader."""
    do("frame 2")
    # The error names only the first twenty things, the buttons come in full.
    return do('click label:"no such thing"').get("error", "") + " " + ", ".join(e["label"] or "" for e in do("find role:button")["elements"] if e["visible"])
def shot(name):
    if SHOTS: do("frame 3"); do(f"screenshot {SHOTS}/{name}.png")
failed = 0
def check(what, f, wait=12):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: time.sleep(0.2)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok: print("     ", labels()[-700:])
says = lambda *words: lambda: all(w in labels() for w in words)
line = lambda text: says(f"Sync status: {text}")
def click(label): r = do(f'click label:"{label}"'); do("frame 2"); return r["ok"]

try:
    check("up to date at first", line("Up to date"))
    shot("fine")
    gate("imap", "down")
    check("a server that is gone is named", line("me@test.dev is not answering"))
    check("the banner comes when it lasts", says("may be missing", "Try now", "Details"))
    shot("down")
    gate("imap", "ok"); ask("append", path="INBOX", raw=raw("second")); click("Try now")
    check("it recovers", line("Up to date"))
    check("and the banner goes", lambda: "may be missing" not in labels())
    gate("imap", "hang")
    check("so is one that says nothing", line("me@test.dev is not answering"), 20)
    gate("imap", "ok")
    check("and that ends too", line("Up to date"), 20)
    gate("imap", "busy")
    check("a busy server asks to wait", line("me@test.dev asks to wait"), 20)
    gate("imap", "ok")
    check("until it does not", line("Up to date"), 20)

    os.remove(net); gate("", "down")
    check("a Mac without network is offline", line("Offline since"))
    check("and the banner says so", says("You are offline"))
    shot("offline")
    open(net, "w").close(); gate("", "ok")
    check("and online again", line("Up to date"), 20)

    gate("smtp", "down")
    do("key c"); do("frame 3"); do("type dan@people.dev"); do("key tab"); do("type Hello"); do("key cmd-enter")
    check("a message that cannot leave is not silent", line("me@test.dev cannot send"), 40)
    check("the list needs no banner for that", lambda: "may be missing" not in labels(), 0)
    check("nothing was sent", lambda: not ask("received"), 0)
    shot("unsent")
    gate("smtp", "ok")
    check("it goes out by itself later", lambda: len(ask("received")) == 1, 20)
    check("and all is well", line("Up to date"), 20)
    time.sleep(3)
    check("it was sent once", lambda: len(ask("received")) == 1, 0)
    do("key cmd-k"); do("type sync status"); do("frame 3"); do("key enter")
    check("the panel opens from the palette", says("Copy report", "Check all"))
    shot("panel")
finally:
    try: do("quit"); app.wait(6)
    except (OSError, SystemExit, subprocess.TimeoutExpired): app.kill()
    srv.stdin.close(); srv.wait(5)
sys.exit(1 if failed else 0)
