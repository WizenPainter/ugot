"""Proton Mail on a server of one's own, in the real window: from the link to the first mail, then its devices in Settings.
The server is the real one in server/, on this computer, with its made-up Bridge. Nothing goes to Proton, and the Bridge of whoever runs this is not touched.
Build first: cargo build -p ugot --features driver, into target/app, and in server/: cargo +1.100.1 build --examples --bins.
Usage: server.py [PICTURE_DIR] [LANGUAGE] [light|dark] [narrow] [port]. "narrow" is the smallest window with the largest text. "port" is another way through:
the page is at a port of its own, something else answers 404 where Ugot looks first, and an admin password lets this computer manage the server. The window stays hidden unless UGOT_TEST_SEE is set."""
import http.server, json, os, re, shutil, socket, subprocess, sys, tempfile, threading, time, urllib.parse, urllib.request
import fits
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
DIR = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else tempfile.mkdtemp()
os.makedirs(DIR, exist_ok=True)
LANG = sys.argv[2] if len(sys.argv) > 2 else "en"
THEME = sys.argv[3] if len(sys.argv) > 3 else "light"
NARROW = "narrow" in sys.argv[4:]
WIDTH = 980 if NARROW else 1100
PORT = "port" in sys.argv[4:]
NAME = f"{LANG}-{THEME}" + ("-narrow" if NARROW else "") + ("-port" if PORT else "")
words = json.load(open(f"{ROOT}/crates/core/lang/{LANG}.json", encoding="utf8")) if LANG != "en" else {}
if LANG == "es": words.update(json.load(open(f"{ROOT}/crates/core/lang/es-ES.json", encoding="utf8")))
def t(s, **k):
    s = words.get(s, s)
    for a, b in k.items(): s = s.replace("{%s}" % a, b)
    return s
def free():
    with socket.socket() as s: s.bind(("127.0.0.1", 0)); return s.getsockname()[1]
WEB, IMAP, SMTP, HEALTH = free(), free(), free(), free()
data = tempfile.mkdtemp()
OUT = os.path.join(os.environ.get("UGOT_SERVER", ROOT + "/server/target/debug"))
server_log = []
server = None
def serve():
    global server
    server = subprocess.Popen([OUT + "/ugot-server"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env={"PATH": os.environ["PATH"], "UGOT_HOST": "localhost", "UGOT_WEB_PLAIN": "1", "UGOT_TEST_NO_KEYCHAIN": "1",
        "UGOT_SETUP_URL": f"http://localhost:{WEB}", "UGOT_IMAP_PORT": str(IMAP), "UGOT_SMTP_PORT": str(SMTP), "UGOT_LISTEN_WEB": f"127.0.0.1:{WEB}", "UGOT_LISTEN_IMAP": f"127.0.0.1:{IMAP}", "UGOT_LISTEN_SMTP": f"127.0.0.1:{SMTP}",
        "UGOT_LISTEN_HEALTH": f"127.0.0.1:{HEALTH}", "UGOT_DATA": data + "/data", "UGOT_KEYS": data + "/keys", "UGOT_BRIDGE": OUT + "/examples/fake_bridge"})
    threading.Thread(target=lambda out: [server_log.append(l) for l in out], args=(server.stdout,), daemon=True).start()
def server_said(what):
    for _ in range(300):
        if any(what in l for l in server_log): return "".join(server_log)
        time.sleep(0.1)
    sys.exit(f"the server never said {what}:\n" + "".join(server_log))
serve(); server_said("is running")
LINK = re.search(r"http://\S+/#\S+", server_said("setup code:"))[0]
ADMIN = "a long admin password"
if PORT:
    # What a person has whose web server took port 443: its 404, and the page elsewhere.
    class Nothing(http.server.BaseHTTPRequestHandler):
        def do_GET(self): self.send_error(404)
        def do_POST(self): asked.append(self.path); self.send_error(404)
        def log_message(self, *a): pass
    asked = []
    other = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Nothing); ELSE = other.server_port
    threading.Thread(target=other.serve_forever, daemon=True).start()
log = open(f"{DIR}/server-{NAME}.log", "w+", encoding="utf8")
page = f"{DIR}/server-{NAME}.page"
if os.path.exists(page): os.remove(page)
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server"], stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT, text=True, env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": f"{WIDTH}x980", **({} if "UGOT_TEST_SEE" in os.environ else {"UGOT_TEST_HIDDEN": "1"}),
    "UGOT_TEST_NO_BRIDGE": "1", "UGOT_TEST_LANG": LANG, "UGOT_TEST_THEME": THEME, "UGOT_TEST_SIZE": "130" if NARROW else "100", "UGOT_TEST_BROWSER": page, "UGOT_TEST_COMPUTER": "Test Mac", **({"UGOT_TEST_PAGES": f"{ELSE},{WEB}"} if PORT else {})})
