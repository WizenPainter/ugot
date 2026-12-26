"""Another build is put in the place of the one that runs: the button in the sidebar, the restart, and the copy of the database.
The app is a made-up Ugot.app in a temporary folder, signed by nobody. Build first: cargo build -p ugot --features driver, into target/app.
Usage: updates.py OLD_DB [PICTURE_DIR] [LANGUAGE] [light|dark] [narrow]. OLD_DB is written by the ignored test an_old_database in crates/core/src/store.rs. Only on a Mac."""
import json, os, shutil, subprocess, sys, tempfile, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
OLD = sys.argv[1]
DIR = os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else tempfile.mkdtemp()
LANG = sys.argv[3] if len(sys.argv) > 3 else "en"
THEME = sys.argv[4] if len(sys.argv) > 4 else "light"
NARROW = "narrow" in sys.argv[5:]
os.makedirs(DIR, exist_ok=True)
import fits
WIDTH = 980 if NARROW else 1280
words = json.load(open(f"{ROOT}/crates/core/lang/{LANG}.json", encoding="utf8")) if LANG != "en" else {}
t = lambda s: words.get(s, s)
T = tempfile.mkdtemp(prefix="ugot-update-")
APP, DB = T + "/Ugot.app", T + "/data/mail.db"
os.makedirs(T + "/data"); shutil.copy(OLD, DB)
open(T + "/open", "w").write(f'#!/bin/sh\necho "$@" > "{T}/opened"\n'); os.chmod(T + "/open", 0o755)
sh = lambda *a: subprocess.run(a, check=True, capture_output=True, text=True).stdout

def build(number, broken=False):
    """An app like the one make_app.sh makes, beside the one that is there."""
    new = f"{T}/new"
    shutil.rmtree(new, ignore_errors=True); os.makedirs(new + "/Contents/MacOS")
    shutil.copy(ROOT + "/target/app/debug/ugot", new + "/Contents/MacOS/ugot")
    open(new + "/Contents/Info.plist", "w").write(sh("sh", ROOT + "/packaging/info.sh", VERSION, "co.ugotmai.app", number))
    sh("codesign", "--force", "--sign", "-", "--identifier", "co.ugotmai.app", new)
    if broken: open(new + "/Contents/Info.plist", "a").write("<!-- changed afterwards -->")
    return new
def put(number, **k):
    new = build(number, **k)
    if os.path.exists(APP): os.rename(APP, f"{T}/old-{time.time()}")
    os.rename(new, APP)
VERSION = next(l for l in open(ROOT + "/Cargo.toml") if l.startswith("version")).split('"')[1]

