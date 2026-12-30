"""Adds a first account by hand in the real window, against a local mail server: 
imap: a wrong password, then the right one.   pop: an encrypted POP server whose certificate nobody vouches for.   jmap: the same over JMAP.   bridge: Proton Mail through an older server that runs Bridge, with a device password; server.py has the present one.   google: signing in at Google, with a stand-in for it: refused by an organization, without the Gmail box, then well.
Build first: ./check.sh build --features driver.   Usage: onboarding.py imap|pop|jmap|bridge|google [SCREENSHOT_DIR]"""
import json, os, subprocess, sys, time, urllib.request
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
CASE = sys.argv[1] if len(sys.argv) > 1 else "imap"
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
box = lambda use: {"special-use": use, "messages": []}
raw = "From: Ana <ana@people.dev>\r\nTo: me@test.dev\r\nSubject: Welcome\r\nMessage-ID: <w@x>\r\n\r\nHello"
storage = {"INBOX": {"messages": [{"raw": raw}]}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash")}}}
plugins = ["AUTH-PLAIN", "XOAUTH2", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "LITERALPLUS"]
srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": "", "pop": [raw], "jmap": [raw]})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
log = open((SHOTS or "/tmp") + f"/onboarding-{CASE}.log", "w+")
page = os.path.abspath((SHOTS or "/tmp") + "/onboarding-page")
if os.path.exists(page): os.remove(page)
google = {"UGOT_TEST_BROWSER": page, "UGOT_TEST_GOOGLE": json.dumps({"id": "test.apps.googleusercontent.com", "secret": "shh", **{k: ports[k] for k in ("web", "imap", "smtp")}})} if CASE == "google" else {}
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server"], stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT, text=True,
                       env={**os.environ, **google, "UGOT_TEST_NO_BRIDGE": "1", **({} if "UGOT_TEST_SEE" in os.environ else {"UGOT_TEST_HIDDEN": "1"}), "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1100x900"})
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
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush(); return json.loads(srv.stdout.readline())["ok"]
def browser():
    """Is the browser: opens what the app wants opened, and follows it back."""
    for _ in range(40):
        if os.path.exists(page): break
        time.sleep(0.1)
    url = open(page).read(); os.remove(page)
    return urllib.request.urlopen(url, timeout=10).read().decode()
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
        put("Server with Bridge", f"127.0.0.1:{ports['web']}"); do("key enter"); until("find role:alert", "older version"); shot("b3")
        put("Address", "me@test.dev"); put("Device password", "wrong"); do("key enter"); until('find label:"Trust this certificate"', '"label":"Trust'); shot("b4")
        do('click label:"Trust this certificate"'); until('find label:"Open the server’s page"', '"label":"Open the server'); shot("b5"); do("scroll 550 500 0 -600", "frame 3")
        put("Device password", "testpass"); do("key enter"); until('find label:"Open inbox"', '"label":"Open inbox"'); shot("b6")
    elif CASE == "google":
        do('click label:"Google"', "find role:alert"); shot("g1")
        assert "not Ugot’s" not in open(log.name).read(), "no rule to excuse where nothing is asked for"
        ask("tokens", set={"auth": "admin_policy_enforced"})
        do('click label:"Sign in with Google"'); shot("g2"); assert "did not finish" in browser()
        until("find role:alert", "Your organization does not let Ugot in"); shot("g3")
        ask("tokens", set={"auth": "ok", "scope": "openid email profile"})
        do('click label:"Sign in with Google"'); browser(); until("find role:alert", "leave the Gmail box ticked"); shot("g4")
        do('click label:"Use an app password instead"'); until('find label:"App password"', '"label":"App password"'); shot("g5")
        do("key escape"); ask("tokens", set={"scope": "openid email profile https://mail.google.com/"})
        # Nothing to fill in, so Enter is enough.
        do("key enter"); assert "close this tab" in browser(); until('find label:"Open inbox"', '"label":"Open inbox"'); shot("g6")
        q = ask("asked")[-1]; assert q["client_id"] == "test.apps.googleusercontent.com" and "login_hint" not in q and q["prompt"] == "select_account consent", q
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
    until('find label:"New message"', '"label":"New message"'); time.sleep(1.5); shot("last-" + CASE)
    lost = [l for l in open(log.name, encoding="utf-8", errors="replace").read().splitlines() if '"ok":false' in l]
    assert not lost, lost
    do("quit"); app.wait(5)
    if CASE == "bridge":   # asking where the mail is tells nobody whose it is
        cards = ask("cards")
        assert cards and all(c.startswith("GET ") for c in cards) and not any(x in c.lower() for c in cards for x in ("me@test.dev", "testpass", "wrong", "authorization", "cookie")), cards
finally:
    if app.poll() is None: app.kill()
    srv.stdin.close(); srv.wait(5)
    log.seek(0); print("\n".join(l for l in log.read().splitlines() if '"ok":true' not in l)[-2500:])
