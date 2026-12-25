"""Adds a first account by hand in the real window, against a local mail server: 
imap: a wrong password, then the right one.   pop: an encrypted POP server whose certificate nobody vouches for.   jmap: the same over JMAP.   bridge: Proton Mail through a server that runs Bridge, with the notice of its rule.
Build first: ./check.sh build --features driver.   Usage: onboarding.py imap|pop|jmap|bridge [SCREENSHOT_DIR]"""
import json, os, subprocess, sys, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
CASE = sys.argv[1] if len(sys.argv) > 1 else "imap"
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
box = lambda use: {"special-use": use, "messages": []}
raw = "From: Ana <ana@people.dev>\r\nTo: me@test.dev\r\nSubject: Welcome\r\nMessage-ID: <w@x>\r\n\r\nHello"
storage = {"INBOX": {"messages": [{"raw": raw}]}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "LITERALPLUS"]
srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": "", "pop": [raw], "jmap": [raw]})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
log = open((SHOTS or "/tmp") + f"/onboarding-{CASE}.log", "w+")
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server"], stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1100x900"})
def do(*lines):
    for l in lines: app.stdin.write(l + "\n"); app.stdin.flush(); time.sleep(0.25)
def shot(n):
    if SHOTS: do(f"screenshot {SHOTS}/{n}.png")
def until(find, text):
    """Asks for elements until one of them has this text."""
    for _ in range(40):
        do(find)
        if text in open(log.name).read(): return
    sys.exit(f"never seen: {text}")
def put(label, text): do(f'click label:"{label}"', "key cmd-a", "type " + text)
try:
    time.sleep(2.5)
    if CASE == "pop":
        do('click label:"Other"', 'click label:"Protocol: POP"')
        put("Address", "me@test.dev"); put("Password", "testpass")
        put("Incoming server", f"127.0.0.1:{ports['pops']}"); put("User name", "testuser"); put("Outgoing server", f"127.0.0.1:{ports['smtps']}")
        shot("p1"); do("key enter"); time.sleep(2); shot("p2")
        do('click label:"Trust this certificate"'); time.sleep(3); shot("p3")
    elif CASE == "jmap":
        do('click label:"Other"', 'click label:"Protocol: JMAP"')
        put("Address", "me@test.dev"); put("Password or API token", "testpass"); put("User name", "testuser")
        put("JMAP address", f"https://127.0.0.1:{ports['jmaps']}/.well-known/jmap"); shot("j1"); do("key enter"); time.sleep(2); shot("j2")
        do('click label:"Trust this certificate"'); time.sleep(3); shot("j3")
    elif CASE == "bridge":
        do('click label:"Proton Mail"'); until("find role:alert", "rule, not Ugot"); until("find role:alert", "only on its paid plans"); shot("b1")
        do('click label:"Bridge: On a server"'); shot("b2")
        put("Address", "me@test.dev"); put("Device password", "wrong"); do("key enter"); shot("b3")
        put("Server with Bridge", f"127.0.0.1:{ports['web']}"); do("key enter"); until('find label:"Trust this certificate"', '"label":"Trust'); shot("b4")
        do('click label:"Trust this certificate"'); until('find label:"Open the server’s page"', '"label":"Open the server'); shot("b5"); do("scroll 550 500 0 -600", "frame 3")
        put("Device password", "testpass"); do("key enter"); until('find label:"Open inbox"', '"label":"Open inbox"'); shot("b6")
    else:
        shot("o1")
        for n, tile in [("o2", "Google"), ("o3", "Outlook"), ("o4", "iCloud")]: do(f'click label:"{tile}"'); shot(n); do("key escape")
        do('click label:"Outlook"'); do("frame"); shot("o5"); do("key escape")   # signing in would open the real browser
        do('click label:"Other"')
        put("Address", "me@test.dev"); put("Password", "wrong")
        put("Incoming server", f"127.0.0.1:{ports['imap']}"); put("User name", "testuser"); put("Outgoing server", f"127.0.0.1:{ports['smtp']}"); do('click label:"User name"')
        shot("o6")
        # Offered only because this server is on this Mac.
        do('click label:"Incoming encryption: None"', 'click label:"Outgoing encryption: None"')
        do('click label:"Connect"'); time.sleep(2); shot("o7")
        # The reminder follows the server that is typed. Nothing connects here.
        do('click label:"Change"'); put("Incoming server", "imap.gmail.com"); shot("o7b"); put("Incoming server", f"127.0.0.1:{ports['imap']}"); do('click label:"User name"')
        do('click label:"Incoming encryption: None"')
        do('click label:"Outgoing encryption: None"'); put("Password", "testpass"); do("key enter"); time.sleep(2); shot("o8")
    # A typed group is kept, and Enter opens the inbox as the button does.
    if CASE == "imap": put("Name in Ugot", "Tester"); put("Group", "Work"); do("key enter")
    else: do('click label:"Open inbox"')
    time.sleep(1.5); shot("last-" + CASE)
    do("quit"); app.wait(5)
    if CASE == "bridge":   # asking where the mail is tells nobody whose it is
        srv.stdin.write('{"op":"cards"}\n'); srv.stdin.flush(); cards = json.loads(srv.stdout.readline())["ok"]
        assert cards and all(c.startswith("GET ") for c in cards) and not any(x in c.lower() for c in cards for x in ("me@test.dev", "testpass", "wrong", "authorization", "cookie")), cards
finally:
    if app.poll() is None: app.kill()
    srv.stdin.close(); srv.wait(5)
    log.seek(0); print("\n".join(l for l in log.read().splitlines() if '"ok":true' not in l)[-2500:])
