"""People: the card, copying addresses, the header, and the composer, in the real window with the demo mail.
Build first: ./check.sh build --features driver.   Usage: people.py [SCREENSHOT_DIR]
It copies for real, so it keeps everything on the clipboard and puts it back."""
import json, os, subprocess, sys, tempfile
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
CLIP = r"""ObjC.import('AppKit');
function run([what, file]) { const p = $.NSPasteboard.generalPasteboard;
  if (what == 'text') return ObjC.unwrap(p.stringForType('public.utf8-plain-text')) || '';
  if (what == 'save') { const all = $.NSMutableArray.array; const items = p.pasteboardItems;
    for (let i = 0; i < items.count; i++) { const it = items.objectAtIndex(i), d = $.NSMutableDictionary.dictionary;
      for (let j = 0; j < it.types.count; j++) { const t = it.types.objectAtIndex(j), v = it.dataForType(t); if (!v.isNil()) d.setObjectForKey(v, t) } all.addObject(d) }
    return String(all.writeToFileAtomically(file, true)) }
  const all = $.NSArray.arrayWithContentsOfFile(file), out = $.NSMutableArray.array;
  for (let i = 0; i < all.count; i++) { const d = all.objectAtIndex(i), it = $.NSPasteboardItem.alloc.init, k = d.allKeys;
    for (let j = 0; j < k.count; j++) it.setDataForType(d.objectForKey(k.objectAtIndex(j)), k.objectAtIndex(j)); out.addObject(it) }
  p.clearContents; if (out.count) p.writeObjects(out); return 'true' }"""
def clip(*a): return subprocess.run(["osascript", "-l", "JavaScript", "-e", CLIP, *a], capture_output=True, text=True, check=True).stdout[:-1]
kept = tempfile.mkdtemp() + "/clip"; assert clip("save", kept) == "true"

def start(size):
    global app
    app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--demo"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                           env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size})
    do("wait 1500", "frame 3")
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
    return r
def shot(n):
    do("frame 4")
    if SHOTS: do(f"screenshot {SHOTS}/{n}.png")
def shows(label, yes=True):
    do("frame 3"); assert (do(f'find label:"{label}"')["count"] > 0) == yes, (label, "is missing" if yes else "should not be there")
def value(label, want, nth=0):
    do("frame 3"); got = do(f'find label:"{label}"')["elements"][nth]["value"]; assert got == want, (label, got, want)
def copied(want): do("frame 3"); got = clip("text"); assert got == want, (got, want)

def card():
    do("move 290 104", "wait 900"); shot("list-address")
    do("key p"); shows("Copy address"); shot("card")
    do('click label:"Copy address"'); copied("marta@studio.example"); shot("copied")
    shows("With name", True); do('click label:"With name"'); copied("Marta Lind <marta@studio.example>")
    do('click label:"Rename"', "frame 3", "key cmd-a", 'type "Marta the architect"', "key enter"); shot("renamed")
    do("key escape"); shows("With name", False); shot("list-renamed")
    do("key shift-c"); copied("marta@studio.example")
    do("key d"); shot("details")
def composer():
    do("key c"); shows("Send")
    do('type "lind"', "frame 3", "key enter"); value("To", ""); shot("chip")
    # Several at once, one of them wrong.
    subprocess.run(["pbcopy"], input='"Weber, Jo" <jo@weber.example>; ana@x, bo@people.example', text=True)
    do("key cmd-v"); value("To", ""); shot("pasted")
    # Backspace takes them away one at a time; a double click makes one text again.
    do("key backspace backspace"); shot("erased")
    x = do('find label:"To"')["elements"][0]["bounds"]
    do(f"click {x['x'] - 40} {x['y'] + x['height'] / 2} count=2"); value("To", '"Weber, Jo" <jo@weber.example>'); shot("editing")
    do("key tab", 'type "Plan"', "key tab", 'type "Hi there"'); value("Subject", "Plan"); value("Message", "Hi there")
    do("key shift-alt-left cmd-b"); value("Message", "Hi **there**"); do("key cmd-b"); value("Message", "Hi there"); do("key cmd-i"); value("Message", "Hi _there_")
    do("key end enter", "key cmd-shift-8", 'type "one"', "key enter", 'type "two"', "key enter enter", 'type "I attached it"'); value("Message", "Hi _there_\n- one\n- two\nI attached it"); shot("formatted")
    do("key cmd-z cmd-z cmd-z"); do("key cmd-shift-z cmd-shift-z cmd-shift-z"); value("Message", "Hi _there_\n- one\n- two\nI attached it")
    shows("Send anyway", False); do("key cmd-enter"); shows("Send anyway"); shot("doubt")
    do('click label:"Not yet"'); shows("Send anyway", False)
    do("key escape"); shows("Send", False)
def reply():
    do("key a"); shows("Send"); shot("reply")
    # The person in To, dragged to Bcc, where a double click shows who it is.
    box = lambda l: do(f'find label:"{l}"')["elements"][0]["bounds"]
    x = box("Bcc")["x"] + 30; to, bcc = box("To"), box("Bcc")
    do(f"drag {x} {to['y'] + 12} {x} {bcc['y'] + 12} steps=6"); shot("dragged")
    do(f"click {x} {box('Bcc')['y'] + 12} count=2"); value("Bcc", "Marta the architect <marta@studio.example>"); do("key enter")
    do(f"click {x} {box('Bcc')['y'] + 12} right"); shot("chip-menu"); do("key escape")
    do('click label:"Edit"'); shows("Original message text"); shot("quote-edited")
    do('click label:"As it came"'); shows("Original message text", False)
    do('click label:"Remove"'); shows("Put back"); shot("quote-removed"); do('click label:"Put back"'); shows("Edit")
    do("key escape"); shows("Send", False)
try:
    for size in ("1320x840", "980x560"):
        if SHOTS: os.makedirs(f"{sys.argv[1]}/{size}", exist_ok=True); SHOTS = f"{sys.argv[1]}/{size}"
        start(size); card(); composer(); reply(); do("quit"); app.wait(5)
    print("ok")
finally:
    clip("load", kept); os.remove(kept)
    if app.poll() is None: app.kill()
