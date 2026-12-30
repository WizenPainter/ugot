"""Whether everything fits on every page of the app, with the demo mail, in one language and as it is hardest: the smallest width with the largest text.
A server of one's own is in server.py, the phone in phone.py.
Build first: ./check.sh build --features driver.   Usage: pages.py [PICTURE_DIR] [LANGUAGE] [light|dark] [wide|laptop] [reading|adding|trouble]. The window stays hidden unless UGOT_TEST_SEE is set."""
import json, os, subprocess, sys, tempfile
import fits
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
DIR = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else tempfile.mkdtemp()
LANG = sys.argv[2] if len(sys.argv) > 2 else "en"
THEME = sys.argv[3] if len(sys.argv) > 3 else "light"
WIDE = "wide" in sys.argv[4:]
# What a laptop of 1366 by 768 leaves between the title of the window and the taskbar.
LAPTOP = "laptop" in sys.argv[4:]
WIDTH, HEIGHT, NAME = 1366 if LAPTOP else 1320 if WIDE else 980, 688 if LAPTOP else 980, f"{LANG}-{THEME}" + ("-laptop" if LAPTOP else "-wide" if WIDE else "")
words = json.load(open(f"{ROOT}/crates/core/lang/{LANG}.json", encoding="utf8")) if LANG != "en" else {}
if LANG == "es": words.update(json.load(open(f"{ROOT}/crates/core/lang/es-ES.json", encoding="utf8")))
def t(s, **k):
    s = words.get(s, s).split("||")[0]
    for a, b in k.items(): s = s.replace("{%s}" % a, b)
    return s
app, wrong, known, missed = None, [], [], []
# The sync status is being rebuilt (views/status.rs): what does not fit there is told, and is no failure yet.
STATUS = ("27", "52")
def start(*what):
    global app
    app = subprocess.Popen([os.environ.get("UGOT_TEST_APP", ROOT + "/target/app/debug/ugot"), "--demo", *what], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "UGOT_TEST_NIGHT": "1", "GPUI_KIT_DRIVER_SIZE": f"{WIDTH}x{HEIGHT}",
        **({} if "UGOT_TEST_SEE" in os.environ else {"UGOT_TEST_HIDDEN": "1"}), "UGOT_TEST_NO_BRIDGE": "1", "UGOT_TEST_LANG": LANG, "UGOT_TEST_THEME": THEME, "UGOT_TEST_SIZE": "100" if WIDE or LAPTOP else "130"})
    do("wait 1500", "frame 3")
def end(): do("quit"); app.wait(10)
def ask(line):
    app.stdin.write(line + "\n"); app.stdin.flush()
    while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
    return json.loads(r)
def do(*lines):
    for l in lines:
        r = ask(l)
        if not r["ok"]: missed.append(f"{l}: {r.get('error', '')[:120]}")
def elements(selector): return ask("find " + selector).get("elements", [])
# What opens over the page.
OVER = ("14", "16", "17", "18", "21")
def shot(n, again=False):
    path = f"{DIR}/{NAME}-{n}.png"
    for _ in range(40):
        if not elements("id:toast-text"): break
        do("wait 300", "frame 2")
    if n[:2] not in OVER: do(f"move {WIDTH - 3} {HEIGHT - 3}")  # or a tooltip is in the picture
    do("wait 250", "frame 3", f"screenshot {path}")
    bad = fits.check(elements, path, WIDTH, n[:2] in OVER)
    # The page may have changed between the picture and the measuring.
    if bad and not again: return shot(n, True)
    (known if n[:2] in STATUS else wrong).extend(f"{n}: {w}" for w in bad)
