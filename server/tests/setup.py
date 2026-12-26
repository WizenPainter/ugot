#!/usr/bin/env python3
"""setup.sh with made-up docker, tailscale, curl and crontab commands. Nothing is built or started, and no certificate is asked for."""
import os, shutil, subprocess, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
FAKES = {
    "docker": 'echo "docker $*" >> "$T/log"\ncase "$*" in *"ugot-server link"*) echo "https://the/#link" ;; "compose ps -aq ugot") cat "$T/made" 2>/dev/null ;; "compose up -d") [ -z "${NO_PORT:-}" ] || exit 1; echo id > "$T/made" ;; "compose start") [ ! -f "$T/late" ] || { rm "$T/late"; exit 1; } ;; *" -p "*) for p in ${TAKEN:-}; do case "$*" in *":$p:1 "*) echo "Bind for 0.0.0.0:$p failed: port is already allocated"; exit 125 ;; esac; done; [ -z "${NO_BIND:-}" ] || { echo "cannot assign requested address"; exit 125; } ;; "run "*) cd certs && mv new/tls.key new/tls.crt . && rmdir new ;; info*) [ ! -f "$T/asleep" ] || { rm "$T/asleep"; exit 1; }; exit ${NO_DOCKER:-0} ;; esac',
    "tailscale": 'echo "tailscale $*" >> "$T/log"\ncase "$1" in ip) [ -n "${NO_IP:-}" ] || { [ ! -f "$T/early" ] || { rm "$T/early"; exit 1; }; echo "${IP:-100.64.0.1}"; } ;; status) [ -n "${NO_NAME:-}" ] || printf \'{\\n  "Self": {\\n    "DNSName": "box.tail1234.ts.net.",\\n  },\\n  "Peer": { "x": {\\n      "DNSName": "other.tail1234.ts.net."\\n } }\\n}\\n\' ;; cert) [ -z "${NO_CERT:-}" ] || { echo "HTTPS is off"; exit 1; }; echo c > "$3"; echo k > "$5" ;; esac',
    "crontab": 'if [ "$1" = -l ]; then cat "$T/cron" 2>/dev/null; else cat > "$T/cron.new"; mv "$T/cron.new" "$T/cron"; fi',
    "sleep": "",
    "curl": 'echo "curl $*" >> "$T/log"',
}


class Machine:
    def __init__(self, *missing):
        self.dir = Path(tempfile.mkdtemp(prefix="ugot setup-"))
        (self.dir / "bin").mkdir()
        shutil.copy(HERE / "setup.sh", self.dir)
        for name, does in FAKES.items():
            if name in missing: continue
            f = self.dir / "bin" / name
            f.write_text("#!/bin/sh\n" + does + "\n")
            f.chmod(0o755)

    def run(self, *args, **env):
        r = subprocess.run(["/bin/sh", str(self.dir / "setup.sh"), *args], env={"PATH": f"{self.dir}/bin:/usr/bin:/bin", "T": str(self.dir), **env}, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, cwd="/")
        return r.returncode, r.stdout

    def read(self, name):
        f = self.dir / name
        return f.read_text() if f.exists() else ""


# Over Tailscale, and once more as an update
m = Machine()
code, out = m.run()
assert code == 0 and out.rstrip().endswith("https://the/#link"), out
env = m.read(".env")
assert env.startswith("UGOT_HOST=box.tail1234.ts.net\nUGOT_BIND=100.64.0.1\nUGOT_TLS_CERT=/certs/tls.crt\nUGOT_TLS_KEY=/certs/tls.key\n"), env
assert m.read("certs/tls.key") == "k\n" and not (m.dir / "certs/new").exists()
assert "_PORT" not in env and "only at 100.64.0.1" in out and "internet" not in out
assert m.read("cron").count("setup.sh renew") == 1 and m.read("cron").count("@reboot") == 1
code, out = m.run(TAKEN="443 993 465")
assert code == 0 and "sign-in, devices and mail stay" in out and m.read(".env") == env and m.read("cron").count("setup.sh renew") == 1, out
assert "down" not in m.read("log") and "volume" not in m.read("log")
assert m.run("other.example.com")[0] == 1, "another name is not taken over quietly"
assert m.run("renew")[0] == 0 and m.run("link") == (0, "https://the/#link\n")
(m.dir / "cron").write_text("1 2 * * * mine\n")
m.run()
assert m.read("cron").startswith("1 2 * * * mine\n") and m.read("cron").count("\n") == 3, "other lines stay"

