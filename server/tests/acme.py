#!/usr/bin/env python3
"""Gets a certificate from Pebble, the test version of Let's Encrypt, on this computer.

    cargo +1.100.1 build --examples --bins && python3 tests/acme.py

Needs Go, with which it builds Pebble in a temporary folder."""
import atexit, json, os, socket, ssl, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from e2e import Server, free

PEBBLE = "github.com/letsencrypt/pebble/v2"
VERSION = "v2.10.1"
HOST = "mail.example.com"


def main():
    dir = Path(tempfile.mkdtemp(prefix="ugot-acme-"))
    env = {**os.environ, "GOBIN": str(dir), "GOMAXPROCS": "2"}
    for tool in ["pebble", "pebble-challtestsrv"]: subprocess.run(["go", "install", "-p", "2", f"{PEBBLE}/cmd/{tool}@{VERSION}"], env=env, check=True)
    source = json.loads(subprocess.run(["go", "mod", "download", "-json", f"{PEBBLE}@{VERSION}"], env=env, check=True, capture_output=True, text=True).stdout)["Dir"]
    api, manage, dns = free(), free(), free()

    def run(*cmd, **more):
        p = subprocess.Popen(cmd, stdout=open(dir / "pebble.log", "a"), stderr=subprocess.STDOUT, **more)
        atexit.register(p.terminate)

    # Every name is this computer.
    run(dir / "pebble-challtestsrv", "-dnsserver", f"127.0.0.1:{dns}", "-http01", "", "-https01", "", "-tlsalpn01", "", "-doh", "", "-management", f"127.0.0.1:{free()}", "-defaultIPv6", "")
    web = free()
    certs = Path(source, "test/certs")
    (dir / "pebble.json").write_text(json.dumps({"pebble": {"listenAddress": f"127.0.0.1:{api}", "managementListenAddress": f"127.0.0.1:{manage}", "httpPort": free(), "tlsPort": web,
        "certificate": str(certs / "localhost/cert.pem"), "privateKey": str(certs / "localhost/key.pem")}}))
    run(dir / "pebble", "-config", dir / "pebble.json", "-dnsserver", f"127.0.0.1:{dns}", env={**env, "PEBBLE_VA_NOSLEEP": "1", "PEBBLE_WFE_NONCEREJECT": "0"})
    time.sleep(2)
    s = Server(dir, UGOT_HOST=HOST, UGOT_LISTEN_WEB=f"127.0.0.1:{web}", UGOT_ACME_EMAIL="me@example.com", UGOT_ACME_DIRECTORY=f"https://localhost:{api}/dir", UGOT_ACME_ROOT=str(certs / "pebble.minica.pem"))
    try: s.wait(lambda: any("DeployedNewCert" in l for l in s.log), 40)
    except AssertionError: print((dir / "pebble.log").read_text()[-3000:]); raise

    # The mail ports and the page all have it.
    c = ssl.create_default_context()
    c.check_hostname, c.verify_mode = False, ssl.CERT_NONE
    for port in (s.imap, s.smtp, web):
        with socket.create_connection(("127.0.0.1", port), 10) as raw, c.wrap_socket(raw, server_hostname=HOST) as t:
            text = subprocess.run(["openssl", "x509", "-inform", "der", "-noout", "-issuer", "-ext", "subjectAltName"], input=t.getpeercert(True), capture_output=True, check=True).stdout.decode()
            assert "Pebble" in text and HOST in text, text
    s.stop()
    # After a restart it is still there and no new one is asked for.
    s = Server(dir, UGOT_HOST=HOST, UGOT_ACME_EMAIL="me@example.com", UGOT_ACME_DIRECTORY=f"https://localhost:{api}/dir", UGOT_ACME_ROOT=str(certs / "pebble.minica.pem"))
    s.wait(lambda: any("DeployedCachedCert" in l for l in s.log), 10)
    s.stop()
    print("all good")


if __name__ == "__main__":
    main()
