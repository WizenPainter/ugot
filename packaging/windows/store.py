"""Ugot for the Microsoft Store: store.py UGOT.EXE OUT_FOLDER, on Windows with its SDK, and Pillow.
The program is built with --features store. The package is not signed: Microsoft signs it once it has passed their review,
and Windows installs it from there only. The names below are the ones Partner Center gave Ugot, under Product identity."""
import glob, os, re, shutil, subprocess, sys, tempfile
from PIL import Image

NAME, PUBLISHER, SHOWN = "Booschnie.Ugot", "CN=8936530B-5FF8-4FFF-A46D-C210562D8508", "Booschnie"
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))

def version(own):
    """The Store takes no version that begins with 0, and keeps the last number for itself: 0.1.2 is 1.1.2.0, 1.0.0 is 2.0.0.0."""
    a, b, c = map(int, own.split("."))
    return f"{a + 1}.{b}.{c}.0"

MANIFEST = """<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10" xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:uap3="http://schemas.microsoft.com/appx/manifest/uap/windows10/3" xmlns:uap5="http://schemas.microsoft.com/appx/manifest/uap/windows10/5"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities" IgnorableNamespaces="uap uap3 uap5 rescap">
  <Identity Name="{name}" Publisher="{publisher}" Version="{version}" ProcessorArchitecture="x64"/>
  <Properties><DisplayName>Ugot</DisplayName><PublisherDisplayName>{shown}</PublisherDisplayName><Logo>Assets\\StoreLogo.png</Logo></Properties>
  <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.0"/></Dependencies>
  <Resources><Resource Language="en-us"/></Resources>
  <Applications>
    <Application Id="Ugot" Executable="ugot.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="Ugot" Description="All your email in one fast app" BackgroundColor="transparent" Square150x150Logo="Assets\\Square150x150Logo.png" Square44x44Logo="Assets\\Square44x44Logo.png"/>
      <Extensions>
        <uap3:Extension Category="windows.protocol"><uap3:Protocol Name="mailto" Parameters="&quot;%1&quot;"/></uap3:Extension>
        <uap5:Extension Category="windows.appExecutionAlias"><uap5:AppExecutionAlias><uap5:ExecutionAlias Alias="ugot.exe"/></uap5:AppExecutionAlias></uap5:Extension>
      </Extensions>
    </Application>
  </Applications>
  <Capabilities><rescap:Capability Name="runFullTrust"/></Capabilities>
</Package>
"""

def pictures(to):
    os.makedirs(to)
    icon = Image.open(os.path.join(ROOT, "packaging/icon.png")).convert("RGBA")
    # Without the empty edge that icons have on the Mac.
    l, t, r, b = icon.getchannel("A").point(lambda a: 255 * (a > 200)).getbbox()
    side = max(r - l, b - t); x, y = (l + r - side) // 2, (t + b - side) // 2
    icon = icon.crop((x, y, x + side, y + side))
    def put(name, size, part=1.0):
        inner = round(size * part); full = Image.new("RGBA", (size, size)); at = (size - inner) // 2
        full.paste(icon.resize((inner, inner), Image.LANCZOS), (at, at)); full.save(os.path.join(to, name + ".png"))
    for name, size, part in ("StoreLogo", 50, 1), ("Square44x44Logo", 44, 1), ("Square150x150Logo", 150, 0.66):
        for scale in 100, 125, 150, 200, 400: put(f"{name}.scale-{scale}", int(size * scale / 100 + 0.5), part)
    for size in 16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256:
        for kind in "", "_altform-unplated", "_altform-lightunplated": put(f"Square44x44Logo.targetsize-{size}{kind}", size)

def tool(name):
    found = sorted(glob.glob(rf"C:\Program Files (x86)\Windows Kits\10\bin\10.*\x64\{name}.exe"))
    if not found: raise SystemExit(f"{name} is missing: install the Windows SDK")
    return found[-1]
def run(name, *args):
    r = subprocess.run([tool(name), *args], capture_output=True, text=True, errors="replace")
    if r.returncode: raise SystemExit(f"{name}: {r.stdout}{r.stderr}")

def build(exe, out):
    own = re.search(r'^version = "(.*)"', open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8").read(), re.M)[1]
    if b"releases/latest" in open(exe, "rb").read(): raise SystemExit("This program updates itself. Build it with --features store")
    os.makedirs(out, exist_ok=True); package = os.path.join(out, f"Ugot-{own}-windows-store.msix")
    with tempfile.TemporaryDirectory() as work:
        box, config = os.path.join(work, "box"), os.path.join(work, "pri.xml")
        pictures(os.path.join(box, "Assets")); shutil.copy(exe, os.path.join(box, "ugot.exe")); shutil.copy(os.path.join(ROOT, "LICENSE"), os.path.join(box, "LICENSE.txt"))
        with open(os.path.join(box, "AppxManifest.xml"), "w", encoding="utf-8") as f: f.write(MANIFEST.format(name=NAME, publisher=PUBLISHER, shown=SHOWN, version=version(own)))
        run("makepri", "createconfig", "/cf", config, "/dq", "en-US", "/o")
        # All sizes in one package, not in others beside it.
        text = open(config, encoding="utf-8").read(); open(config, "w", encoding="utf-8").write(re.sub(r"<packaging>.*?</packaging>", "", text, flags=re.S))
        run("makepri", "new", "/pr", box, "/cf", config, "/mn", os.path.join(box, "AppxManifest.xml"), "/of", os.path.join(box, "resources.pri"), "/o")
        run("makeappx", "pack", "/o", "/h", "SHA256", "/d", box, "/p", package)
    print(package)
    return package

if __name__ == "__main__": build(*sys.argv[1:3])
