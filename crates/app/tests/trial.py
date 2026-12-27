"""The trial build beside an installed Ugot: it never touches that one's mail, passwords or the settings of other apps.
The home folder is made up, with a Keychain of its own, and whoever touches what is planted there is killed by the sandbox at once.
Build first: ./check.sh build --features driver,trial   Usage: trial.py [TRIAL_PROGRAM [NORMAL_PROGRAM [SCREENSHOT]]]
   or, for the finished app:                             trial.py "Ugot Trial.app/Contents/MacOS/ugot-trial" --files
With the normal program as well, it shows that this one is caught."""
import hashlib, json, os, shutil, subprocess, sys, tempfile, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
FILES = "--files" in sys.argv; sys.argv = [a for a in sys.argv if a != "--files"]
TRIAL = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else f"{ROOT}/target/app/debug/ugot"
NORMAL = os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else None
REAL = os.path.expanduser("~"); OWN = "Library/Application Support/Ugot Trial App"
failed = 0
def check(what, ok):
    global failed; print(("ok   " if ok else "FAIL ") + what, flush=True); failed += not ok
home = os.path.realpath(tempfile.mkdtemp(prefix="ugot-trial-"))
env = {**{k: v for k, v in os.environ.items() if not k.startswith("UGOT_")}, "HOME": home, "CFFIXED_USER_HOME": home}
security = lambda *a, e=env: subprocess.run(["/usr/bin/security", *a], env=e, capture_output=True, text=True)
chain = f"{home}/Library/Keychains/login.keychain-db"
real_before = security("list-keychains", e=os.environ).stdout + security("default-keychain", e=os.environ).stdout

PLANTED = {"Library/Application Support/Ugot/mail.db": "not yours", "Library/Application Support/Courier/mail.db": "not yours",
           "Library/Application Support/Claude/claude_desktop_config.json": '{"mcpServers":{"ugot":{"command":"/real"}}}', ".claude.json": '{"mcpServers":{"ugot":{"command":"/real"}}}', ".codex/config.toml": "[mcp_servers.ugot]\n"}
def state():
    return {p: (os.stat(f"{home}/{p}").st_mtime_ns, hashlib.sha256(open(f"{home}/{p}", "rb").read()).hexdigest(), sorted(os.listdir(os.path.dirname(f"{home}/{p}"))) if "Support" in p else None) for p in PLANTED}
def entries(service):
    """What the Keychain says about an entry, without the secret."""
    return security("find-generic-password", "-s", service, "-a", "database-key", chain)