def click(label, more="", **k): do(f'click label:"{t(label, **k)}"{more}', "frame 3")
def palette(label): do("key cmd-k", "frame 2", "type " + t(label), "wait 400", "frame 2", "key enter", "frame 3")
def scrolled(n, times=6):
    """A long page, screen by screen, until nothing moves."""
    last = None
    do(f"scroll {WIDTH - 120} 600 0 99000", "frame 3")
    for i in range(times):
        shot(f"{n}-{i + 1}")
        now = open(f"{DIR}/{NAME}-{n}-{i + 1}.png", "rb").read()
        if now == last: os.remove(f"{DIR}/{NAME}-{n}-{i + 1}.png"); break
        last = now
        do(f"scroll {WIDTH - 120} 600 0 -520", "frame 3")
LONG = "Architecture and Interior Design Studio Hernandez"
def row(prefix, nth=0):
    at = [e for e in elements("role:button") if (e.get("id") or "").startswith(prefix) or prefix in "/".join(e["path"])]
    assert len(at) > nth, (prefix, [e["label"] for e in elements("role:button")])
    return at[nth]["bounds"]
def reading():
    start()
    shot("01-inbox")
    # Long names, open folders
    for p in ("scope-group", "scope-account"):
        b = row(p); do(f"click {b['x'] + b['width'] / 2} {b['y'] + b['height'] / 2} count=2", "frame 3", "key cmd-a", "type " + LONG, "frame 2")
        if p == "scope-group": shot("02-naming")
        do("key enter", "frame 3")
    # From the last up, as each one pushes down what is below it. The arrow is left of the number.
    body = elements("id:sidebar-body")[0]["bounds"]; floor = body["y"] + body["height"] - 4
    for i in reversed(range(sum("scope-account" in "/".join(e["path"]) for e in elements("role:button")))):
        b = row("scope-account", i)
        # With the next event and the calendar below it, the last ones have to be scrolled to.
        if (over := b["y"] + b["height"] - floor) > 0: do(f"scroll 90 {body['y'] + body['height'] / 2} 0 {-over}", "frame 3"); b = row("scope-account", i)
        do(f"click {b['x'] + b['width'] - 32 * (1 if WIDE or LAPTOP else 1.3)} {b['y'] + b['height'] / 2}", "frame 2")
    shot("03-sidebar"); do(f"scroll 90 {min(700, HEIGHT - 60)} 0 -900", "frame 3"); shot("04-sidebar-below"); do(f"scroll 90 {min(700, HEIGHT - 60)} 0 2000")
    do("key cmd-\\"); shot("05-rail"); do("key cmd-\\")
    # The list
    click("All accounts"); do("key tab", "frame 3"); shot("06-tab"); do("key shift-tab", "key shift-j", "key shift-j"); shot("07-selected"); do("key cmd-a"); shot("08-all"); do("key escape")
    do("key shift-u"); shot("09-unread"); do("key shift-u")
    for n, k in (("starred", "g s"), ("snoozed", "g h"), ("drafts", "g d"), ("sent", "g t"), ("archive", "g e"), ("spam", "g j"), ("trash", "g b")): do("key " + k); shot("10-" + n)
    do("key g i", "key /", "type zzzz", "wait 500"); shot("11-nothing"); do("key cmd-a", "key backspace", "key escape", "frame 2")
    click("All accounts")
    # Reading
    for i in range(6): do("key j", "key enter"); shot(f"12-mail-{i + 1}")
    do("key d"); shot("13-details"); do("key p"); shot("14-person"); do("key escape", "key cmd-f", "type a"); shot("15-find"); do("key escape", "key escape")
    for n, k in (("snooze", "h"), ("move", "v"), ("category", "l"), ("remind", "cmd-shift-h"), ("switch", "y"), ("palette", "cmd-k"), ("folder", "g l"), ("keys", "?")): do("key " + k); shot("16-" + n); do("key escape", "key escape")
    for n, c in (("block", "Block sender…"), ("newsletters", "Newsletters…"), ("zero", "Get to zero…"), ("new-folder", "New folder or label…"), ("timings", "Show timings"), ("source", "Show original message")): palette(c); shot("17-" + n); do("key escape", "key escape")
    palette("Show timings")
    do("click 400 300 right", "frame 4"); shot("18-menu"); do("key escape")
    # Writing
    do("key c", "frame 3"); shot("20-write"); do("type marta@example.com", "key tab", "type Hello", "key cmd-shift-l"); shot("21-later"); do("key escape", "key escape", "frame 3"); shot("22-draft")
    do("key g i", "key j", "key r"); shot("23-reply"); do("key escape", "key escape", "key a"); shot("24-reply-all"); do("key escape", "key escape", "key f"); shot("25-forward"); do("key escape", "key escape")
    do("key cmd-j"); shot("26-ask"); do("key escape")
    palette("Sync status"); scrolled("27-status"); do("key escape")
    # Settings
    do("key cmd-,", "frame 3")
    scrolled("30-accounts")
    do(f"scroll {WIDTH - 120} 600 0 9000", "frame 3"); click("Edit", " nth=0") if elements(f'label:"{t("Edit")}"') else None
    edit = [e for e in elements("role:button") if (e["label"] or "").startswith(t("Edit") + " ")]
    if edit: do(f'click label:"{edit[0]["label"]}"'); scrolled("31-edit", 3)
    click("New group"); shot("32-group")
    for i, tab in enumerate(["AI provider", "AI apps", "Appearance", "Shortcuts", "Scripts", "General", "Mail", "Snippets", "Flights"]):
        click(tab, " role:tab")
        scrolled(f"4{i}-{tab.lower().replace(' ', '-')}", 6)
        if tab == "AI apps": do(f'click label:"{t("Let AI apps on {here} use Ugot (MCP)", here=t("this Mac") if sys.platform == "darwin" else t("this computer"))}"'); scrolled("41-ai-apps-on")
        if tab == "AI provider":
            for p in ("custom", "ollama", "anthropic", "openai"):
                if elements("id:" + p): do("click id:" + p, "frame 3"); shot("40-ai-" + p)
        if tab == "Scripts": click("Offer my scripts for conversations"); shot("44-scripts-on")
    end()