def do(*lines):
    for l in lines: app.stdin.write(l + "\n"); app.stdin.flush(); time.sleep(0.25)
def said(): return open(log.name, encoding="utf8").read()
wrong = []
def shot(n, again=False):
    path = f"{DIR}/{NAME}-{n}.png"
    if os.path.exists(path): os.remove(path)
    do("frame", f"screenshot {path}")
    for _ in range(60):
        if os.path.exists(path) and os.path.getsize(path):
            time.sleep(0.2)
            if n == "stuck": return
            bad = fits.check(elements, path, WIDTH)
            # The page may have changed between the picture and the measuring.
            if bad and not again: return shot(n, True)
            wrong.extend(f"{n}: {w}" for w in bad)
            return
        time.sleep(0.1)
    sys.exit(f"no picture {n}")
def elements(selector):
    n = len(said()); app.stdin.write(f"find {selector}\n"); app.stdin.flush()
    for _ in range(400):
        for l in said()[n:].splitlines(True):
            if '"count":' in l and l.endswith("\n"): return json.loads(l)["elements"]
        time.sleep(0.02)
    sys.exit(f"no answer: {selector}")
def seen(find):
    """What this finds in the window right now."""
    n = len(said()); do(find)
    for _ in range(40):
        new = said()[n:]
        if '"count":' in new: return new
        time.sleep(0.1)
    return ""
def until(find, text, tries=60):
    for _ in range(tries):
        if text in seen(find): return
        time.sleep(0.2)
    shot("stuck"); sys.exit(f"never seen: {find} {text}")
def button(label, **k): return f'label:"{t(label, **k)}"'
def there(label, **k): until("find " + button(label, **k), json.dumps(t(label, **k), ensure_ascii=False))
def click(label, **k): there(label, **k); do("click " + button(label, **k))
def put(label, text): there(label); do("click " + button(label), "key cmd-a", "type " + text)
def ask(path, body=None, key=None):
    r = urllib.request.Request(f"http://localhost:{WEB}/api/v1/{path}", json.dumps(body).encode() if body is not None else None, {"Content-Type": "application/json", **({"Authorization": "Bearer " + key} if key else {})})
    return json.load(urllib.request.urlopen(r, timeout=60))
def by_port():
    r = urllib.request.Request(f"http://localhost:{WEB}/setup", urllib.parse.urlencode({"code": LINK.split("#")[1], "password": ADMIN, "again": ADMIN}).encode(), {"Origin": f"http://localhost:{WEB}"})
    urllib.request.urlopen(r)
    key = ask("join", {"code": ADMIN, "name": "Test Laptop"})["key"]
    # The server is away, and only the other program answers.
    server.terminate(); server.wait(20)
    click("Proton Mail"); time.sleep(0.5)
    do(f'click label:"Bridge: {t("On a server")}"')
    put("Server with Bridge", "localhost"); do("key enter")
    until("find role:alert", t("Something else answers at {place}, not a Ugot Server. If the server’s page is at another port, paste its whole link here.", place=f"localhost:{ELSE}")); shot("1-else")
    server_log.clear(); serve(); server_said("is running")
    # Its bare name is enough now.
    do("key escape"); put("Server with Bridge", "localhost"); do("key enter"); there("Code"); shot("2-found")
    ask("proton", {"step": "login", "user": "me@example.com", "secret": "correct horse", "human": False}, key)
    code = ask("invites", {"manages": False}, key)["code"]
    do("click " + button("Code"), "type " + code, "key enter")
    click("Trust this certificate"); there("Open inbox"); click("Open inbox"); time.sleep(1)
    do("key cmd-,"); there("Devices"); do("scroll 550 500 0 -1200", "frame 3"); click("Devices")
    there("Code"); shot("3-password")
    do("click " + button("Code"), "type " + ADMIN, "key enter"); there("Add a device"); until("find role:button", "Test Laptop"); do("scroll 550 500 0 -1200", "frame 3"); shot("4-manages")
    assert not asked, "nothing is sent to the other program"
    now = said()
    assert ADMIN not in now and "correct horse" not in now and ADMIN not in "".join(server_log)
