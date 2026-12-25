#!/usr/bin/env python3
"""The whole server against examples/fake_bridge.rs, with Python's own IMAP and SMTP clients and a small browser.

    cargo +1.100.1 build --examples --bins && python3 tests/e2e.py

Uses free ports on 127.0.0.1 and a temporary folder. Nothing goes to Proton."""
import atexit, html, http.client, imaplib, json, os, re, signal, smtplib, socket, ssl, subprocess, sys, tempfile, threading, time, urllib.parse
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
    assert json.loads(b.page) == {"ugot_server": 1, "imap": {"host": "localhost", "port": 993}, "smtp": {"host": "localhost", "port": 465}, "setup": f"https://localhost:{s.web}"}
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
    assert b.ask("POST", "/setup", {**good, "password": "x" * 20000}) in (400, 413)
    assert b.post("/setup", **good) == 303
    assert all(w in b.head["Cache-Control"] for w in ["no-store"])
    assert b.post("/setup", **good) in (303, 403) and "Devices" in b.page, "the code works once"

    # Sessions and forms
    stranger = Browser(s)
    stranger.get()
    assert "Devices" not in stranger.page and "Admin password" in stranger.page
    assert stranger.ask("POST", "/devices/add", {"name": "x"}) == 303 and "Devices" not in stranger.page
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
    said = [refused(lambda: imap(s).login("me@example.com", "wrong"), imaplib.IMAP4.error) for _ in range(12)]
    assert "UNAVAILABLE" in said[-1] or "Too many" in said[-1], said
    refused(lambda: imap(s).login("me@example.com", laptop), imaplib.IMAP4.error)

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
    assert subprocess.run([OUT / "ugot-server", "health"], env=s.env, stderr=subprocess.DEVNULL).returncode != 0

    # A forgotten admin password
    assert subprocess.run([OUT / "ugot-server", "reset-admin"], env=s.env, stdout=subprocess.DEVNULL).returncode == 0
    s = Server(dir)
    assert s.code()
    s.stop()

    for secret in SECRETS + [phone, laptop, phone.replace("-", ""), laptop.replace("-", "")]:
        assert secret not in logs.replace("setup code", ""), f"{secret} is in the log"
    print("all good")


def refused_smtp(s, user, password):
    try: smtp(s).login(user, password)
    except smtplib.SMTPAuthenticationError as e: return e
    raise AssertionError("it was let in")


def smtp_code(e): return e.smtp_code


if __name__ == "__main__":
    main()