def adding():
    """As far as it goes without a server."""
    start(); do("key cmd-,", "frame 3"); click("Add account"); shot("60-add"); click("More providers"); scrolled("60-add-all", 3)
    for name in ("Google", "Outlook", "iCloud", "Yahoo", "Fastmail", "Tuta", "Proton Mail", "Other"):
        do(f"scroll {WIDTH // 2} 600 0 {-99000 if name in ('Tuta', 'Other') else 99000}", "frame 3")
        if not elements(f'label:"{t(name)}"'): missed.append("no button " + name); continue
        do(f'click label:"{t(name)}"', "frame 4"); scrolled("61-" + name.lower().replace(" ", "-"), 4)
        if name == "Proton Mail": do(f'click label:"Bridge: {t("On a server")}"', "frame 3"); scrolled("62-bridge", 4)
        if name == "Other":
            for p in ("POP", "JMAP"): do(f'click label:"{t("Protocol")}: {p}"', "frame 3"); scrolled("63-" + p.lower(), 4)
        do(f'click label:"{t("Back")}"', "frame 3")
    end()
def trouble():
    for what in ("offline", "signin", "busy", "sending", "fetching", "past"):
        start(what); shot("50-" + what)
        if what == "sending": click("Outbox"); shot("51-outbox")
        palette("Sync status"); scrolled("52-" + what); end()
try:
    parts = {"reading": reading, "adding": adding, "trouble": trouble}
    for part in [p for p in parts if p in sys.argv] or parts: parts[part]()
finally:
    if app and app.poll() is None: app.kill()
for m in missed: print("missed:", m)
for k in sorted({k.split(": ", 1)[1] for k in known}): print("sync status:", k)
if missed: sys.exit("not everything was seen")
if wrong: sys.exit("does not fit:\n" + "\n".join(wrong))
print("ok", NAME)
