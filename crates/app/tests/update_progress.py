"""The bar of an update: a slow download from this computer fills it, and what came is refused, because nobody signed it.
Build first: ./check.sh build --features driver. Usage: update_progress.py [PICTURE_DIR] [LANGUAGE] [light|dark] [narrow]. Only on a Mac."""
import http.server, json, os, shutil, subprocess, sys, tempfile, threading, time
import fits
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
DIR = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else tempfile.mkdtemp()
LANG = sys.argv[2] if len(sys.argv) > 2 else "en"
THEME = sys.argv[3] if len(sys.argv) > 3 else "light"
NARROW = "narrow" in sys.argv[4:]
WIDTH, ALL, PARTS = 980 if NARROW else 1280, 8 * 1024 * 1024, 32
os.makedirs(DIR, exist_ok=True)
words = json.load(open(f"{ROOT}/crates/core/lang/{LANG}.json", encoding="utf8")) if LANG != "en" else {}
t = lambda s, **k: words.get(s, s).format(**k)
T = tempfile.mkdtemp(prefix="ugot-progress-")
class Slow(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        assert self.path == "/v9.9.9/Ugot.dmg", self.path
        self.send_response(200); self.send_header("Content-Length", str(ALL)); self.end_headers()
        for _ in range(PARTS): self.wfile.write(b"x" * (ALL // PARTS)); self.wfile.flush(); time.sleep(0.15)
    def log_message(self, *a): pass
web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Slow); threading.Thread(target=web.serve_forever, daemon=True).start()
MACOS = T + "/Ugot.app/Contents/MacOS"
os.makedirs(MACOS); shutil.copy(ROOT + "/target/app/debug/ugot", MACOS)
app = subprocess.Popen([MACOS + "/ugot", "--demo"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env={**os.environ, "UGOT_TEST_HIDDEN": "1", "UGOT_TEST_NO_BRIDGE": "1", "GPUI_KIT_DRIVER": "stdin",
    "GPUI_KIT_DRIVER_SIZE": f"{WIDTH}x800", "UGOT_TEST_LANG": LANG, "UGOT_TEST_THEME": THEME, "UGOT_TEST_SIZE": "130" if NARROW else "100", "UGOT_TEST_UPDATE": "9.9.9", "UGOT_TEST_FILES": f"http://127.0.0.1:{web.server_port}"})
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended: " + l
        r = json.loads(r); assert r["ok"], (l, r)
    return r
find = lambda what: do("find " + what)["elements"]
def until(what, wait=20):
    end = time.time() + wait
    while not (e := find(what)): assert time.time() < end, "never seen: " + what; do("wait 100", "frame 2")
    return e[0]
wrong = []
def shot(name):
    path = f"{DIR}/{LANG}-{THEME}{'-narrow' if NARROW else ''}-{name}.png"
    do("screenshot " + path); wrong.extend(f"{name}: {w}" for w in fits.check(find, path, WIDTH, False))
try:
    ready = f'label:"{t("Update to {v}", v="9.9.9")}"'
    until(ready); do("click " + ready, "frame 3")
    loading = t("Downloading {name}", name="Ugot 9.9.9")
    sizes = []
    until("id:update-size")
    while e := find("id:update-size"):
        assert find("id:update")[0]["label"] == loading
        sizes.append(e[0]["bounds"]["width"])
        if len(sizes) == 5: do("move 600 5", "frame 2"); shot("loading")
        do("wait 200", "frame 2")
    assert len(sizes) >= 5, sizes
    # What came is no disk image. The button is back, and nothing was installed.
    said = until("id:toast-text")["label"]; assert t("The update could not be opened") in said, said
    until(ready)
    while find("id:toast-text"): do("wait 300", "frame 2")  # it lies over the columns
    shot("refused")
    left = [d for d in os.listdir(tempfile.gettempdir()) if d.startswith(f"ugot-update-{app.pid}-")]; assert not left, left
    if wrong: sys.exit("does not fit:\n" + "\n".join(wrong))
    print("ok", LANG, THEME)
finally:
    app.kill(); web.shutdown(); shutil.rmtree(T, ignore_errors=True)