def start(program, *args, driven=True):
    kept = [f"{h}/Library/Application Support/{n}" for h in (home, REAL) for n in ("Ugot", "Courier", "Claude")] + [f"{home}/.codex", f"{REAL}/.codex", f"{REAL}/Library/Keychains"]
    rules = "".join(f"(subpath {json.dumps(p)})" for p in kept) + "".join(f"(literal {json.dumps(p)})" for p in (f"{home}/.claude.json", f"{REAL}/.claude.json"))
    e = {**env, **({"GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1100x700"} if driven else {})}
    return subprocess.Popen(["/usr/bin/sandbox-exec", "-p", f"(version 1)(allow default)(deny file* (with send-signal SIGKILL) {rules})", program, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=e)
def ask(app, *lines):
    for l in lines: app.stdin.write(l + "\n")
    app.stdin.flush()
    out = None
    for l in lines:
        out = json.loads(app.stdout.readline())
        assert out.get("ok", True), (l, out)
    return out
def lasts(app, seconds):
    end = time.time() + seconds
    while time.time() < end and app.poll() is None: time.sleep(0.1)
    return app.poll() is None
def end(app):
    app.terminate()
    try: app.wait(5)
    except subprocess.TimeoutExpired: app.kill(); app.wait()

def offers(program, id, picture=None):
    """What there is to click, in an app bundle, because only one can be the mail app. The name in it keeps macOS from offering it."""
    inside = f"{home}/{id}.app/Contents"; os.makedirs(inside + "/MacOS"); shutil.copy(program, inside + "/MacOS/ugot-trial")
    open(inside + "/Info.plist", "wb").write(subprocess.run(["sh", ROOT + "/packaging/info.sh", "0.0.1", id, "20260101.0000", "Ugot Trial"], capture_output=True, check=True).stdout)
    app = start(inside + "/MacOS/ugot-trial", "--demo")
    try:
        time.sleep(2); find = lambda t: ask(app, "frame 2", f"find {t}")["elements"]
        r = {"mark": [e["label"] for e in find("id:trial")]}
        if picture: ask(app, f"screenshot {picture}")
        ask(app, "key cmd-k", "wait 300", "frame 3", "type check for updates", "wait 200", "frame 3")
        r["update"] = any("Check for updates" in (e["label"] or "") for e in find("role:listboxoption"))
        ask(app, "key escape", "wait 200", "key cmd-,", "wait 400", "frame 4")
        for t in [e["bounds"] for e in find("role:tab")]:
            ask(app, f'click {t["x"] + t["width"] / 2:.0f} {t["y"] + t["height"] / 2:.0f}', "wait 200", "frame 3")
            # The apps are there once they may use Ugot at all.
            if find("id:mcp"): ask(app, "click id:mcp", "wait 200", "frame 3")
            for what in ("id:default-app", "id:look-now", "id:copy-setup", 'label:"Connect Claude Code"'): r[what] = r.get(what) or bool(find(what))
        return r
    finally: end(app)

try:
    for p, text in PLANTED.items():
        os.makedirs(os.path.dirname(f"{home}/{p}"), exist_ok=True); open(f"{home}/{p}", "w").write(text)
    os.makedirs(os.path.dirname(chain)); os.makedirs(f"{home}/Library/Preferences")
    for a in (("create-keychain", "-p", "made up", chain), ("list-keychains", "-d", "user", "-s", chain), ("default-keychain", "-d", "user", "-s", chain), ("set-keychain-settings", chain), ("unlock-keychain", "-p", "made up", chain)):
        r = security(*a); assert r.returncode == 0, (a[0], r.stderr)
    # Else the passwords of whoever runs this would be next.
    assert chain in security("default-keychain").stdout and REAL + "/Library/Keychains/login" not in security("list-keychains").stdout
    for s in ("Ugot", "Courier"): assert security("add-generic-password", "-s", s, "-a", "database-key", "-w", "00" * 32, chain).returncode == 0
    files, passwords = state(), [entries(s).stdout for s in ("Ugot", "Courier")]

    app = start(TRIAL); alive = lasts(app, 8)
    if not alive: print("  ended with", app.returncode, app.stderr.read()[-800:])
    check("the trial starts beside an installed Ugot and touches none of its files", alive); end(app)
    check("it has a mailbox of its own", os.path.getsize(f"{home}/{OWN}/mail.db") > 0 if os.path.exists(f"{home}/{OWN}/mail.db") else False)
    check("and a key of its own in the Keychain", entries("Ugot Trial App").returncode == 0)
    app = start(TRIAL); check("it opens its mailbox again", lasts(app, 5)); end(app)
    app = start(TRIAL, "mcp"); check("so does the one for AI apps", lasts(app, 3)); end(app)
    check("the files that were there are as they were", state() == files)
    check("and so are the passwords", [entries(s).stdout for s in ("Ugot", "Courier")] == passwords)

    if not FILES:
        seen = offers(TRIAL, "co.ugotmai.trial", sys.argv[3] if len(sys.argv) > 3 else None)
        check("the sidebar says that it is the trial", seen.pop("mark") == ["Trial"])
        check("it offers no update, not to be the mail app, and to connect no AI app", not any(seen.values()))
    if NORMAL:
        seen = offers(NORMAL, "co.ugotmai.test"); check("the normal one has no such mark", seen.pop("mark") == []); check("and offers all of that", all(seen.values()))
        if not all(seen.values()): print("  ", seen)

    if NORMAL:
        app = start(NORMAL); alive = lasts(app, 8); code = app.returncode; end(app)
        check("the normal one does look there, and is caught", not alive and code == -9)
        check("before it changed anything", state() == files)
    check("the Keychain of this Mac is as it was", security("list-keychains", e=os.environ).stdout + security("default-keychain", e=os.environ).stdout == real_before)
finally:
    security("delete-keychain", chain); shutil.rmtree(home, ignore_errors=True)
print(f"{failed} failed" if failed else "all ok"); sys.exit(1 if failed else 0)
