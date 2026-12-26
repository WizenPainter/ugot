"""Sets up a phone in the real window, with crates/mail/examples/phone.rs in its place, which reads the code from a screenshot.
Nothing listens outside this computer. Build first, both into target/app: cargo build -p ugot --features driver; cargo build -p ugot-mail --example phone.
Usage: phone.py [SCREENSHOT_DIR] [LANGUAGE] [narrow]. "narrow" is the smallest window with the largest text. The window stays hidden unless UGOT_TEST_SEE is set."""
import json, os, re, subprocess, sys, tempfile, time
import fits
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
DIR = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else tempfile.mkdtemp()
os.makedirs(DIR, exist_ok=True)
LANG = sys.argv[2] if len(sys.argv) > 2 else "en"
NARROW = "narrow" in sys.argv[3:]
WIDTH, NAME = (980, LANG + "-narrow") if NARROW else (1100, LANG)
words = json.load(open(f"{ROOT}/crates/core/lang/{LANG}.json", encoding="utf8")) if LANG != "en" else {}
# Plain "es" is Spain, whose file only holds what differs.
if LANG == "es": words.update(json.load(open(f"{ROOT}/crates/core/lang/es-ES.json", encoding="utf8")))
t = lambda s: words.get(s, s)
log = open(f"{DIR}/phone-{NAME}.log", "w+")
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server"], stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": f"{WIDTH}x980", "UGOT_TEST_THEME": "light", "UGOT_TEST_SIZE": "130" if NARROW else "100", "UGOT_TEST_NO_BRIDGE": "1", **({} if "UGOT_TEST_SEE" in os.environ else {"UGOT_TEST_HIDDEN": "1"}), "UGOT_TEST_PHONE": "1", "UGOT_TEST_LANG": LANG})
def do(*lines):
    for l in lines: app.stdin.write(l + "\n"); app.stdin.flush(); time.sleep(0.25)
def said(): return open(log.name, encoding="utf8").read()
def elements(selector):
    n = len(said()); app.stdin.write(f"find {selector}\n"); app.stdin.flush()
    for _ in range(400):
        for l in said()[n:].splitlines(True):
            if '"count":' in l and l.endswith("\n"): return json.loads(l)["elements"]
        time.sleep(0.02)
    sys.exit(f"no answer: {selector}")
wrong = []
def shot(n, again=False):
    path = f"{DIR}/{NAME}-{n}.png"
    if os.path.exists(path): os.remove(path)
    do(f"screenshot {path}")
    for _ in range(40):
        if not (os.path.exists(path) and os.path.getsize(path)): time.sleep(0.1); continue
        time.sleep(0.2); bad = fits.check(elements, path, WIDTH, n == "palette")  # which lies over the columns
        # The page may have changed between the picture and the measuring.
        if bad and not again: return shot(n, True)
        wrong.extend(f"{n}: {w}" for w in bad); return path
    sys.exit(f"no picture {n}")
def until(find, text):
    for _ in range(40):
        do(find)
        if text in said(): return
    sys.exit(f"never seen: {text}")
def click(label): do(f'click label:"{t(label)}"')
def there(id):
    """Whether this is in the window right now."""
    n = len(said()); do(f"find id:{id}")
    for _ in range(40):
        if '"count":' in said()[n:]: return f'"{id}"' in said()[n:]
        time.sleep(0.1)
def open_page(picture=None):
    # The window is a real one: on a Mac that is in use, a key may go astray.
    for again in range(3):
        do("key cmd-k", "type " + t("Set up your phone"))
        if picture: shot(picture)
        do("key enter")
        if any(there("phone-warning") for _ in range(8)): return
        print("the page did not open, once more", again); do("key escape")
    sys.exit("the page does not open")
def phone(code, name="iPhone"): return subprocess.Popen([ROOT + "/target/app/debug/examples/phone", code, name], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf8")
def number(p):
    line = p.stdout.readline(); m = re.fullmatch(r"code (\d{3} \d{3}) on \w+\n", line); assert m, line; return m[1]
try:
    time.sleep(2.5)
    open_page("palette"); shot("choose")
    # In the dark the code has to be readable as well.
    for theme in ["light", "dark"]:
        if theme == "dark":
            do("key escape", "key escape", "key cmd-k", "type " + t("Switch between light and dark"), "key enter"); open_page(); shot("choose-dark")
            do('click label:"home@example.com"')
        do("scroll 550 600 0 -1500", "frame 3"); click("Show the code"); time.sleep(0.5); picture = shot("code-" + theme)
        p = phone(picture); code = number(p)
        until("find id:phone-number", code); shot("ask-" + theme)
        assert p.poll() is None, "nothing goes out before it is allowed"
        if theme == "light":
            click("Refuse"); until("find id:phone-over", t("You refused. Nothing was sent.")); shot("refused")
            out = p.stdout.read(); assert "failed: It was not allowed" in out and "@" not in out, out
        else:
            click("Allow"); out = p.stdout.read(); until(f'find label:"{t("Done")}"', f'"label":"{t("Done")}"'); shot("done")
            assert out.splitlines() == ["ready: alex@example.com (Studio) with password", "sign in: alex.demo@example.org (Gmail) without password", "password: alex@example.net (Proton) without password", "done"], out
    late = phone(picture).stdout.read(); assert "failed: Your computer did not answer" in late, "the code works once: " + late
    click("Done"); open_page(); do("scroll 550 600 0 -1500", "frame 3"); click("Use a server with Bridge"); time.sleep(0.5); shot("server"); do('find label:"' + t("Server with Bridge") + '"')
    assert f'"label":"{t("Server with Bridge")}"' in said()
    assert '"ok":false' not in said(), "something could not be pressed"
    assert "test secret" not in said() and "ugot://" not in said(), "nothing of it belongs in the log"
    do("quit"); app.wait(10)
    if wrong: sys.exit("does not fit:\n" + "\n".join(wrong))
    print("ok", NAME)
finally:
    if app.poll() is None: app.kill()
