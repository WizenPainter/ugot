"""Flights in the real window with a made-up trip and a made-up booking: adding one by hand, by typing and from a mail, the question
when to be at the airport, the card, news, deleting, and the settings, where everything is off. Nobody is asked anything,
but a made-up service on this computer.
Build first: ./check.sh build --features driver.   Usage: flights.py [SCREENSHOT_DIR] [settings|fill]"""
import sys
sys.path.pop(0)   # calendar.py beside this file would hide Python's own from what is imported here
import base64, http.server, io, json, os, struct, subprocess, threading, time, zipfile, zlib
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
failed = 0
class App:
    def __init__(self, size, text, lang, theme, *args):
        self.wide, self.tall = map(int, size.split("x"))
        self.text, self.name = text, f"{size}-{text}-{lang}"
        self.p = subprocess.Popen([os.environ.get("UGOT_TEST_APP", ROOT + "/target/app/debug/ugot"), *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                                  env={**os.environ, "TZ": "Europe/Berlin", "UGOT_TEST_REGION": "de-DE", "UGOT_TEST_LANG": lang, "UGOT_TEST_THEME": theme, "UGOT_TEST_SIZE": str(text), "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size})
        time.sleep(1); self.do("frame 3")
    def do(self, *lines):
        for l in lines:
            self.p.stdin.write(l + "\n"); self.p.stdin.flush()
            while not (r := self.p.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
            r = json.loads(r); assert r["ok"], (l, r)
        return r
    def shot(self, n):
        if SHOTS: self.do("frame 4", f"screenshot {SHOTS}/flights-{self.name}-{n}.png")
    def find(self, t): return self.do("frame 2", "find " + t)["elements"]
    def one(self, t): e = self.find(t); return e[0]["bounds"] if e else None
    def label(self, t): return (self.find(t) or [{}])[0].get("label") or ""
    def field(self, i): return [e.get("value") or "" for e in self.find("role:textinput within=event-panel")][i]
    def events(self, t): return [e for e in self.find("role:button within=calendar-pane") if t in (e["label"] or "")]
    def clear(self):
        """The bar that offers undo lies over the lower events for a while."""
        end = time.time() + 15
        while self.find("id:toast-text") and time.time() < end: time.sleep(0.3)
    def open(self, t):
        # One over midnight is there twice, and half of it may be scrolled away.
        self.clear(); top = 1.25 * self.text
        see = lambda: next((b for e in self.events(t) if (b := e["bounds"])["y"] < self.tall - 40 and b["y"] + b["height"] > top + 20), None)
        if not see(): self.do(f"scroll {self.wide - 60} 300 0 9000", "frame 4")
        for _ in range(20):
            if see(): break
            self.do(f"scroll {self.wide - 60} 300 0 -150", "frame 4")
        b = see()
        self.do(f'click {b["x"] + 14:.0f} {max(b["y"], top) + 12:.0f}', "wait 200", "frame 5")
    def check(self, what, f, wait=5):
        global failed
        end = time.time() + wait
        while not (ok := bool(f())) and time.time() < end: self.do("frame 2"); time.sleep(0.1)
        failed += not ok
        print("ok  " if ok else "FAIL", self.name, what, flush=True)
        if not ok: self.shot(f"FAIL-{failed}")
    def press(self, t, box="id:event-panel"):
        """In a small window it has to be scrolled to first."""
        if self.wide < 1000: self.clear()
        p = self.one(box); at = f'{p["x"] + p["width"] / 2:.0f} {p["y"] + p["height"] / 2:.0f}'
        seen = lambda b: b and b["y"] > p["y"] + 30 and b["y"] + b["height"] < p["y"] + p["height"] - 50
        if not seen(self.one(t)):
            self.do(f"scroll {at} 0 4000", "frame 2")
            for _ in range(160):
                if seen(self.one(t)): break
                self.do(f"scroll {at} 0 -40", "frame 2")
        self.do(f"click {t}", "wait 150", "frame 4")
    def inside(self, t):
        b = self.one(t); return b and b["x"] >= -1 and b["y"] >= -1 and b["x"] + b["width"] <= self.wide + 1 and b["y"] + b["height"] <= self.tall + 1
    def __enter__(self): return self
    def __exit__(self, *e): self.p.kill()

# Window, size of the text, language, theme.
for size, text, lang, theme in () if {"settings", "fill", "airline"} & set(sys.argv) else (("1320x840", 100, "en", "light"), ("760x480", 130, "de", "dark"), ("760x480", 100, "fr", "light"), ("1100x700", 130, "ja", "dark")):
    with App(size, text, lang, theme, "--demo", "calendar") as a:
        en = lang == "en"
        a.do("key g", "key c", "wait 300", "frame 4", "key shift-c", "wait 200", "frame 4"); a.press("id:event-flight")
        a.check("a new event can be a flight, and the booking in the mail is offered", lambda: a.find("id:flight-offer-0")); a.shot("form")
        a.check("nothing can be added yet", lambda: a.find("id:flight-save")[0]["disabled"] is not False)
        # Only the keyboard: number, airports by their beginning, and the times.
        a.do('type "ZZ 71"', "key enter", "frame 3", 'type "frankf"', "frame 3"); a.shot("airports")
        a.do("key enter", "frame 3", 'type "gru"', "key enter", "frame 4")
        a.check("airports are found by city and by code", lambda: a.field(1).startswith("FRA") and a.field(2).startswith("GRU"))
        a.check("what is missing is said", lambda: a.find("id:flight-missing"))
        a.press("id:flight-code-field") if a.find("id:flight-code-field") else None
        a.do("key escape", "frame 3", "key escape", "frame 3")
        a.check("Escape lets it go", lambda: not a.find("id:event-panel"))

        # In one line.
        if a.wide > 1000:
            a.do("key c", "frame 3", 'type "LH 71 14 jan FRA-GRU 22:05 5:50"', "frame 4"); a.shot("typed")
            a.do("key enter", "wait 200", "frame 4")
            a.check("typed as an event it opens as a flight", lambda: a.field(0) == "LH 71" and a.field(3) == "22:05" and a.field(4) == "05:50")
            a.check("with its true length", lambda: "11" in a.label("id:flight-length") and "45" in a.label("id:flight-length")); a.shot("question")
            if en:
                a.check("and a recommended time", lambda: a.label("id:flight-there") == "At the airport: 19:15, recommended")
                a.check("it says that nothing was measured", lambda: "no measured waiting time" in str(a.find("id:flight-busy")) or a.find("id:flight-busy"))
                a.do("click id:flight-there", "wait 150", "frame 4", 'type "18:40"', "frame 3", "key enter", "wait 150", "frame 4")
                a.check("the user can choose another", lambda: a.label("id:flight-there") == "At the airport: 18:40, chosen by you"); a.shot("own")
                a.press("id:there-back"); a.check("and go back", lambda: "19:15" in a.label("id:flight-there"))
                a.press("id:flight-why"); a.check("the reasons add up", lambda: sum(int(e["label"].split()[0]) for e in a.find("role:listitem within=event-panel")) == 170)
                a.press("id:luggage-hand"); a.press("id:flight-more"); a.press("id:flight-online"); a.shot("more")
                a.check("hand luggage and online check-in give time", lambda: "19:50" in a.label("id:flight-there"))
                a.press("id:margin-more"); a.check("the margin takes some", lambda: "19:45" in a.label("id:flight-there"))
                a.press("id:flight-travel"); a.do('type "40"', "frame 3", "key enter", "wait 150", "frame 4")
            a.do("click id:flight-save", "wait 300", "frame 5")
            a.check("it is in the calendar", lambda: a.events("LH 71") and a.find("id:trip-fly") and a.find("id:trip-be"))
            if en:
                a.check("with the way there", lambda: "19:05" in a.label("id:trip-go")); a.shot("added")
                a.do("click id:trip-go", "wait 200", "frame 4"); a.check("each part shows the same card", lambda: a.label("id:event-panel") == "Flight LH 71")
                a.press("id:luggage-checked"); a.check("a choice moves the events at once", lambda: "18:30" in a.label("id:trip-go")); a.shot("moved")
                a.do("click id:event-delete", "wait 200", "frame 4"); a.check("one part goes alone", lambda: len(a.events("Leave for the airport: Frankfurt")) == 1 and a.events("LH 71"))
            a.do("key escape", "key escape", "frame 3"); a.open("LH 71")
            a.do("click id:event-delete", "wait 200", "frame 4"); a.shot("delete"); a.check("the flight asks once", lambda: a.find("id:ok"))
            a.do("click id:ok", "wait 300", "frame 4"); a.check("and takes all with it", lambda: not a.events("LH 71"))
            a.do("key cmd-z", "wait 300", "frame 4"); a.check("undo brings all back", lambda: a.events("LH 71"))

            if en:
                # What to do next on the day of a trip is to leave, and not to fly.
                t = time.time() + 218 * 60; os.environ["TZ"] = "Europe/Berlin"; getattr(time, "tzset", lambda: os.environ.pop("TZ"))()  # Windows is set to it as a whole
                t -= t % 300; at = lambda s: time.strftime("%H:%M", time.localtime(s))
                a.do("key escape", "key escape", "key c", "frame 3", f'type "LH 72 {time.strftime("%d %b", time.localtime(t)).lower()} FRA-GRU {at(t)} {at(t + 28800)}"', "frame 3", "key enter", "wait 200", "frame 4")
                a.press("id:luggage-checked"); a.press("id:flight-more"); a.press("id:flight-travel"); a.do('type "40"', "frame 3", "key enter", "wait 150", "frame 4", "click id:flight-save", "wait 2500", "frame 5")
                a.check("the sidebar says when to leave", lambda: "Leave for the airport: Frankfurt" in a.label("id:next-event") and "minute" in a.label("id:next-event")); a.shot("next")
        # The trip that is there already.
        a.do("key escape", "key escape", "frame 2", "key d", "key t", "wait 300", "frame 3")
        days = time.localtime().tm_wday
        for _ in range(16 - days): a.do("key j", "frame 1")
        a.do("wait 400", "frame 4"); a.open("ZZ 214"); a.shot("card")
        a.check("the card has both ends", lambda: "Frankfurt" in a.label("id:flight-leaves") and ("Lis" in a.label("id:flight-lands")) and a.inside("id:event-panel"))
        a.check("and names for all that can be pressed", lambda: all(e["label"] for e in a.find("role:button within=event-panel")))
        a.check("a short connection, booked together", lambda: a.find("id:flight-next-0") and a.find("id:flight-together"))
        if a.wide > 1000: a.check("the events of the trip stand beside the panel", lambda: all(e["bounds"]["x"] + e["bounds"]["width"] <= a.one("id:event-panel")["x"] + 1 for t in ("ZZ 214", "ZZ 88") for e in a.events(t)))
        # Not pressed: it would write to the clipboard of whoever works here.
        a.check("the reservation code can be copied", lambda: len(a.find("id:flight-copy")) == 1 and a.label("id:flight-copy"))
        a.check("news is shown and not taken in by itself", lambda: a.find("id:flight-news") and "16:45" in a.label("id:trip-fly"))
        a.press("id:flight-take"); a.check("one click does that", lambda: not a.find("id:flight-news") and "17:10" in a.label("id:trip-fly")); a.shot("taken")
        a.press("id:flight-edit"); a.check("it can be changed in the same fields", lambda: a.field(0) == "ZZ 214" and a.find("id:flight-save")); a.shot("edit")
        a.do("key escape", "key escape", "frame 3"); a.check("Escape goes back to the card", lambda: a.find("id:trip-fly") or not a.find("id:flight-save"))

        # The booking in the mail.
        a.do("key escape", "key escape", "frame 2", "key g", "key i", "wait 300", "frame 3")
        for _ in range(8):
            if a.find("id:flight-bar"): break
            a.do("key j", "wait 400", "frame 4")
        a.check("the mail with a booking says so above itself", lambda: "ZZ 305" in a.label("id:flight-bar") and a.find("id:flight-add")); a.shot("mail")
        if a.wide > 1000: a.do("click id:flight-hint-use", "wait 100", "frame 3")
        a.do("click id:flight-add", "wait 300", "frame 4"); a.check("one click adds it", lambda: a.find("id:flight-show-0")); a.shot("mail-added")
        a.do("key cmd-z", "wait 300", "frame 4"); a.check("and undo takes it out", lambda: a.find("id:flight-add"))

# With the engine and a made-up mail server: a booking arrives, and what the services say before one is turned on.
soon = time.localtime(time.time() + 20 * 86400)
booking = {"@context": "http://schema.org", "@type": "FlightReservation", "reservationNumber": "EXMPL2", "reservationFor": {"@type": "Flight", "flightNumber": "412", "airline": {"@type": "Airline", "name": "Example Air", "iataCode": "ZZ"},
    "departureAirport": {"@type": "Airport", "iataCode": "HAM"}, "arrivalAirport": {"@type": "Airport", "iataCode": "ZRH"}, "departureTime": time.strftime("%Y-%m-%dT08:15:00+01:00", soon), "arrivalTime": time.strftime("%Y-%m-%dT09:45:00+01:00", soon)}}
raw = f"From: Example Air <booking@example-air.example>\r\nTo: Jay <me@test.dev>\r\nSubject: Your booking\r\nMessage-ID: <b1@x>\r\nDate: {formatdate()}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Thank you.</p><script type=\"application/ld+json\">{json.dumps(booking)}</script>"
def png(size, colour):
    """A made-up airline: a round sign with a stripe."""
    inside = lambda x, y: (x - size / 2) ** 2 + (y - size / 2) ** 2 < (size * 0.46) ** 2
    dot = lambda x, y: b"\0\0\0\0" if not inside(x, y) else b"\xff\xff\xff\xff" if abs(x + y - size) < size * 0.12 else colour + b"\xff"
    rows = b"".join(b"\0" + b"".join(dot(x, y) for x in range(size)) for y in range(size))
    chunk = lambda k, d: struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
def boarding(facts):
    f = io.BytesIO()
    with zipfile.ZipFile(f, "w", zipfile.ZIP_DEFLATED) as z: z.writestr("icon.png", b"x"); z.writestr("icon@2x.png", png(87, b"\x0f\x8a\x7a")); z.writestr("pass.json", json.dumps(facts))
    return f.getvalue()
facts = {"boardingPass": {"transitType": "PKTransitTypeAir"}, "semantics": {"airlineCode": "ZZ", "flightNumber": 412, "departureAirportCode": "HAM", "destinationAirportCode": "ZRH", "departureGate": "C7", "departureTerminal": "2", "seats": [{"seatNumber": "3A"}],
    "originalDepartureDate": time.strftime("%Y-%m-%dT08:15+01:00", soon), "originalArrivalDate": time.strftime("%Y-%m-%dT09:45+01:00", soon)}}
part = lambda b: f"--B\r\nContent-Type: application/vnd.apple.pkpass; name=\"pass.pkpass\"\r\nContent-Disposition: attachment; filename=\"pass.pkpass\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{base64.b64encode(b).decode()}\r\n"
letter = lambda id, subject, b, ago: {"raw": f"From: Example Air <booking@example-air.example>\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {formatdate(time.time() - ago)}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nHave a good trip.\r\n{part(b)}--B--\r\n", "internaldate": formatdate(time.time() - ago)}
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": [{"raw": raw, "internaldate": formatdate()}, letter("p1", "Your boarding pass", boarding(facts), 3600), letter("p2", "Broken pass", b"PK\x03\x04 nothing", 7200)]}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Junk": box("\\Junk")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
for size, text, lang, theme in () if {"fill", "airline"} & set(sys.argv) else (("1320x840", 100, "en", "light"), ("900x600", 130, "de", "dark")):
    srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    try:
        ports = json.loads(srv.stdout.readline())
        with App(size, text, lang, theme, "--test-server", str(ports["imap"]), str(ports["smtp"])) as a:
            a.do("wait 2500", "frame 4", "key enter", "wait 600", "frame 4")
            a.check("a booking that arrives is offered", lambda: "ZZ 412" in a.label("id:flight-bar")); a.shot("arrived")
            a.do("click id:flight-add", "wait 300", "frame 4"); a.check("and added", lambda: a.find("id:flight-show-0"))
            # The boarding pass knows more, and the user keeps it or not.
            a.do("key j", "wait 900", "frame 4"); a.check("a boarding pass is not read by itself", lambda: a.find("id:flight-pass-0") and not a.find("id:event-panel")); a.shot("pass")
            a.do("click id:flight-pass-0", "wait 900", "frame 5"); a.check("it opens the flight that is there", lambda: a.field(0) == "ZZ 412" and "C7" in a.label("id:flight-said") and any("3A" == a.field(i) for i in range(4, 7))); a.check("with the picture on the pass", lambda: a.label("id:airline-picture") == "ZZ"); a.shot("pass-read")
            a.do("click id:flight-save", "wait 400", "frame 5"); a.check("and the card has the gate", lambda: any("C7" in (a.label(f"id:flight-fact-{i}")) for i in range(4))); a.check("which stays with it", lambda: a.find("id:airline-picture")); a.shot("pass-kept")
            a.do("key escape", "key escape", "key g", "key i", "wait 300", "frame 3")
            for _ in range(3): a.do("key j", "wait 300", "frame 3")   # The last one in the list.
            a.do("wait 700", "frame 3")
            a.do("click id:flight-pass-0", "wait 900", "frame 5"); a.check("one that is broken says so", lambda: a.find("id:toast-text") and not a.find("id:event-panel")); a.shot("pass-broken")
            a.do("key cmd-,", "wait 300", "frame 4")
            tab = {"en": "Flights", "de": "Flüge"}[lang]
            a.do(f'click role:tab label:"{tab}"', "wait 200", "frame 4"); a.shot("settings")
            on = lambda n: next((e for e in a.find("role:switch") if (e["label"] or "").startswith(n)), None)
            a.check("every service is there", lambda: all(on(n) for n in ("AeroDataBox", "FAA", "Swedavia")) and len([e for e in a.find("role:switch") if "AeroDataBox" in (e["label"] or "")]) == 1)
            a.press("id:service-on-swedavia", "id:settings-body"); a.check("turning one on asks for a key first", lambda: a.find("id:service-key-save")); a.shot("key")
    finally: srv.kill()
# "Fill this in": from the mail and the calendar, and then from a made-up service.
class Service(http.server.BaseHTTPRequestHandler):
    status, body, wait, asked = 200, [], 0, []
    def do_GET(self):
        Service.asked.append(self.path); time.sleep(Service.wait)
        b = json.dumps(Service.body).encode(); self.send_response(Service.status); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def log_message(self, *a): pass
MONTHS = "Januar Februar März April Mai Juni Juli August September Oktober November Dezember".split()
when = lambda days: time.localtime(time.time() + days * 86400)
end = lambda code, t, **more: {"airport": {"iata": code}, "scheduledTime": {"utc": t}, **more}
def leg(a, b, days, status="Expected"):
    d = time.strftime("%Y-%m-%d", when(days))
    return {"departure": end(a, d + " 11:05Z", terminal="1"), "arrival": end(b, d + " 13:20Z"), "status": status, "number": "ZZ 505"}
only = {**facts, "semantics": {**facts["semantics"], "flightNumber": 413, "seats": [{"seatNumber": "7D"}]}}
storage["INBOX"]["messages"] += [letter("p3", "Your boarding pass", boarding(only), 9000), {"raw": f"From: Kim <kim@people.example>\r\nTo: Jay <me@test.dev>\r\nSubject: Friday\r\nMessage-ID: <n1@x>\r\nDate: {formatdate(time.time() - 9500)}\r\n\r\nI land with ZZ 777, see you there.", "internaldate": formatdate()}]
for size, text, lang, theme in () if "airline" in sys.argv else (("1320x840", 100, "en", "light"), ("1100x700", 130, "de", "dark")):
    srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Service); threading.Thread(target=web.serve_forever, daemon=True).start()
    os.environ["UGOT_TEST_FLIGHTS"] = f"http://127.0.0.1:{web.server_port}"
    en = lang == "en"
    try:
        ports = json.loads(srv.stdout.readline())
        with App(size, text, lang, theme, "--test-server", str(ports["imap"]), str(ports["smtp"])) as a:
            said = lambda: a.label("id:flight-said")
            def form(number, days=None):
                a.do("key escape", "key escape", "key escape", "frame 2", "key g", "key c", "wait 200", "frame 3", "key shift-c", "wait 200", "frame 4"); a.press("id:event-flight")
                if number: a.do(f'type "{number}"', "frame 2")
                if days is not None: a.press("id:start-day"); a.do("key cmd-a", f'type "{when(days).tm_mday}{time.strftime(" %b", when(days)) if en else ". " + MONTHS[when(days).tm_mon - 1]}"', "frame 2", "key enter", "wait 150", "frame 4"); a.check("the day is chosen", lambda: str(when(days).tm_year) in a.label("id:start-day") and f" {when(days).tm_mday}" in a.label("id:start-day"))
            def fill(): a.press("id:flight-auto"); a.do("wait 500", "frame 4")
            def case(what, n, f, wait=15): a.check(what, f, wait); a.shot("fill-" + n)
            a.do("wait 3000", "frame 4")
            form(""); fill(); case("without a number it says so", "no-number", lambda: "LH 506" in said() and not a.find("id:flight-set-up"))
            form("LH 506", 40); fill(); case("nothing in the mail is said in the form", "nothing", lambda: "LH 506" in said() and a.find("id:flight-set-up") and a.find("id:event-panel"))
            if en: a.check("in two sentences", lambda: said() == "Nothing about LH 506 in your mail.\nTo look up times, Ugot needs a flight data service.")
            day = a.label("id:start-day"); a.press("id:flight-set-up"); a.do("wait 300", "frame 4")
            a.check("its button leads to the settings", lambda: a.find("id:service-on-flights")); a.shot("fill-settings")
            a.do("key escape", "wait 300", "frame 4"); case("and back all is as it was", "back", lambda: a.field(0) == "LH 506" and a.label("id:start-day") == day)
            form("ZZ 412"); fill(); case("the booking in the mail fills all, with its day", "mail", lambda: a.field(1).startswith("HAM") and a.field(2).startswith("ZRH") and a.field(3) == "08:15" and "Example Air" in said() or "example-air" in said())
            a.do("key cmd-z", "wait 200", "frame 4"); a.check("one undo empties it", lambda: a.field(0) == "ZZ 412" and not a.field(1) and not a.field(2) and not a.find("id:flight-unfill"))
            form("ZZ 412", 27); fill(); case("on another day it is only offered", "other-day", lambda: a.find("id:flight-take-other") and not a.field(1) and "08:15" in said())
            a.press("id:flight-take-other"); case("and then named a proposal", "proposal", lambda: a.field(1).startswith("HAM") and a.field(3) == "08:15" and ("Only a proposal" if en else "Vorschlag") in said())
            form("ZZ 413"); fill(); case("a boarding pass in the mail is read", "pass", lambda: a.field(1).startswith("HAM") and any(a.field(i) == "7D" for i in range(4, 7)))
            form("ZZ 777", 40); fill(); case("a mail that only names it is told", "named", lambda: "kim@people.example" in said() or "Kim" in said())
            a.check("and nobody was asked", lambda: not Service.asked)
            # A day that is not understood is never another day.
            y, own = when(400).tm_year, lambda d, m, y: f"{'jan feb mar apr may jun jul aug sep oct nov dec'.split()[m - 1].capitalize()} {d}, {y}" if en else f"{d}. {MONTHS[m - 1]} {y}"
            def typed(t, enter=True): a.press("id:start-day"); a.do("key cmd-a", f'type "{t}"', "frame 3"); a.do(*(["key enter", "wait 150", "frame 4"] if enter else ["frame 2"]))
            wrong = lambda t: a.find("id:day-odd") and t in a.label("id:start-day")
            for t in (own(25, 1, y), f"25.1.{y}", f"{y}-01-25", f"25/01/{y}"):
                form("ZZ 412"); typed(t); a.check(f"{t} is that day", lambda: str(y) in a.label("id:start-day") and "25" in a.label("id:start-day") and not a.find("id:day-odd") and not a.find("id:day-picker"))
            form("ZZ 412"); typed(f"30.2.{y}"); case("one that does not exist stays and says so", "day-typed", lambda: a.find("id:day-unread") and a.find("id:day-picker"))
            a.press("id:flight-auto"); case("looking up waits for the day", "day-held", lambda: wrong(f"30.2.{y}") and not a.field(1) and said())
            typed(f"25.1.{y}"); a.check("right again it goes on", lambda: not a.find("id:day-odd") and str(y) in a.label("id:start-day"))
            a.do("key escape", "key escape", "key escape", "frame 2", "key g", "key c", "wait 200", "frame 3", "key c", "frame 3", f'type "LH 506 30.2.{y} FRA-GRU 22:05 5:50"', "wait 200", "frame 4"); a.shot("day-line")
            a.do("key enter", "wait 300", "frame 4"); case("in one line it is marked in the form", "day-line-form", lambda: wrong(f"30.2.{y}") and a.field(1).startswith("FRA"))
            a.clear(); a.do("click id:flight-save", "wait 300", "frame 4"); a.check("and not added", lambda: wrong(f"30.2.{y}") and a.find("id:event-panel")); a.shot("day-not-added")
            a.do("key escape", "key escape", "key escape", "frame 2", "key c", "frame 3", f'type "LH 506 {y}-01-25 FRA-GRU 22:05 5:50"', "wait 200", "key enter", "wait 400", "frame 4"); a.check("and one with a year is right", lambda: not a.find("id:day-odd") and str(y) in a.label("id:start-day") + "".join(e["label"] or "" for e in a.find("role:columnheader")) + a.label("id:toast-text"))
            a.shot("day-year")
            a.check("still nobody was asked", lambda: not Service.asked)
            # A service, with a made-up key.
            a.do("key escape", "key escape", "key cmd-,", "wait 300", "frame 4", f'click role:tab label:"{"Flights" if en else "Flüge"}"', "wait 200", "frame 4")
            on, body = lambda: a.find("id:service-on-flights")[0].get("checked"), "id:settings-body"
            shown = lambda t: any(t in (e["label"] or "") for e in a.find("role:label") + a.find("role:text"))
            def key(k): a.do(f'type "{k}"', "frame 2"); a.press("id:service-key-save", body); a.do("wait 300", "frame 3")
            a.press("id:service-on-flights", body); a.shot("card-key"); key("made-up-key"); a.check("one key from RapidAPI turns it on", lambda: a.find("id:service-forget-aerodatabox-rapidapi") and not a.find("id:service-key-save") and not a.find("id:seller-used")); a.shot("card-on")
            a.press("id:seller-aerodatabox-market", body); a.check("another seller needs a key, and the old one goes on until then", lambda: a.find("id:service-key-save") and a.find("id:seller-used") and a.find("id:service-get-aerodatabox-market")); a.shot("card-other")
            key("made-up-key-2"); a.check("then it takes over", lambda: a.find("id:service-forget-aerodatabox-market") and not a.find("id:seller-used"))
            a.press("id:seller-aerodatabox-rapidapi", body); a.do("wait 200", "frame 3"); a.check("and back with the key that is there", lambda: a.find("id:service-forget-aerodatabox-rapidapi") and not a.find("id:seller-used") and not a.find("id:service-key-save"))
            a.do("key escape", "wait 300", "frame 3")
            form("ZZ 505"); fill(); case("without a day the service is not asked", "no-day", lambda: said() and not Service.asked)
            Service.body, Service.wait = [leg("HAM", "ZRH", 40)], 1.5
            form("ZZ 505", 40); a.press("id:flight-auto"); a.do("wait 300", "frame 3"); case("it says whom it asks", "asking", lambda: "AeroDataBox" in a.label("id:flight-auto"), 3)
            case("the service fills it in with one click", "service", lambda: a.field(1).startswith("HAM") and a.field(3) == "12:05" and "AeroDataBox" in said())
            a.check("it was told the number and the day", lambda: len(Service.asked) == 1 and f'/ZZ505/{time.strftime("%Y-%m-%d", when(40))}?' in Service.asked[0])
            Service.wait = 0
            for n, status, body in (("cancelled", 200, [leg("HAM", "ZRH", 40, "Canceled")]), ("no-such", 204, []), ("wrong-key", 401, []), ("used-up", 429, [])):
                Service.status, Service.body = status, body
                form("ZZ 505", 40); fill(); case(f"{n} is told", n, lambda: "AeroDataBox" in said() and (n == "cancelled" or not a.field(1)) and bool(a.find("id:flight-set-up")) == (n in ("wrong-key", "used-up")))
            Service.status, Service.body = 200, [leg("HAM", "ZRH", 40), leg("ZRH", "NCE", 40)]
            form("ZZ 505", 40); fill(); case("of several parts the user picks one", "parts", lambda: len(a.find("id:flight-leg-0") + a.find("id:flight-leg-1")) == 2)
            web.shutdown(); web.server_close()
            form("ZZ 412", 27); fill(); case("without a network it says so, and offers what is here", "offline", lambda: "AeroDataBox" in said() and a.find("id:flight-take-other"))
    finally: srv.kill(); os.environ.pop("UGOT_TEST_FLIGHTS", None); Service.status, Service.body, Service.wait = 200, [], 0; Service.asked.clear()
# What stands for the airline. The flights are made up, on the days of next week.
week = [time.localtime(time.time() + (7 + i - time.localtime().tm_wday) * 86400) for i in range(7)]
flown = [(0, "LH 506", "FRA", "MUC", "8:00", "9:00"), (0, "FR 812", "DUB", "STN", "13:00", "14:15"), (1, "TK 1588", "FRA", "IST", "9:00", "14:10"), (2, "U2 8123", "LGW", "NCE", "10:00", "13:05"), (3, "VY 1880", "BCN", "ORY", "8:30", "10:15"), (4, "EK 48", "FRA", "DXB", "14:00", "22:20"), (4, "QQ 7", "HAM", "MUC", "8:00", "9:15")]
for size, text, lang, theme in () if {"settings", "fill"} & set(sys.argv) else (("1320x840", 100, "en", "light"), ("1320x840", 100, "de", "dark"), ("760x480", 130, "de", "dark"), ("760x480", 130, "de", "light")):
    with App(size, text, lang, theme, "--demo", "calendar") as a:
        en = lang == "en"
        a.do("key g", "key c", "wait 300", "frame 4")
        for d, n, x, y, t, u in flown:
            a.do("key c", "frame 3", f'type "{n} {week[d].tm_mday} {"jan feb mar apr may jun jul aug sep oct nov dec".split()[week[d].tm_mon - 1]} {x}-{y} {t} {u}"', "frame 4", "key enter", "wait 200", "frame 4")
            name = {"LH": "Lufthansa", "FR": "Ryanair", "TK": "Turkish Airlines", "U2": "easyJet", "VY": "Vueling", "EK": "Emirates", "QQ": "Alliance Airlines"}[n[:2]]
            a.check(f"{n} has the tile of its airline in the form", lambda: a.label("id:airline") == name)
            if n[:2] in ("LH", "QQ"): a.shot("airline-form-" + n[:2])
            a.clear(); a.do("click id:flight-save", "wait 300", "frame 4")
            a.check("and on its card", lambda: a.label("id:airline") == name)
            if n[:2] in ("LH", "VY"): a.shot("airline-card-" + n[:2])
            a.do("key escape", "key escape", "frame 3")
        a.clear(); a.check("the event says the airline", lambda: any("Lufthansa" in e["label"] for e in a.events("LH 506"))); a.shot("airline-week")
        a.do("key d", "frame 3", "wait 500", "frame 4"); a.shot("airline-day")
print("failed:", failed); sys.exit(failed > 0)
