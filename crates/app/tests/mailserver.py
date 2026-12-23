"""Drives the real window against a real IMAP and SMTP server on this Mac, then asks the server what happened.
Build first: ./check.sh build --features driver.   Usage: mailserver.py [SCREENSHOT_DIR WINDOW_ID_COMMAND]"""
import json, os, subprocess, sys, time
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
FIX = os.path.join(ROOT, "crates/mail/tests/fixture")
SHOTS = sys.argv[1:3] if len(sys.argv) > 2 else None
now = time.time()

def mail(id, frm, subject, hours, body="Hello", extra="Content-Type: text/plain; charset=utf-8"):
    d = formatdate(now - hours * 3600)
    return {"raw": f"From: {frm}\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {d}\r\n{extra}\r\n\r\n{body}", "internaldate": d}

pdf = ("--B\r\nContent-Type: text/plain\r\n\r\nSee the invoice\r\n--B\r\nContent-Type: application/pdf; name=\"invoice.pdf\"\r\n"
       "Content-Disposition: attachment; filename=\"invoice.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nUERGREFUQQ==\r\n--B--\r\n")
inbox = [mail("del", "Dan <dan@people.dev>", "Delete me", 1), mail("arc", "Ana <ana@people.dev>", "Archive me", 2),
         mail("rep", "Bo <bo@people.dev>", "Reply to me", 3, "Can you come on Friday?"),
         mail("inv", "Cy <cy@people.dev>", "Invoice", 4, pdf, "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B"),
         mail("sale", "Shop <news@shop.dev>", "Big sale", 5, extra="List-Unsubscribe: <https://shop.dev/u>")]
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": inbox}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Drafts": box("\\Drafts"),
    "Clients": {"messages": [mail("old", "Lu <lu@people.dev>", "In a folder", 30)], "folders": {"A&APE-o": {"messages": []}}}}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]

srv = subprocess.Popen(["node", FIX + "/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush()
    r = json.loads(srv.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
ids = lambda path: sorted(m["id"].strip("<>").split("@")[0] for m in ask("list", path=path))
flags = lambda path, id: next((m["flags"] for m in ask("list", path=path) if id in m["id"]), None)

app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE,
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840"})
def do(*lines):
    for l in lines: app.stdin.write(l + "\n"); app.stdin.flush(); time.sleep(0.3)
def shot(name):
    if not SHOTS: return
    do(f"screenshot {SHOTS[0]}/{name}-own.png")  # also right when another window covers this one
    w = subprocess.run(SHOTS[1], capture_output=True, text=True, shell=True).stdout.split()[0]
    subprocess.run(["screencapture", "-x", "-o", "-l" + w, f"{SHOTS[0]}/{name}.png"])
failed = 0
def check(what, f, wait=8):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: time.sleep(0.2)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)

try:
    time.sleep(4); shot("s1")
    # The newest is selected first; deleting selects the next one.
    do("key #")
    check("delete reaches the server", lambda: "del" in ids("Trash") and "del" not in ids("INBOX"))
    do("key e")
    check("archive reaches the server", lambda: "arc" in ids("Archive") and "arc" not in ids("INBOX"))
    shot("s2")
    do("key r", "type See you on **Friday**", "key cmd-enter"); shot("s3")
    check("nothing is sent during the undo time", lambda: not ask("received"), 0)
    check("the reply is sent", lambda: len(ask("received")) == 1, 20)
    got = (ask("received") or [{}])[0]
    check("to the right person, threaded, with the text", lambda: got.get("to") == ["bo@people.dev"] and "rep@x" in str(got.get("inReplyTo")) and "See you on **Friday**" in (got.get("text") or ""), 0)
    check("formatted, with the original below it", lambda: "See you on <b>Friday</b>" in (got.get("html") or "").replace("strong>", "b>") and "Can you come on Friday?" in got["html"], 0)
    check("a copy is in Sent", lambda: len(ids("Sent")) == 1)
    check("reading marks it read on the server", lambda: "\\Seen" in (flags("INBOX", "rep") or []))
    # The first left in the inbox goes to a folder by name, the next to one made on the way; one more is undone.
    do("key v", "type a\u00f1o"); shot("s5"); do("key enter")
    check("moving to a nested folder reaches the server", lambda: len(ids("Clients/A\u00f1o")) == 1 and len(ids("INBOX")) == 2)
    do("key v", "type Receipts"); shot("s6"); do("key enter")
    check("a new folder is made and filled", lambda: "Receipts" in ask("folders") and len(ids("Receipts")) == 1 and len(ids("INBOX")) == 1, 15)
    do("key g l", "type clients", "key enter", "key enter"); shot("s7")
    check("opening mail in a folder marks it read there", lambda: "\\Seen" in (flags("Clients", "old") or []))
    do("key e")
    check("archiving from a folder reaches the server", lambda: "old" in ids("Archive") and not ids("Clients"))
    do("key z")
    check("and so does taking it back", lambda: "old" in ids("Clients") and "old" not in ids("Archive"))
    do("key g i")
    ask("append", path="INBOX", raw=mail("new", "Eve <eve@people.dev>", "Just arrived", 0)["raw"])
    time.sleep(3); shot("s4")
finally:
    try: do("quit")
    except OSError: pass
    try: out = app.communicate(timeout=6)[0]
    except subprocess.TimeoutExpired: app.kill(); out = app.communicate()[0]
    srv.stdin.close(); srv.wait(5)
    print("\n".join(l for l in out.splitlines() if '"ok":true' not in l)[-2500:])
sys.exit(1 if failed else 0)
