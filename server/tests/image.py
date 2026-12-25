#!/usr/bin/env python3
"""The image with the real Proton Mail Bridge, as compose.yaml runs it, without signing in to Proton.

    docker compose build && python3 tests/image.py

Uses its own project name and free ports on 127.0.0.1, and removes its container and volumes at the end.
No name or password is ever sent to Proton."""
import imaplib, json, os, re, smtplib, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from e2e import ADMIN, Browser, free, imap, refused, refused_smtp, smtp_code

PROJECT = "ugot-server-test"


class Container:
    def __init__(self):
        self.dir = tempfile.mkdtemp(prefix="ugot-image-")
        self.imap, self.smtp, self.web = free(), free(), free()
        self.env = {**os.environ, "UGOT_HOST": "localhost", "UGOT_BIND": "127.0.0.1", "UGOT_IMAP_PORT": str(self.imap), "UGOT_SMTP_PORT": str(self.smtp), "UGOT_WEB_PORT": str(self.web),
                    "UGOT_SETUP_URL": f"https://localhost:{self.web}", "UGOT_CERTS": self.dir}

    def compose(self, *args, check=True):
        return subprocess.run(["docker", "compose", "-p", PROJECT, "-f", HERE.parent / "compose.yaml", *args], env=self.env, check=check, capture_output=True, text=True).stdout

    def sh(self, line, check=True): return self.compose("exec", "-T", "ugot", "sh", "-c", line, check=check)
    def inspect(self): return json.loads(subprocess.run(["docker", "inspect", self.compose("ps", "-q", "ugot").strip()], check=True, capture_output=True, text=True).stdout)[0]

    def healthy(self):
        end = time.time() + 120
        while self.inspect()["State"]["Health"]["Status"] != "healthy":
            assert time.time() < end, self.compose("logs")
            time.sleep(1)
        cert = Path(self.dir, "data/tls/localhost.crt")
        cert.parent.mkdir(parents=True, exist_ok=True)
        cert.write_text(self.sh("cat /data/tls/localhost.crt"))


def main():
    c = Container()
    try:
        began = time.time()
        c.compose("up", "-d")
        c.healthy()
        print(f"healthy after {time.time() - began:.0f} s")
        log = c.compose("logs")
        assert "made a new key" in log and "3.27.3" in log and "key store does not work" not in log, log

        # How it runs
        assert c.sh("id -u").strip() == "10001"
        assert c.sh("touch /usr/local/x 2>&1 || true").endswith("Read-only file system\n")
        assert set(re.findall(r"Cap(?:Eff|Prm|Bnd):\s+(\w+)", c.sh("cat /proc/1/status"))) == {"0" * 16}
        # Bridge's vault is encrypted, and its key is in the other volume.
        assert "insecure" not in c.sh("ls /data/config/protonmail/bridge-v3") and "vault.enc" in c.sh("ls /data/config/protonmail/bridge-v3")
        assert ".gpg" in c.sh("find /keys/pass -name '*.gpg'")
        assert not c.sh("find /data /keys -type f -perm /077 ! -path '*/bridge-v3/*'").strip()

        # The setup page, as far as it goes without Proton
        b = Browser(c)
        assert b.get("/healthz") == 200
        assert b.get("/.well-known/ugot-server.json") == 200 and json.loads(b.page)["imap"] == {"host": "localhost", "port": c.imap}
        b.get()
        code = re.search(r"setup code:\s+(\S+)", log).group(1)
        assert b.post("/setup", code="wrong", password=ADMIN, again=ADMIN) == 401
        assert b.post("/setup", code=code, password=ADMIN, again=ADMIN) == 303
        assert "Sign in to Proton" in b.page and "3.27.3" in b.page, b.page
        b.post("/devices/add", name="Phone")
        phone = re.search(r'class="big">([^<]+)<', b.page).group(1)

        # The mail ports: wrong passwords are refused, right ones are told that nobody is signed in to Proton.
        assert "AUTHENTICATIONFAILED" in refused(lambda: imap(c).login("me@example.com", "wrong"), imaplib.IMAP4.error)
        assert "UNAVAILABLE" in refused(lambda: imap(c).login("me@example.com", phone), imaplib.IMAP4.error)
        assert smtp_code(refused_smtp(c, "me@example.com", "wrong")) == 535
        assert smtp_code(refused_smtp(c, "me@example.com", phone)) == 454

        time.sleep(20)
        print("memory:", subprocess.run(["docker", "stats", "--no-stream", "--format", "{{.MemUsage}} {{.CPUPerc}}", c.inspect()["Id"]], capture_output=True, text=True).stdout.strip())
        print(c.sh("for p in /proc/[0-9]*; do n=$(cat $p/comm); case $n in bridge|ugot-server|gpg-agent) echo $n $(grep VmRSS $p/status);; esac; done; du -sh /data /keys").strip())

        # After a restart it is the same Bridge with the same key.
        vault = c.sh("sha256sum /keys/pass/.gpg-id; ls /keys/pass -R")
        c.compose("restart")
        c.healthy()
        assert c.sh("sha256sum /keys/pass/.gpg-id; ls /keys/pass -R") == vault and c.compose("logs").count("made a new key") == 1
        assert not c.sh("grep -rliE 'vault is corrupt|could not load' /data/share/protonmail/bridge-v3/logs || true").strip()
        assert b.post("/login", password=ADMIN) in (303, 403) or b.get() == 200
        b = Browser(c)
        b.get()
        assert b.post("/login", password=ADMIN) == 303 and "Phone" in b.page

        # Deleting everything leaves a server as new.
        assert b.post("/wipe", password=ADMIN) == 200 and "Signed out at Proton" in b.page, b.page
        end = time.time() + 90
        while c.compose("logs").count("made a new key") < 2: assert time.time() < end, c.compose("logs"); time.sleep(1)
        c.healthy()
        b = Browser(c)
        b.get()
        assert "Setup code" in b.page
        for secret in [ADMIN, phone]: assert secret not in c.compose("logs")
        print("all good")
    finally:
        c.compose("down", "-v", check=False)


if __name__ == "__main__":
    main()
