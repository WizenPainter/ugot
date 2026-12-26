#!/usr/bin/env python3
"""The whole server against examples/fake_bridge.rs, with Python's own IMAP and SMTP clients and a small browser.

    cargo +1.100.1 build --examples --bins && python3 tests/e2e.py

Uses free ports on 127.0.0.1 and a temporary folder. Nothing goes to Proton."""
import atexit, base64, html, http.client, imaplib, json, os, re, signal, smtplib, socket, ssl, subprocess, sys, tempfile, threading, time, urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
OUT = Path(os.environ.get("CARGO_TARGET_DIR", HERE / "target")) / os.environ.get("PROFILE", "debug")
ADMIN = "a long admin password"
SECRETS = ["correct horse", ADMIN, "123456", 'bridge"pass\\word', "invented", "me@example.com", "two@example.com"]


def free():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, dir, **more):
        self.dir, self.log = dir, []
        self.imap, self.smtp, self.web, self.health = free(), free(), free(), free()
        env = {"PATH": os.environ["PATH"], "UGOT_HOST": "localhost", "UGOT_SETUP_URL": f"https://localhost:{self.web}", "UGOT_DATA": f"{dir}/data", "UGOT_KEYS": f"{dir}/keys",
               "UGOT_LISTEN_IMAP": f"127.0.0.1:{self.imap}", "UGOT_LISTEN_SMTP": f"127.0.0.1:{self.smtp}", "UGOT_LISTEN_WEB": f"127.0.0.1:{self.web}",
               "UGOT_LISTEN_HEALTH": f"127.0.0.1:{self.health}", "UGOT_BRIDGE": str(OUT / "examples/fake_bridge"), "UGOT_TEST_NO_KEYCHAIN": "1", **more}
        self.env = env
        self.p = subprocess.Popen([OUT / "ugot-server"], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        atexit.register(self.p.terminate)
        threading.Thread(target=lambda: [self.log.append(l) for l in self.p.stdout], daemon=True).start()
        self.wait(lambda: any("is running" in l for l in self.log))

    def wait(self, true, seconds=15):
        end = time.time() + seconds
        while not true():
            assert time.time() < end, "waited too long:\n" + "".join(self.log)
            time.sleep(0.05)

    def code(self): return re.search(r"setup code:\s+(\S+)", "".join(self.log)).group(1)

    def stop(self):
        self.p.send_signal(signal.SIGTERM)
        assert self.p.wait(15) == 0


class Browser:
    def __init__(self, server, plain=False):
        self.s, self.cookie, self.plain, self.page, self.head = server, None, plain, "", {}

    def ask(self, method, path, form=None, **headers):
        host = f"localhost:{self.s.web}"
        c = http.client.HTTPConnection(host, timeout=70) if self.plain else http.client.HTTPSConnection(host, timeout=70, context=trusting(self.s))
        h = {"Origin": f"https://{host}"} if method == "POST" else {}
        if self.cookie: h["Cookie"] = self.cookie
        if form is not None: h["Content-Type"] = "application/x-www-form-urlencoded"
        h.update({k.replace("_", "-"): v for k, v in headers.items() if v is not None})
        for k in [k for k, v in headers.items() if v is None]: h.pop(k.replace("_", "-"), None)
        c.request(method, path, urllib.parse.urlencode(form) if form is not None else None, h)
        r = c.getresponse()
        self.page, self.head = r.read().decode(), r.headers
        if r.headers.get("Set-Cookie"): self.cookie = r.headers["Set-Cookie"].split(";")[0]
        return r.status

    def get(self, path="/"): return self.ask("GET", path)

    def post(self, path, **form):
        """Sends a form as the page has it, with its hidden token."""
        m = re.search(r'name="csrf" value="(\w+)"', self.page)
        if m: form.setdefault("csrf", m.group(1))
        status = self.ask("POST", path, form)
        if status == 303: self.get(); return 303
        return status


def trusting(server):
    c = ssl.create_default_context()
    c.load_verify_locations(next(Path(server.dir, "data/tls").glob("*.crt")))
    return c


def imap(s): return imaplib.IMAP4_SSL("localhost", s.imap, ssl_context=trusting(s), timeout=20)
def smtp(s): return smtplib.SMTP_SSL("localhost", s.smtp, context=trusting(s), timeout=20)


def refused(f, *errors):
    try: f()
    except errors as e: return str(e)
    raise AssertionError("it was let in")


def main():
    dir = tempfile.mkdtemp(prefix="ugot-server-")
    s = Server(dir)
    b = Browser(s)

    # Before the setup
    assert b.get("/healthz") == 200 and json.loads(b.page) == {"ok": True, "bridge": "running"}
    assert subprocess.run([OUT / "ugot-server", "health"], env=s.env).returncode == 0
    assert b.get("/.well-known/ugot-server.json") == 200
    assert json.loads(b.page) == {"ugot_server": 1, "imap": {"host": "localhost", "port": 993}, "smtp": {"host": "localhost", "port": 465}, "setup": f"https://localhost:{s.web}", "api": [1], "owned": False}
    assert b.get() == 200 and "can read this mail" in b.page and "Setup code" in b.page
    assert "script" not in b.page and b.head["Content-Security-Policy"].startswith("default-src 'none'")
    assert not re.search(r'(src|href)="(?!/|https://github.com/)', b.page), "nothing from outside"
    refused(lambda: imap(s).login("me@example.com", "x"), imaplib.IMAP4.error)
    good = dict(code=s.code(), password=ADMIN, again=ADMIN)
    assert b.post("/setup", **{**good, "code": "aaaa-aaaa"}) == 401
    assert b.post("/setup", **{**good, "again": "other"}) == 400
    assert b.post("/setup", **{**good, "password": "short", "again": "short"}) == 400
    assert b.ask("POST", "/setup", good, Origin="https://evil.example") == 403
    assert b.ask("POST", "/setup", good, Origin=None) == 403
    assert b.ask("POST", "/setup", good, Origin="null") == 403
    # Under another name that leads here, this is not the server
    for path in ["/", "/.well-known/ugot-server.json", "/api/v1/server"]: assert b.ask("GET", path, Host="evil.example") == 421 and "Setup code" not in b.page, path
    assert b.ask("POST", "/setup", good, Host="evil.example", Origin="https://evil.example") == 421
    assert b.ask("GET", "/healthz", Host="10.0.0.1") == 200
    assert b.ask("POST", "/setup", {**good, "password": "x" * 20000}) in (400, 413)
    assert b.post("/setup", **good) == 303
    assert all(w in b.head["Cache-Control"] for w in ["no-store"])
    assert b.post("/setup", **good) in (303, 403) and "<h2>Devices" in b.page, "the code works once"

    # Sessions and forms
    stranger = Browser(s)
    stranger.get()
    assert "<h2>Devices" not in stranger.page and "Admin password" in stranger.page
    assert stranger.ask("POST", "/devices/add", {"name": "x"}) == 303 and "<h2>Devices" not in stranger.page
    assert stranger.post("/login", password="wrong wrong") == 401
    assert stranger.ask("POST", "/login", {"password": ADMIN}) == 303
    set_cookie = stranger.head["Set-Cookie"]
    assert all(w in set_cookie for w in ["__Host-", "Secure", "HttpOnly", "SameSite=Strict", "Path=/"]), set_cookie
    b.get()
    assert b.ask("POST", "/devices/add", {"name": "x"}) == 400, "without a token"
    assert b.ask("POST", "/devices/add", {"name": "x", "csrf": "a" * 32}) == 403, "with a wrong one"
    b.get()

    # The sign-in to Proton, all steps
    assert "Proton password" in b.page
    b.post("/proton/login", user="two@example.com", secret="wrong")
    assert "did not accept" in b.page and "&lt;b&gt;told" in b.page and "<b>told" not in b.page
    b.post("/proton/login", user="free@example.com", secret="correct horse")
    assert "paid Proton plan" in b.page
    b.post("/proton/login", user="two@example.com", secret="correct horse")
    assert "Two-factor code" in b.page
    b.post("/proton/code", secret="000000")
    assert "not right" in b.page and "Two-factor code" in b.page
    b.post("/proton/code", secret="123 456")
    assert "Mailbox password" in b.page
    b.post("/proton/mailbox", secret="no")
    assert "not the mailbox password" in b.page
    b.post("/proton/mailbox", secret="mailbox")
    assert "two@example.com" in b.page
    b.post("/proton/remove")
    assert "Proton password" in b.page and "two@example.com" not in b.page
    b.post("/proton/login", user="human@example.com", secret="correct horse")
    assert 'href="https://verify.proton.me/' in b.page
    b.post("/proton/login", user="human@example.com", secret="correct horse", human="1")
    assert "human@example.com" in b.page
    b.post("/proton/remove")

    # A device before anybody is signed in to Proton
    assert b.post("/devices/add", name="<i>Phone</i>") == 200
    phone = html.unescape(re.search(r'class="big">([^<]+)<', b.page).group(1))
    assert "&lt;i&gt;Phone" in b.page and "<i>" not in b.page
    assert "UNAVAILABLE" in refused(lambda: imap(s).login("me@example.com", phone), imaplib.IMAP4.error)
    assert smtp_code(refused_smtp(s, "me@example.com", phone)) == 454
    b.get()
    assert phone not in b.page, "shown once"
    b.post("/proton/login", user="me@example.com", secret="correct horse")
    b.post("/devices/add", name="Laptop")
    laptop = re.search(r'class="big">([^<]+)<', b.page).group(1)

    # IMAP, all through to the made-up Bridge
    m = imap(s)
    assert "UIDPLUS" not in m.capabilities and "AUTH=PLAIN" in m.capabilities
    assert m.login("me@example.com", phone)[0] == "OK"
    assert m.select("INBOX") == ("OK", [b"1"])
    assert b"invented" in m.uid("fetch", "1", "(BODY[])")[1][0][1]
    big = b"Subject: big\r\n\r\n" + b"line of text\r\n" * 200_000
    assert m.append("Sent", None, None, big)[0] == "OK" and f" {len(big)}]".encode() in m.untagged_responses["APPENDUID"][0] + b"]"
    m2 = imap(s)
    m2.authenticate("PLAIN", lambda _: b"\0OTHER@example.com\0" + phone.upper().encode())
    m2.logout()
    for user, password in [("me@example.com", "wrong"), ("nobody@example.com", phone), ("me@example.com", 'bridge"pass\\word'), ("me@example.com", "correct horse"), ("me@example.com", ADMIN)]:
        assert "AUTHENTICATIONFAILED" in refused(lambda: imap(s).login(user, password), imaplib.IMAP4.error)

    # SMTP
    out = smtp(s)
    out.login("me@example.com", phone)
    out.sendmail("me@example.com", ["you@example.com"], "Subject: hello\r\n\r\n.dot\r\ntext\r\n")
    out.quit()
    assert "\r\n..dot\r\ntext" in Path(dir, "data/home/sent.eml").read_bytes().decode()
    out = smtp(s)
    out.ehlo()
    out.user, out.password = "me@example.com", laptop
    assert out.auth("LOGIN", out.auth_login)[0] == 235
    assert smtp_code(refused_smtp(s, "me@example.com", "wrong")) == 535
    c = smtp(s)
    assert c.docmd("MAIL FROM:<me@example.com>")[0] == 530, "no sending without a sign-in"

    # No TLS, no talk
    with socket.create_connection(("localhost", s.imap)) as raw:
        raw.settimeout(15)
        raw.sendall(b"a LOGIN me@example.com x\r\n")
        assert b"OK" not in raw.recv(1000)

    # Removing a device ends its connections, and only its
    m3 = imap(s)
    m3.login("me@example.com", laptop)
    b.get()
    ident = re.search(r'Phone.*?name="id" value="(\w+)"', b.page, re.S).group(1)
    assert phone.startswith(ident)
    b.post("/devices/remove", id=ident)
    refused(lambda: [m.noop() for _ in range(3)], imaplib.IMAP4.abort, OSError)
    assert m3.noop()[0] == "OK"
    refused(lambda: imap(s).login("me@example.com", phone), imaplib.IMAP4.error)

    # Bridge is started again when it dies
    n = "".join(s.log).count("is running")
    subprocess.run(["pkill", "-P", str(s.p.pid)], check=True)
    s.wait(lambda: "".join(s.log).count("is running") > n)
    b.get()
    b.post("/proton/login", user="me@example.com", secret="correct horse")
    assert imap(s).login("me@example.com", laptop)[0] == "OK"

    # Everything survives a restart except sessions
    s.stop()
    assert "setup code" in "".join(s.log)
    logs = "".join(s.log)
    s = Server(dir)
    b = Browser(s)
    b.get()
    assert "Admin password" in b.page and "setup code" not in "".join(s.log)
    assert b.post("/login", password=ADMIN) == 303 and "Laptop" in b.page
    b.post("/proton/login", user="me@example.com", secret="correct horse")
    assert imap(s).login("me@example.com", laptop)[0] == "OK"

    # Too many failures. The address is this computer's, so it ends the tests that sign in.
    removed = laptop[:-1] + ("a" if laptop[-1] != "a" else "b")
    said = [refused(lambda: imap(s).login("me@example.com", "wrong"), imaplib.IMAP4.error) for _ in range(12)]
    assert "UNAVAILABLE" in said[-1] or "Too many" in said[-1], said
    assert imap(s).login("me@example.com", laptop)[0] == "OK", "a device with the right password is let in all the same"
    c = smtp(s)
    c.ehlo()
    assert c.docmd("AUTH", "PLAIN " + base64.b64encode(f"\0me@example.com\0{removed}".encode()).decode())[0] == 421
    assert "AUTHENTICATIONFAILED" not in refused(lambda: imap(s).login("me@example.com", phone), imaplib.IMAP4.error), "and that made no difference for others"

    # Deleting everything
    assert b.post("/wipe", password="wrong") == 401
    b.get()
    assert b.post("/wipe", password=ADMIN) == 200 and "Signed out at Proton" in b.page
    assert s.p.wait(20) == 0
    assert not any(Path(dir, "data").iterdir()) and not any(Path(dir, "keys").iterdir())
    logs += "".join(s.log)

    # The setup page behind a proxy: plain HTTP, and the address from X-Forwarded-For
    s = Server(dir, UGOT_WEB_PLAIN="1", UGOT_TRUST_PROXY="1")
    b = Browser(s, plain=True)
    for _ in range(10): assert b.ask("POST", "/setup", {**good, "code": "x"}, X_Forwarded_For="198.51.100.9, 192.0.2.7") == 401
    assert b.ask("POST", "/setup", {**good, "code": s.code()}, X_Forwarded_For="192.0.2.7") == 429
    assert b.ask("POST", "/setup", {**good, "code": s.code()}, X_Forwarded_For="192.0.2.8") == 303
    logs += "".join(s.log)
    s.stop()
    known = api()
    assert subprocess.run([OUT / "ugot-server", "health"], env=s.env, stderr=subprocess.DEVNULL).returncode != 0

    known += lost_answers() + thief() + full_disk() + reset()

    for secret in SECRETS + known + [phone, laptop, phone.replace("-", ""), laptop.replace("-", "")]:
        assert secret not in logs.replace("setup code", ""), f"{secret} is in the log"
    print("all good")


class App:
    """What Ugot sends. A server in a folder of its own, so that failures here block nobody else."""
    def __init__(self, server): self.s, self.key = server, None

    def raw(self, method, path, body=None, **headers):
        c = http.client.HTTPSConnection(f"localhost:{self.s.web}", timeout=70, context=trusting(self.s))
        h = {"Content-Type": "application/json", **({"Authorization": f"Bearer {self.key}"} if self.key else {}), **{k.replace("_", "-"): v for k, v in headers.items()}}
        c.request(method, "/api/v1/" + path, body, {k: v for k, v in h.items() if v is not None})
        r = c.getresponse()
        text = r.read().decode()
        assert r.headers["Content-Type"] == "application/json" and "no-store" in r.headers["Cache-Control"] and not r.headers.get("Set-Cookie"), (path, r.status, text)
        return r.status, json.loads(text)

    def post(self, path, **body): return self.raw("POST", path, json.dumps(body))
    def get(self): return self.raw("GET", "server")

    def good(self, path, **body):
        status, a = self.post(path, **body)
        assert status == 200, a
        return a

    def no(self, kind, path, **body):
        status, a = self.post(path, **body)
        assert status >= 400 and a["error"] == kind and a["text"], (status, a)

    def join(self, code, name, **more):
        a = self.good("join", code=code, name=name, **more)
        self.key = a.get("key") or self.key
        return a


def api():
    """The way Ugot sets everything up, and what must not work. Returns what may not be in any log."""
    dir = tempfile.mkdtemp(prefix="ugot-server-")
    s = Server(dir)
    mac, setup = App(s), s.code()
    log = "".join(s.log)
    assert f"https://localhost:{s.web}/#{setup}" in log, log

    # Nothing without a key, nothing for a page in a browser, nothing that is not understood
    assert mac.get()[0] == 401
    for path in ["proton", "devices", "devices/remove", "invites"]: mac.no("no_key", path, name="x", id="x", step="login")
    assert mac.raw("GET", "server", Origin=f"https://localhost:{s.web}")[0] == 403 and mac.raw("POST", "join", "{}", Origin="null")[0] == 403
    assert mac.raw("POST", "join", json.dumps({"code": setup, "name": "Mac"}), Content_Type="text/plain")[0] == 400
    assert mac.raw("POST", "join", json.dumps({"code": setup, "name": "x" * 20000}))[0] == 413
    for bad in ["", "[]", "{", "null", '{"code":1,"name":"x"}', '{"code":"x"}', "[" * 10000, "\0"]: assert mac.raw("POST", "join", bad)[0] == 400, bad
    assert mac.raw("GET", "nothing")[0] == 404 and mac.raw("GET", "join")[0] == 404 and mac.raw("DELETE", "server")[0] == 404
    mac.no("no_name", "join", code=setup, name=" \u200b\n")
    mac.no("wrong_code", "join", code="aaaa-aaaa", name="Mac")

    # The first device owns the server. Two at once do not both.
    got = []
    both = [threading.Thread(target=lambda n=n: got.append(App(s).post("join", code=setup.upper().replace("-", " "), name=f"Mac {n}"))) for n in range(2)]
    [t.start() for t in both]; [t.join() for t in both]
    assert all(c in (200, 401) for c, _ in got) and any(c == 200 for c, _ in got), got
    first = next(a for c, a in got if c == 200)
    mac.key = first["key"]
    assert mac.get()[0] == 200
    for a in [a for c, a in got if c == 200 and a is not first]:
        late = App(s); late.key = a["key"]
        assert late.get()[0] == 401, "whoever uses the key first has it"
    assert len(mac.get()[1]["devices"]) == 1
    assert first["addresses"] == [] and first["password"].startswith(first["id"])
    mac.no("wrong_code", "join", code=setup, name="Mac")
    b = Browser(s)
    b.get()
    assert "a code from Ugot" in b.page and "Setup code" not in b.page

    # Proton, all steps
    now = mac.get()[1]
    assert now["proton"]["step"] == "start" and not now["proton"]["signed_in"] and now["bridge"]["up"] and not now["others"]
    assert [(d["you"], d["manages"]) for d in now["devices"]] == [(True, True)]
    p = lambda step, **more: mac.good("proton", step=step, **more)["proton"]
    assert p("login", user="two@example.com", secret="wrong")["trouble"]["kind"] == "password"
    assert p("login", user="free@example.com", secret="correct horse")["trouble"]["kind"] == "free"
    a = p("login", user="human@example.com", secret="correct horse")
    assert a["step"] == "human" and a["check"].startswith("https://verify.proton.me/")
    assert p("cancel")["step"] == "start"
    assert p("login", user="two@example.com", secret="correct horse")["step"] == "code"
    assert p("code", secret="000000")["trouble"]["kind"] == "code"
    assert p("code", secret="123 456")["step"] == "mailbox"
    assert p("mailbox", secret="no")["trouble"]["kind"] == "mailbox"
    assert "two@example.com" in p("mailbox", secret="mailbox")["addresses"]
    mac.no("not_understood", "proton", step="format")
    assert not p("remove")["signed_in"]
    a = p("login", user="me@example.com", secret="correct horse")
    assert a["signed_in"] and "me@example.com" in a["addresses"] and "bridge" not in json.dumps(a).lower(), a
    assert imap(s).login("me@example.com", first["password"])[0] == "OK"
    for wrong in [first["key"], first["password"][:-1]]: refused(lambda: imap(s).login("me@example.com", wrong), imaplib.IMAP4.error)

    # A phone that the computer sets up: a password and nothing else
    phone = mac.good("devices", name="iPhone\n<b>")
    assert set(phone) == {"id", "password"}
    m = imap(s)
    m.login("me@example.com", phone["password"])
    other = App(s)
    other.key = phone["password"]
    assert other.get()[0] == 401

    # Devices with a code: one that may manage, and one that may not
    i = mac.good("invites", manages=False)
    assert re.fullmatch(r"\w{4}-\w{4}", i["code"]) and i["link"] == f"https://localhost:{s.web}/#{i['code']}" and i["seconds"] <= 600
    guest = App(s)
    g = guest.join(i["code"].upper(), "Tablet")
    assert g["key"] is None and "me@example.com" in g["addresses"] and guest.get()[0] == 401
    guest.no("wrong_code", "join", code=i["code"], name="Again")
    i2 = mac.good("invites", manages=True)
    guest.no("wrong_password", "join", code=i2["code"], name="x", password="aaaa-aaaa")
    again = guest.join(i2["code"], "Tablet", password=g["password"])
    assert again["id"] == g["id"] and "password" not in again, "the same device, now with a key"
    now = guest.get()[1]
    assert now["others"] and sorted(d["name"] for d in now["devices"])[-1] == "iPhone<b>" and len(now["devices"]) == 3, now
    assert "hash" not in json.dumps(now) and first["key"][4:] not in json.dumps(now)

    # The page takes such a code instead of an admin password, once
    code = mac.good("invites", manages=False)["code"]
    assert b.post("/login", password=code) == 401, "that one is only for mail"
    code = mac.good("invites", manages=True)["code"]
    b.get()
    assert b.post("/login", password=code) == 303 and "iPhone&lt;b&gt;" in b.page
    assert re.search(r'<input type="checkbox" name="manages" value="1">', b.page), "nobody makes a manager without meaning to"
    b.post("/devices/invite", manages="1")
    assert "<svg" in b.page and "script" not in b.page
    shown = re.search(r'class="big">([^<]+)<', b.page).group(1)
    assert App(s).join(shown.split("#")[1], "Laptop")["key"]

    # The command on the server's own machine
    out = subprocess.run([OUT / "ugot-server", "link"], env=s.env, stdout=subprocess.PIPE, text=True, check=True).stdout
    left = re.search(r"#(\S+)", out).group(1)
    assert "█" in out and left not in Path(dir, "data/link.json").read_text()
    assert App(s).join(left, "Desktop")["key"] and App(s).post("join", code=left, name="x")[0] == 401

    # A device that is removed gets neither mail nor a say
    mac.good("devices/remove", id=phone["id"])
    refused(lambda: [m.noop() for _ in range(3)], imaplib.IMAP4.abort, OSError)
    mac.good("devices/remove", id=g["id"])
    assert guest.get()[0] == 401 and mac.good("devices/remove", id="none") == {}

    # Everything survives a restart, and nobody is asked for a setup code
    s.stop()
    log += "".join(s.log)
    again = Server(dir)
    again_mac = App(again)
    again_mac.key = mac.key
    assert again_mac.get()[0] == 200 and "setup code" not in "".join(again.log)
    # Without the last one that manages it, the server belongs to nobody: it says so where only its owner looks.
    for d in again_mac.get()[1]["devices"]:
        if not d["you"]: again_mac.good("devices/remove", id=d["id"])
    again_mac.good("devices/remove", id=first["id"])
    again.wait(lambda: any("setup code" in l for l in again.log))
    new = App(again)
    assert new.join(again.code(), "Mac")["key"]

    # Too many failures, and then not even the right one
    for _ in range(12): last = App(again).post("join", code="aaaa-aaaa", name="x")
    assert last[0] == 429 and last[1]["error"] == "blocked" and new.get()[0] == 200, "the right key is let in all the same"
    bad = App(again)
    for bad.key in ["bad", new.key[:-1] + "!", first["key"]]: assert bad.get()[0] == 429
    again.stop()
    secrets = [first["key"], first["password"], phone["password"], g["password"], left, code, i["code"], shown.split("#")[1], new.key]
    log += "".join(again.log)
    for x in SECRETS + secrets: assert x not in log, f"{x} is in the log"
    return secrets


def lost_answers():
    """A key that never arrived locks nobody out."""
    dir = tempfile.mkdtemp(prefix="ugot-server-")
    s = Server(dir)
    body = json.dumps({"code": s.code(), "name": "Mac"})
    for wait in (0.02, 0.4, 1.5):
        raw = trusting(s).wrap_socket(socket.create_connection(("localhost", s.web)), server_hostname="localhost")
        raw.sendall(f"POST /api/v1/join HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n{body}".encode())
        time.sleep(wait)
        raw.close()
    b = Browser(s)
    b.get("/.well-known/ugot-server.json")
    assert not json.loads(b.page)["owned"]
    # Bridge does not answer now, and the key comes all the same.
    kids = subprocess.run(["pgrep", "-P", str(s.p.pid)], capture_output=True, text=True, check=True).stdout.split()
    for k in kids: os.kill(int(k), signal.SIGSTOP)
    mac, began = App(s), time.time()
    a = mac.join(s.code(), "Mac")
    assert time.time() - began < 5 and a["addresses"] == [], "it waited for Bridge"
    for k in kids: os.kill(int(k), signal.SIGCONT)
    assert [d["name"] for d in mac.get()[1]["devices"]] == ["Mac"], "and those before are forgotten"
    mac.no("wrong_code", "join", code=s.code(), name="Mac")
    s.stop()
    assert s.code() and "has an owner now" in "".join(s.log)
    return [a["key"], a["password"]]


def thief():
    """A device that managed the server is removed, and does not come back through anything it opened before."""
    dir = tempfile.mkdtemp(prefix="ugot-server-")
    s = Server(dir)
    mac, bad = App(s), App(s)
    first = mac.join(s.code(), "Mac")
    a = bad.join(mac.good("invites", manages=True)["code"], "Stolen laptop")
    codes = [bad.good("invites", manages=m)["code"] for m in (True, True, False)]
    b, page = Browser(s), Browser(s)
    for x in (b, page):
        x.get()
        assert x.post("/login", password=bad.good("invites", manages=True)["code"]) == 303 and "<h2>Devices" in x.page
    left = re.search(r"#(\S+)", subprocess.run([OUT / "ugot-server", "link"], env=s.env, stdout=subprocess.PIPE, text=True, check=True).stdout).group(1)
    # A request that it began before, and finishes after.
    body = b'{"manages":true}'
    slow = trusting(s).wrap_socket(socket.create_connection(("localhost", s.web)), server_hostname="localhost")
    slow.sendall(f"POST /api/v1/invites HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAuthorization: Bearer {bad.key}\r\nContent-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n".encode())
    time.sleep(0.3)
    mac.good("devices/remove", id=a["id"])
    slow.sendall(body)
    slow.settimeout(20)
    assert b"401" in slow.recv(4096).split(b"\r\n")[0]
    assert bad.get()[0] == 401
    assert b.post("/devices/add", name="Back again") == 303 and "<h2>Devices" not in b.page
    assert page.post("/devices/invite", manages="1") == 303 and "<h2>Devices" not in page.page
    for c in codes + [left]: assert App(s).post("join", code=c, name="Back")[0] == 401
    assert [d["name"] for d in mac.get()[1]["devices"]] == ["Mac"]
    # The page says it too, and a phone without a say ends nobody's session.
    a = App(s).join(mac.good("invites", manages=True)["code"], "Laptop")
    again = App(s); again.key = a["key"]; again.get()
    b.get(); b.post("/login", password=mac.good("invites", manages=True)["code"])
    b.post("/devices/add", name="Tablet"); b.get()
    b.post("/devices/remove", id=re.search(r'Tablet.*?name="id" value="(\w+)"', b.page, re.S).group(1))
    assert "<h2>Devices" in b.page
    assert b.post("/devices/remove", id=a["id"]) == 200 and "devices that you do not know" in b.page
    assert b.get() == 200 and "<h2>Devices" not in b.page
    s.stop()
    return [first["key"], first["password"], a["key"], a["password"], left, *codes]


def full_disk():
    """What is taken away is gone at once, also when it cannot be written down, and the owner hears of it."""
    dir = tempfile.mkdtemp(prefix="ugot-server-")
    s = Server(dir)
    mac = App(s)
    first = mac.join(s.code(), "Mac")
    mac.good("proton", step="login", user="me@example.com", secret="correct horse")
    phone = mac.good("devices", name="Lost phone")
    m = imap(s)
    m.login("me@example.com", phone["password"])
    os.chmod(f"{dir}/data", 0o500)
    mac.no("not_saved", "devices/remove", id=phone["id"])
    mac.no("failed", "devices", name="Another")
    refused(lambda: [m.noop() for _ in range(3)], imaplib.IMAP4.abort, OSError)
    refused(lambda: imap(s).login("me@example.com", phone["password"]), imaplib.IMAP4.error)
    now = mac.get()[1]["devices"]
    assert [(d["name"], d["removing"]) for d in now] == [("Mac", False), ("Lost phone", True)], now
    os.chmod(f"{dir}/data", 0o700)
    s.wait(lambda: len(mac.get()[1]["devices"]) == 1, 20)
    # Also if it ends before it tried again.
    os.chmod(f"{dir}/data", 0o500)
    second = mac.post("devices/remove", id=phone["id"])
    assert second[0] == 200, "it is not there any more"
    os.chmod(f"{dir}/data", 0o700)
    tablet = mac.good("devices", name="Lost tablet")
    imap(s).login("me@example.com", tablet["password"])
    os.chmod(f"{dir}/data", 0o500)
    mac.no("not_saved", "devices/remove", id=tablet["id"])
    os.chmod(f"{dir}/data", 0o700)
    s.stop()
    s = Server(dir)
    mac.s = s
    mac.good("proton", step="login", user="me@example.com", secret="correct horse")
    for p in (phone, tablet): refused(lambda: imap(s).login("me@example.com", p["password"]), imaplib.IMAP4.error)
    s.stop()
    return [first["key"], first["password"], phone["password"], tablet["password"]]


def reset():
    """reset-admin while the server runs, and while it does not."""
    dir = tempfile.mkdtemp(prefix="ugot-server-")
    s = Server(dir)
    run = lambda *a: subprocess.run([OUT / "ugot-server", *a], env=s.env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    bad = App(s)
    a = bad.join(s.code(), "Intruder")
    phone = bad.good("devices", name="Phone")
    bad.good("proton", step="login", user="me@example.com", secret="correct horse")
    imap(s).login("me@example.com", phone["password"])
    left = re.search(r"#(\S+)", run("link").stdout).group(1)
    code, old = bad.good("invites", manages=True)["code"], s.code()
    r = run("reset-admin")
    assert r.returncode == 0 and "2 of them" in r.stdout and not Path(dir, "data/reset").exists() and not Path(dir, "data/link.json").exists(), r.stdout
    assert bad.post("devices", name="x")[0] == 401 and bad.get()[0] == 401
    for c in (left, code, old): bad.no("wrong_code", "join", code=c, name="Back")
    assert imap(s).login("me@example.com", phone["password"])[0] == "OK"
    s.wait(lambda: "".join(s.log).count("setup code:") == 2)
    s.stop()
    logs = "".join(s.log)
    left = [left, re.search(r"#(\S+)", run("link").stdout).group(1)]
    r = run("reset-admin")
    assert r.returncode == 0 and "Start the server" in r.stdout, r.stdout
    s = Server(dir)
    bad.s = s
    assert bad.get()[0] == 401 and App(s).post("join", code=left[1], name="Back")[0] == 401
    # Two servers in one folder would undo each other's changes.
    r = run()
    assert r.returncode != 0 and "another Ugot Server" in r.stdout, r.stdout
    assert App(s).join(s.code(), "Mac")["key"]
    s.stop()
    for x in [a["key"], a["password"], phone["password"], *left, code]: assert x not in logs, x
    return [a["key"], phone["password"], *left]


def refused_smtp(s, user, password):
    try: smtp(s).login(user, password)
    except smtplib.SMTPAuthenticationError as e: return e
    raise AssertionError("it was let in")


def smtp_code(e): return e.smtp_code


if __name__ == "__main__":
    main()
