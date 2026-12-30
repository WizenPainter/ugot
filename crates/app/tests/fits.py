"""Whether everything on a page ends inside its card, its column and the window. For the window tests, in every language and size.
Controls are measured. Plain text is not among what the window tells, so the empty margins of a picture are looked at: whatever runs over has to cross them."""
import json, os, struct, subprocess, sys, tempfile
ROLES = ["button", "switch", "checkbox", "text-input", "label", "alert", "tab", "image"]
# Cards with a margin inside, and columns with one outside.
CARDS = ["devices-card", "new-device", "device-link", "group-card", "settings-page"]
# The three columns of the window. Palettes and cards lie over them, so only what is in one is measured against it.
PARTS = ["sidebar", "list-column", "side-column"]
# What scrolls lies, as far as it is cut off, on what is above and below it.
SCROLLS = ["sidebar-body", "files", "settings-body", "chat"]
COLUMNS = ["connect-page", "phone-page"]
def pixels(png):
    """The picture as rows of bytes, four for each pixel. macOS writes the plain format; elsewhere Pillow reads it."""
    if sys.platform != "darwin":
        from PIL import Image
        with Image.open(png) as i: i = i.convert("RGB")
        b, n = i.tobytes(), i.width * 3
        return [b[at:at + n] for at in range(0, len(b), n)], 3, i.width
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(["sips", "-s", "format", "bmp", png, "--out", d + "/a.bmp"], check=True, capture_output=True)
        b = open(d + "/a.bmp", "rb").read()
    at, (w, h), bits = struct.unpack_from("<I", b, 10)[0], struct.unpack_from("<ii", b, 18), struct.unpack_from("<H", b, 28)[0]
    line, n = (w * bits // 8 + 3) // 4 * 4, bits // 8
    rows = [b[at + i * line:at + i * line + w * n] for i in range(abs(h))]
    return (rows if h < 0 else rows[::-1]), n, w
def check(find, picture, width, covered=False):
    """`find` gives the elements for a selector, `picture` a screenshot, `width` that of the window. Says what does not fit. `covered` when something lies over the page."""
    bad = []
    boxes = {i: [e["bounds"] for e in find("id:" + i)] for i in CARDS + COLUMNS + PARTS}
    rows, n, wide = pixels(picture)
    scale = wide / width
    page_top = max([b["y"] for i in ("settings-body", "connect-body", "phone-body") for b in [e["bounds"] for e in find("id:" + i)]] or [0])
    seen = []
    for role in ROLES:
        for e in find("role:" + role):
            b = e["bounds"]
            if not e["visible"] or b["width"] <= 0 or any(p.startswith("toast") for p in e["path"]): continue
            ends = [(width, "the window")] + [(c["x"] + c["width"], i) for i, all in boxes.items() for c in all if i in e["path"] or (i not in PARTS and b["y"] >= page_top and c["x"] <= b["x"] < c["x"] + c["width"] and c["y"] <= b["y"] < c["y"] + c["height"])]
            if role in ("button", "switch"): seen += [(e, i) for i in PARTS if i in e["path"]]
            for end, where in ends:
                if b["x"] + b["width"] > end + 1: bad.append(f'{role} "{e["label"]}" ends {b["x"] + b["width"] - end:.0f} after {where}')
    # Two that can be clicked lie beside each other or one in the other.
    for k, (a, here) in enumerate(seen):
        for b, there in seen[k + 1:]:
            if here != there or any((s in a["path"]) != (s in b["path"]) for s in SCROLLS): continue
            p, q = a["bounds"], b["bounds"]
            if a["path"] == b["path"] or a["path"] == b["path"][:len(a["path"])] or b["path"] == a["path"][:len(b["path"])]: continue
            w, h = min(p["x"] + p["width"], q["x"] + q["width"]) - max(p["x"], q["x"]), min(p["y"] + p["height"], q["y"] + q["height"]) - max(p["y"], q["y"])
            if w > 2 and h > 2 and not (w >= min(p["width"], q["width"]) - 1 and h >= min(p["height"], q["height"]) - 1): bad.append(f'"{a["label"]}" lies on "{b["label"]}"')
    def strip(where, x, w, y, h):
        # What scrolls is cut off at the top.
        top = 0 if where in PARTS else page_top
        a, z = int(x * scale), int((x + w) * scale)
        for r in range(max(0, int(max(y, top + 2) * scale)), min(len(rows), int((y + h) * scale))):
            line = rows[r][a * n:z * n]
            if line != line[:n] * (z - a): return bad.append(f"something crosses the margin of {where} at {x:.0f}, {r / scale:.0f}")
    for i in CARDS:
        for c in boxes[i]:
            for x in (c["x"] + 4, c["x"] + c["width"] - 13): strip(i, x, 9, c["y"] + 11, c["height"] - 22)
    for i in PARTS if not covered else []:
        for c in boxes[i]:
            if c["width"] < 120: continue  # the narrow sidebar has icons only
            # Below the window buttons and, in the list, the tabs that scroll sideways.
            down = 125 if i == "list-column" else 60
            # The box to tick a message is ten from the edge.
            for x in (c["x"] + 3, c["x"] + c["width"] - 10):
                was = len(bad); strip(i, x, 6, c["y"] + down, c["height"] - down - 10)
                # On Windows the scroll bar of a letter stands in the margin. Whatever runs over crosses what is left of the bar too.
                if len(bad) > was and sys.platform == "win32" and i == "side-column" and x > c["x"] + 3: del bad[was:]; strip(i, x - 13, 5, c["y"] + down, c["height"] - down - 10)
    for i in COLUMNS:
        for c in boxes[i]:
            for x in (c["x"] - 16, c["x"] + c["width"] + 6): strip(i, x, 10, c["y"], c["height"])
    return bad
