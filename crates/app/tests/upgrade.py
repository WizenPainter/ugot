"""From Ugot 0.1.3 to this version on Windows, as somebody does who has it: install the old one, let it fetch mail, and install the new one over it
while it runs. Mail, settings, the account and its password are still there, and new mail comes. The programs are the ones that are released, so nothing
in them helps this test: it writes the account into the database of 0.1.3 as 0.1.3 does.
Only for a computer that is thrown away.   Usage: upgrade.py OLD-setup.exe NEW-setup.exe [SCREENSHOT_DIR]
Needs Node with the packages of crates/mail/tests/fixture, Pillow and sqlcipher3."""
import ctypes, hashlib, json, os, subprocess, sys, time
from ctypes import wintypes
from email.utils import formatdate
import sqlcipher3
from PIL import ImageGrab
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
OLD, NEW = map(os.path.abspath, sys.argv[1:3])
SHOTS = os.path.abspath(sys.argv[3] if len(sys.argv) > 3 else "shots"); os.makedirs(SHOTS, exist_ok=True)
EXE, DATA = (os.path.join(os.environ["LOCALAPPDATA"], *p) for p in (("Programs", "Ugot", "ugot.exe"), ("Ugot",)))
failed = 0
def check(what, ok, wait=0):
    global failed
    end = time.time() + wait
    while not (good := bool(ok() if callable(ok) else ok)) and time.time() < end: time.sleep(0.5)
    failed += not good
    print("ok  " if good else "FAIL", what, flush=True)
    return good
def screen(n): ImageGrab.grab().save(f"{SHOTS}/{n}.png")

class Credential(ctypes.Structure):
    _fields_ = [("Flags", wintypes.DWORD), ("Type", wintypes.DWORD), ("TargetName", wintypes.LPWSTR), ("Comment", wintypes.LPWSTR), ("LastWritten", wintypes.FILETIME), ("Size", wintypes.DWORD),
                ("Blob", ctypes.c_void_p), ("Persist", wintypes.DWORD), ("AttributeCount", wintypes.DWORD), ("Attributes", ctypes.c_void_p), ("TargetAlias", wintypes.LPWSTR), ("UserName", wintypes.LPWSTR)]
store = ctypes.WinDLL("advapi32", use_last_error=True)
store.CredReadW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.POINTER(ctypes.POINTER(Credential))]
store.CredWriteW.argtypes = [ctypes.POINTER(Credential), wintypes.DWORD]
store.CredFree.argtypes = [ctypes.c_void_p]
def secret(key):
    c = ctypes.POINTER(Credential)()
    if not store.CredReadW("Ugot/" + key, 1, 0, ctypes.byref(c)): return None
    raw = ctypes.string_at(c.contents.Blob, c.contents.Size).decode(); store.CredFree(c)
    # How many parts there are and how long it is stand before it. These are short.
    return raw.split("\n", 1)[1]
def keep(key, value):
    raw = f"1 {len(value)}\n{value}".encode(); b = ctypes.create_string_buffer(raw, len(raw))
    c = Credential(Type=1, TargetName="Ugot/" + key, Size=len(raw), Blob=ctypes.cast(b, ctypes.c_void_p), Persist=2)
    assert store.CredWriteW(ctypes.byref(c), 0), ctypes.get_last_error()

def database():
    c = sqlcipher3.connect(DATA + "/mail.db", timeout=20)
    c.execute(f"""PRAGMA key = "x'{secret("database-key")}'" """)
    return c
def ask(sql):
    c = database()
    try: return c.execute(sql).fetchall()
    finally: c.close()
def install(setup): return subprocess.run([setup, "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"], timeout=300).returncode
def running(): return "ugot.exe" in subprocess.run(["tasklist", "/FI", "IMAGENAME eq ugot.exe"], capture_output=True, text=True).stdout
def close():
    subprocess.run(["taskkill", "/IM", "ugot.exe"], capture_output=True)
    if not check("closing the window ends it", lambda: not running(), 15): subprocess.run(["taskkill", "/F", "/IM", "ugot.exe"])