def by_link():
    time.sleep(2.5)
    click("Proton Mail"); time.sleep(0.5)
    do(f'click label:"Bridge: {t("On a server")}"'); there("Server with Bridge"); shot("1-server")
    # Without its code nobody gets in, and the server says how to get one.
    put("Server with Bridge", f"localhost:{WEB}"); do("key enter"); there("Setup code"); shot("2-code")
    put("Setup code", "aaaa-aaaa"); do("key enter"); until("find role:alert", t("That code is not right, or it was used already. Each code works once.")); shot("3-wrong")
    do("key escape"); put("Server with Bridge", LINK); do("key enter")
    there("Proton password"); until("find id:own-server", "own-server"); shot("4-proton")
    put("Proton address", "human@example.com"); put("Proton password", "wrong"); do("key enter"); until("find id:server-trouble", t("Proton did not accept this name and password.")); shot("5-refused")
    put("Proton password", "correct horse"); do("key enter"); there("Open Proton’s page"); shot("6-person")
    # The check itself is Proton's. Here its address is only read, not opened. Then somebody changes their mind.
    click("Open Proton’s page"); there("I am done, continue"); shot("7-person-done")
    assert open(page).read().startswith("https://verify.proton.me/")
    click("Start over"); there("Proton password")
    put("Proton address", "two@example.com"); put("Proton password", "correct horse"); do("key enter"); there("Code"); shot("8-code")
    put("Code", "123 456"); do("key enter"); there("Mailbox password"); shot("9-mailbox")
    do("click " + button("Mailbox password"), "type mailbox", "key enter")
    # Only a server on this very computer may have a certificate of its own.
    click("Trust this certificate"); there("Open inbox"); shot("10-done"); click("Open inbox"); time.sleep(1)
    now = said()
    assert "correct horse" not in now and "#" + LINK.split("#")[1] not in now, "nothing of it belongs in the log"

    # Its devices, in Settings
    do("key cmd-,"); there("Devices"); do("scroll 550 500 0 -1200", "frame 3"); click("Devices")
    there("Add a device"); do("scroll 550 500 0 -1200", "frame 3"); shot("11-devices")
    click("Add a device"); there("It may also manage the server"); shot("11b-adding"); click("It may also manage the server"); click("Show the code"); until("find id:device-code", "device-code"); do("scroll 550 500 0 -1200", "frame 3"); shot("12-invite")
    code = re.findall(r'"label":"([A-Z0-9]{4}-[A-Z0-9]{4})"', said())[-1]
    other = ask("join", {"code": code, "name": "Test Laptop"}); assert other["key"] and "two@example.com" in ask("server", key=other["key"])["proton"]["addresses"]
    remove = "click " + button("Remove {}").replace("{}", "Test Laptop")
    until("find " + remove[6:], "Test Laptop"); shot("13-came")
    do(remove); time.sleep(0.5); shot("14-remove"); do(remove)
    for _ in range(50):
        if "Test Laptop" not in seen("find " + remove[6:]): break
        time.sleep(0.2)
    else: sys.exit("it is still there")
    # Proton signs the server out, and it is mended from here. Then the server is away.
    server.terminate(); server.wait(20)
    until("find id:devices-note", t("The server does not answer. Is it running, and is this computer in the same network, such as Tailscale?"), 120); shot("15-away")
    serve(); click("Try again"); until("find id:devices-trouble", t("Your server is not signed in to Proton, so no mail comes."), 120); shot("16-signed-out")
    click("Sign in to Proton"); there("Proton password"); shot("17-again")
    put("Proton password", "correct horse"); do("key enter"); there("Code"); put("Code", "123456"); do("key enter"); there("Mailbox password"); do("click " + button("Mailbox password"), "type mailbox", "key enter"); there("Devices")
    for _ in range(40):
        if "device-" in seen("find id:devices-card") + seen("find role:button") and "devices-trouble" not in seen("find id:devices-trouble") and "devices-note" not in seen("find id:devices-note"): break
        time.sleep(0.5)
    else: sys.exit("the page still speaks of trouble that is over")
    shot("18-back")
    # Who belongs to a group is ticked in a list, with the same box as in the mail list.
    if not seen("find id:settings-page").count("settings-page"): do("key cmd-,")
    there("New group"); do("scroll 850 600 0 -1500", "frame 3"); click("New group"); there("Save group"); do("scroll 850 600 0 -1500", "frame 3", "click role:checkbox"); shot("19-group"); click("Cancel")
    # Nobody else could manage the server, so this computer stays on its list, and the page says so.
    do("scroll 850 600 0 3000", "frame 3"); click("Remove"); time.sleep(0.5)
    here = t("this Mac") if sys.platform == "darwin" else t("this computer")
    click("Remove from {here}", here=here)
    until("find id:settings-note", t("The account is removed. {host} still lists this computer as a device and stays signed in to Proton. To change that, use another device that manages it, or run “./setup.sh link” on the server.", host=f"localhost:{WEB}")); shot("20-removed")
    log_text = "".join(server_log)
    assert "correct horse" not in log_text and "two@example.com" not in log_text and code.lower() not in log_text
try:
    if PORT: time.sleep(2.5); by_port()
    else: by_link()
    do("quit"); app.wait(10)
    if wrong: sys.exit("does not fit:\n" + "\n".join(wrong))
    print("ok", NAME)
finally:
    if app.poll() is None: app.kill()
    server.terminate(); server.wait(20); shutil.rmtree(data, ignore_errors=True)
    if os.path.exists(page): os.remove(page)