# After a restart of the machine: Tailscale is late, and then Docker needs a second try
for late in ("early", "asleep", "late"): (m.dir / late).touch()
(m.dir / "log").unlink()
code, out = m.run("boot")
assert code == 0 and not (m.dir / "early").exists() and not (m.dir / "asleep").exists() and m.read("log").count("compose start") == 2, m.read("log")
assert m.run("boot", IP="100.64.0.9")[0] == 1, "never at an address it does not have"
(m.dir / "made").unlink(); (m.dir / "log").unlink()
assert m.run("boot")[0] == 0 and "compose start" not in m.read("log"), "taken down on purpose"

# From a version that opened its ports everywhere
old = env.replace("UGOT_BIND=100.64.0.1\n", "UGOT_WEB_PORT=8444\n")
(m.dir / ".env").write_text(old); (m.dir / "log").unlink()
code, out = m.run()
assert code == 1 and "\n  UGOT_BIND=100.64.0.1\n" in out and "\n  UGOT_BIND=0.0.0.0\n" in out and m.read(".env") == old and "compose up" not in m.read("log") and "compose build" not in m.read("log"), out
(m.dir / ".env").write_text(old + "UGOT_BIND=0.0.0.0\n")
code, out = m.run()
assert code == 0 and "from the internet too" in out, out
(m.dir / ".env").write_text(env + "UGOT_CERTS=/etc/mine\n"); (m.dir / "log").unlink()
assert m.run()[0] == 0 and "tailscale cert" not in m.read("log"), "a certificate from elsewhere is left alone"
(m.dir / ".env").write_text(env)
code, out = m.run(IP="100.64.0.9")
assert code == 1 and "100.64.0.9" in out, "its address in Tailscale has changed: " + out

# Ports that are taken
m = Machine()
code, out = m.run(TAKEN="443 8443 8444 465")
assert code == 0 and m.read(".env").endswith("UGOT_WEB_PORT=8445\nUGOT_SMTP_PORT=1465\n") and "its page is at port 8445" in out, out
m = Machine()
code, out = m.run(NO_BIND="1")
assert code == 1 and "cannot assign" in out and " up " not in m.read("log"), out
m = Machine()
m.run(NO_CERT="1")
(m.dir / ".env").write_text(m.read(".env") + "UGOT_WEB_PORT=9443\n")
code, out = m.run(TAKEN="9443")
assert code == 1 and "Port 9443 is taken" in out and m.read(".env").count("_PORT") == 1, out

# With a domain
m = Machine("tailscale")
code, out = m.run("mail.example.com")
assert code == 0 and m.read(".env").startswith("UGOT_HOST=mail.example.com\nUGOT_BIND=0.0.0.0\nUGOT_ACME=1\n") and "from the internet too" in out and "https://mail.example.com/healthz" in m.read("log") and not m.read("cron"), out
m = Machine("tailscale")
code, out = m.run("mail.example.com", TAKEN="443")
assert code == 1 and "Let's Encrypt" in out and " up " not in m.read("log"), out

# Nothing is open that nobody chose
compose = (HERE / "compose.yaml").read_text()
assert compose.count('- "${UGOT_BIND') == 3 and "${UGOT_BIND:?" in compose and "UGOT_BIND:-" not in compose

# What is missing is said, and nothing half done is left
for args, env, missing, says in [((), {}, ["tailscale"], "point a domain"), ((), {"NO_NAME": "1"}, [], "Tailscale"), ((), {"NO_IP": "1"}, [], "tailscale ip -4"), ((), {}, ["docker"], "Docker is missing"), ((), {"NO_DOCKER": "1"}, [], "Docker does not answer"),
                                 (("a b.example.com",), {}, [], "not the name"), (("$(id).example.com",), {}, [], "not the name"), (("localhost",), {}, [], "not the name"), (("--help",), {}, [], "setup.sh link")]:
    m = Machine(*missing)
    if "docker" in missing and shutil.which("docker", path="/usr/bin:/bin"): continue
    code, out = m.run(*args, **env)
    assert code != 0 and says in out and not (m.dir / ".env").exists(), (args, out)
m = Machine()
code, out = m.run(NO_CERT="1")
assert code == 1 and "HTTPS is off" in out and "admin/dns" in out and " up " not in m.read("log") and not (m.dir / "certs/new").exists(), out
code, out = m.run()
assert code == 0, "and the next try goes on: " + out
(m.dir / "made").unlink()
code, out = m.run(NO_PORT="1")
assert code == 1 and "port" in out, out
print("all good")