class Ugot:
    def __init__(self, db=DB, **env):
        self.app = subprocess.Popen([APP + "/Contents/MacOS/ugot", "--test-server"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(T + "/log", "a"), text=True, env={**os.environ, "UGOT_TEST_HIDDEN": "1", "UGOT_TEST_NO_BRIDGE": "1",
            "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": f"{WIDTH}x800", "UGOT_TEST_DB": db, "UGOT_TEST_LANG": LANG, "UGOT_TEST_THEME": THEME, "UGOT_TEST_SIZE": "130" if NARROW else "100",
            "UGOT_TEST_SIGNED": '=identifier "co.ugotmai.app"', "UGOT_TEST_OPEN": T + "/open", "UGOT_TEST_EVERY": "2", "UGOT_TEST_UPDATE": VERSION, **env})
    def do(self, *lines):
        for l in lines:
            self.app.stdin.write(l + "\n"); self.app.stdin.flush()
            while not (r := self.app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended: " + l
            r = json.loads(r); assert r["ok"], (l, r)
            time.sleep(0.15)
        return r
    def find(self, what): return self.do("find " + what)["elements"]
    def until(self, what, there=True, wait=20):
        end = time.time() + wait
        while bool(self.find(what)) != there:
            if time.time() > end: self.shot("stuck"); sys.exit(f"never {'seen' if there else 'gone'}: {what}")
            self.do("frame 2"); time.sleep(0.2)
    def click(self, label): self.until(f'label:"{t(label)}"'); self.do(f'click label:"{t(label)}"', "frame 3")
    def show(self, id):
        """Scrolls down in Settings until this can be clicked."""
        self.do("scroll 800 600 0 99000", "frame 3")
        for _ in range(60):
            e = self.find("id:" + id)
            if e and e[0]["visible"] and e[0]["bounds"]["y"] < 740: return
            self.do("scroll 800 600 0 -150", "frame 2")
        self.shot("stuck"); sys.exit("not in sight: " + id)
    def shot(self, name, covered=False):
        path = f"{DIR}/{LANG}-{THEME}{'-narrow' if NARROW else ''}-{name}.png"
        self.do("move 600 5", "frame 4", "screenshot " + path)
        if name != "stuck": wrong.extend(f"{name}: {w}" for w in fits.check(self.find, path, WIDTH, covered))
    def says(self, text): self.until("id:toast-text"); s = self.find("id:toast-text")[0]["label"]; assert t(text) in s, s
    def __enter__(self): time.sleep(2.5); return self
    def __exit__(self, *a):
        if self.app.poll() is None: self.app.kill()
        self.app.wait()
wrong, disk = [], None
copies = lambda d=T + "/data": sorted(f for f in os.listdir(d) if "-copy" in f)

try:
    put("20260101.0900")
    # No room for the copy: somebody says no, and nothing has changed. Then yes.
    sh("hdiutil", "create", "-quiet", "-size", "40m", "-fs", "HFS+", "-volname", "small", T + "/small.dmg")
    os.mkdir(T + "/small"); sh("hdiutil", "attach", "-quiet", "-nobrowse", "-mountpoint", T + "/small", T + "/small.dmg"); disk = T + "/small"
    small = disk + "/mail.db"; shutil.copy(OLD, small); before = open(small, "rb").read()
    with Ugot(small, UGOT_TEST_ANSWER="no") as u: assert u.app.wait(20) == 0
    assert open(small, "rb").read() == before and not copies(disk), "it was changed"
    assert "asked: " in open(T + "/log").read()
    with Ugot(small, UGOT_TEST_ANSWER="yes") as u: u.until(f'label:"{t("Settings")}"')
    assert (open(small, "rb").read() != before or os.path.getsize(small + "-wal")) and not copies(disk)

    with Ugot() as u:
        assert len(copies()) == 1 and copies()[0].startswith("mail-copy-v11-"), copies()
        u.click("Settings"); u.click("General"); u.show("look-now")
        u.until("id:own-version"); assert "20260101.0900" in u.find("id:own-version")[0]["label"]; u.until("id:toast-text", False); u.shot("1-settings")
        u.click("Check for updates"); u.says("You have the newest version, {}".split("{")[0] if LANG == "en" else words["You have the newest version, {}"].split("{")[0])
        u.do("key escape", "frame 3")
        # An older build is no news, a newer one is, but this one was changed after it was signed.
        put("20251231.0900"); time.sleep(8); u.until("id:placed", False)
        u.do("key g s", "frame 3", "key c", "frame 3", "type what was being written", "frame 3")
        put("20260101.0901", broken=True); u.until("id:placed"); u.shot("2-ready")
        u.click("Restart Ugot"); u.says("The new version is not signed by us, so Ugot does not start it. This one goes on running."); assert not os.path.exists(T + "/opened"); u.shot("3-refused", True)
        # The next one is good.
        put("20260101.0902"); time.sleep(8); u.until("id:placed")
        u.do("key cmd-k", "frame 2"); u.do("type " + t("Check for updates"), "frame 4", "key enter", "frame 3"); u.says("A new version is ready. Restart Ugot at the bottom of the sidebar")
        u.click("Restart Ugot")
        u.app.wait(30)
    end = time.time() + 10
    while not os.path.exists(T + "/opened") and time.time() < end: time.sleep(0.1)
    assert open(T + "/opened").read().strip() == APP + " --args --test-server"
    with Ugot() as u:
        u.until("id:placed", False); u.shot("4-back")
        u.click("Drafts"); time.sleep(1); u.shot("5-draft")
        u.click("Settings"); u.click("General"); u.show("look-now"); u.until("id:own-version"); assert "20260101.0902" in u.find("id:own-version")[0]["label"]
        assert len(copies()) == 1, "only before a change"
        u.show("show-copy-0"); u.shot("6-copies")
    if wrong: sys.exit("does not fit:\n" + "\n".join(wrong))
    print("ok", LANG, THEME)
finally:
    if disk: subprocess.run(["hdiutil", "detach", "-quiet", "-force", disk])
    shutil.rmtree(T, ignore_errors=True)