def shown():
    """What Windows lists under the installed apps."""
    import winreg
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{7B0E5B5C-3E0B-4B57-9C55-2B7D3B1C6E54}_is1") as k: return winreg.QueryValueEx(k, "DisplayVersion")[0]
digest = lambda p: hashlib.sha256(open(p, "rb").read()).hexdigest()

def mail(n, subject, *flags):
    d = formatdate(time.time() - n * 3600)
    return {"raw": f"From: Ana <ana{n}@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <m{n}@x>\r\nDate: {d}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello number {n}", "internaldate": d, "flags": list(flags)}
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": [mail(n, f"Letter {n}", *["\\Flagged"] * (n == 3)) for n in range(1, 13)]}, "": {"separator": "/", "folders": {n: box("\\" + n) for n in ("Sent", "Trash", "Archive", "Junk", "Drafts")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
server = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8")
ports = json.loads(server.stdout.readline())
letters = "SELECT subject FROM messages ORDER BY subject"
try:
    assert not os.path.exists(DATA + "/mail.db"), "there is a mailbox here already"
    check("the old one installs", install(OLD) == 0); old = shown(); print("    ", old)
    subprocess.Popen([EXE]); check("it makes a mailbox", lambda: os.path.exists(DATA + "/mail.db") and secret("database-key"), 30); time.sleep(5); screen("1-old-empty"); close()
    end = lambda port: {"host": "127.0.0.1", "port": port, "security": "none"}
    c = database()
    c.execute("INSERT INTO accounts (email, name, provider, auth, settings, label) VALUES ('me@test.dev', 'Jay', 'imap', '\"password\"', ?, 'Studio')", [json.dumps({"incoming": end(ports["imap"]), "outgoing": end(ports["smtp"]), "username": "testuser"})])
    for k, v in (("theme", "dark"), ("ways", {"after": "List", "compact": True, "resume": False})): c.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)", [k, json.dumps(v)])
    c.commit(); step = c.execute("PRAGMA user_version").fetchone()[0]; c.close()
    keep("account:me@test.dev", "testpass")
    subprocess.Popen([EXE]); check("the old one fetches the mail", lambda: len(ask(letters)) == 12, 60); time.sleep(4); screen("2-old-mail")
    before, account = ask(letters), ask("SELECT email, name, label, settings FROM accounts")
    kept = lambda: dict(ask("SELECT key, value FROM settings WHERE key IN ('theme', 'ways')")); was = kept()
    key, was_exe = secret("database-key"), digest(EXE)

    check("the new one installs while the old one runs", install(NEW) == 0)
    check("the old one is gone", lambda: not running(), 10)
    check(f"the program is another one ({old}, now {shown()})", digest(EXE) != was_exe and shown() != old)
    subprocess.Popen([EXE]); check("the new one brings the database up to date", lambda: ask("PRAGMA user_version")[0][0] > step, 60); time.sleep(8); screen("3-new")
    check("and runs", running())
    check("all mail is there", ask(letters) == before)
    check("the settings are as they were", kept() == was)
    check("the account is as it was", ask("SELECT email, name, label FROM accounts") == [a[:3] for a in account])
    check("the star is there", ask("SELECT count(*) FROM messages WHERE flagged = 1")[0][0] == 1)
    check("the same key and password", secret("database-key") == key and secret("account:me@test.dev") == "testpass")
    check("a copy from before is beside it", any(f.startswith(f"mail-copy-v{step}-") for f in os.listdir(DATA)))
    server.stdin.write(json.dumps({"op": "append", "path": "INBOX", "raw": mail(0, "Letter after the update")["raw"]}) + "\n"); server.stdin.flush(); server.stdout.readline()
    check("new mail comes, so the password still works", lambda: ("Letter after the update",) in ask(letters), 60); time.sleep(2); screen("4-new-mail")
    print("    ", ask("SELECT status, error FROM accounts"))
    close(); subprocess.Popen([EXE]); time.sleep(6); check("it opens again", running()); screen("5-again"); close()
finally:
    subprocess.run(["taskkill", "/F", "/IM", "ugot.exe"], capture_output=True)
    server.stdin.close(); server.wait(5)
print("all ok" if not failed else f"{failed} failed"); sys.exit(failed > 0)
