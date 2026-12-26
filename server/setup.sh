#!/bin/sh
# Sets up Ugot Server on this machine, or updates it, and prints a link and a QR code for Ugot.
#
#   ./setup.sh                     over Tailscale, if this machine is in it
#   ./setup.sh mail.example.com    with a domain that points to this machine
#   ./setup.sh link                only a new link for another Ugot
#
# It asks nothing. If a port is taken, it takes the next free one and puts it into the link.
# What it finds out goes into .env, where README.md says what else there is. A .env that is there is kept.
set -eu
cd "$(dirname "$0")"
say() { printf '%s\n' "$*"; }
stop() { printf '\n%s\n' "$*" >&2; exit 1; }
of() { sed -n "s/^$1=//p" .env 2>/dev/null | tail -n 1; }
good_name() { case "$1" in *[!a-zA-Z0-9.-]*|.*|-*|*..*|*.) return 1 ;; *.*) return 0 ;; *) return 1 ;; esac; }

command -v docker >/dev/null 2>&1 || stop "Docker is missing. Install it first: https://docs.docker.com/engine/install/"
docker compose version >/dev/null 2>&1 || stop "This Docker has no \"docker compose\". Install its plugin: https://docs.docker.com/compose/install/linux/"
# After a restart of this machine it may still be starting.
[ "${1:-}" = boot ] || docker info >/dev/null 2>&1 || stop "Docker does not answer. Is it running, and may you use it? If not, run this with sudo."

link() { docker compose exec -T ugot ugot-server link; }

# Tailscale has a certificate for the names it gives out, which all apps trust. It only makes a new one when the old one runs out.
certificate() {
  rm -rf certs/new; mkdir -p certs/new; chmod 700 certs/new
  if ! said=$(tailscale cert --cert-file certs/new/tls.crt --key-file certs/new/tls.key "$1" 2>&1); then
    rm -rf certs/new
    stop "Tailscale made no certificate for $1. It says:
$said
In https://login.tailscale.com/admin/dns, switch on MagicDNS and HTTPS certificates. If it says that access is denied, run this with sudo."
  fi
  # The server is user 10001 in its container and nobody else has to read the key. Docker can give it to that user without sudo.
  docker run --rm --user 0 --network none -v "$PWD/certs:/certs" --entrypoint sh ugot-server -c \
    'cd /certs && chown 10001 new/tls.crt new/tls.key && chmod 400 new/tls.key && mv new/tls.key tls.key && mv new/tls.crt tls.crt && rmdir new' || stop "The certificate could not be put in place."
}

# Without root, nothing can make Docker wait for Tailscale. If Docker is first after a restart of this machine, the address is
# not there yet, the server does not start, and Docker does not try again. So cron does.
boot() {
  n=0
  until [ "$(in_tailscale)" = "$(of UGOT_BIND)" ] && docker info >/dev/null 2>&1; do n=$((n + 1)); [ $n -lt 180 ] || exit 1; sleep 5; done
  # Taken down on purpose, it stays down.
  [ -n "$(docker compose ps -aq ugot)" ] || exit 0
  n=0
  until docker compose start; do n=$((n + 1)); [ $n -lt 10 ] || exit 1; sleep 5; done
}
in_tailscale() { tailscale ip -4 2>/dev/null | head -n 1; }
ipv4() { printf '%s\n' "$1" | grep -Eq '^[0-9]{1,3}(\.[0-9]{1,3}){3}$'; }

# Docker itself says whether a port is free, because not every tool sees the ports that Docker has given away.
free() {
  said=$(docker run --rm -p "$(of UGOT_BIND):$1:1" --entrypoint true ugot-server 2>&1) && return 0
  case "$said" in *"already allocated"*|*"in use"*) return 1 ;; esac
  stop "Docker cannot open port $1 at $(of UGOT_BIND). It says:
$said"
}
# name in .env, usual port, where to look if that is taken, what it is for
port() {
  own=$(of "$1")
  free "${own:-$2}" && return
  [ -z "$own" ] || stop "Port $own is taken by something else on this machine. Choose another $1 in .env, or remove that line, and run this again."
  [ "$1" != UGOT_WEB_PORT ] || [ -z "$(of UGOT_ACME)$(of UGOT_ACME_EMAIL)" ] || stop "Port 443 is taken by something else on this machine, such as a web server, and Let's Encrypt asks for the certificate only there. Free the port, or let that web server pass this name on: README.md, \"Other settings\"."
  p=$3
  until free "$p"; do p=$((p + 1)); [ $p -lt $(($3 + 50)) ] || stop "Found no free port for $4 between $3 and $p."; done
  printf '%s=%s\n' "$1" "$p" >> .env
  say "Port $2 is taken by something else on this machine, so $4 is at port $p."
}

# When, which of these commands, and what to say with cron and without.
every() {
  command -v crontab >/dev/null 2>&1 || { say "$4"; return 0; }
  crontab -l 2>/dev/null | grep -Fq "cd '$PWD' && ./setup.sh $2" && return 0
  { crontab -l 2>/dev/null || true; say "$1 cd '$PWD' && ./setup.sh $2 >/dev/null 2>&1"; } | crontab - && say "$3"
}

case "${1:-}" in
  boot) boot; exit ;;
  link) link; exit ;;
  renew) certificate "$(of UGOT_HOST)"; exit ;;
  -*) sed -n '2,9s/^# \{0,1\}//p' "$0"; exit 2 ;;
esac

if [ -f .env ]; then
  host=$(of UGOT_HOST)
  [ -n "$host" ] || stop "There is a file .env here without UGOT_HOST. Add it, or move the file away and run this again."
  [ -z "${1:-}" ] || [ "$1" = "$host" ] || stop "This server is set up as $host already. To give it another name, change UGOT_HOST in .env."
  bind=$(of UGOT_BIND) here=
  if command -v tailscale >/dev/null 2>&1; then here=$(in_tailscale); fi
  [ -n "$bind" ] || stop "Nothing was changed. .env does not say where this server can be reached, and until now that was every address of this machine,
from the internet too, past a firewall such as ufw. Add one of these lines to .env and run this again:

  UGOT_BIND=${here:-100.x.y.z}
      only in Tailscale${here:+, where this machine is $here}
  UGOT_BIND=0.0.0.0
      everywhere, as before"
  case "$host" in *.ts.net) [ -z "$here" ] || [ "$bind" = "$here" ] || [ "$bind" = 0.0.0.0 ] || [ "$bind" = 127.0.0.1 ] || stop "This machine is $here in Tailscale now, and .env still says UGOT_BIND=$bind. Change that and run this again." ;; esac
  say "Updating the server at $host. Its sign-in, devices and mail stay."
else
  if [ -n "${1:-}" ]; then
    host=$1 how="UGOT_ACME=1" bind=0.0.0.0
    good_name "$host" || stop "$host is not the name of a server, such as mail.example.com."
  else
    host=
    if command -v tailscale >/dev/null 2>&1; then host=$(tailscale status --json 2>/dev/null | sed -n 's/^ *"DNSName": *"\([^"]*\)\.",*$/\1/p' | head -n 1); fi
    good_name "$host" || stop "How should your devices reach this machine? Either install Tailscale here and on your devices, sign in, and run this again:
  https://tailscale.com/download
Or point a domain to this machine, open the ports 443, 993 and 465, and run:
  ./setup.sh mail.example.com"
    bind=$(in_tailscale)
    ipv4 "$bind" || stop "Tailscale is here, but does not say this machine's address. Is it signed in and connected? \"tailscale ip -4\" has to show it. Without it, the server would be open to the internet."
    here=$bind how="UGOT_TLS_CERT=/certs/tls.crt
UGOT_TLS_KEY=/certs/tls.key"
  fi
  small=
  kb=$(sed -n 's/^MemTotal: *\([0-9]*\) kB$/\1/p' /proc/meminfo 2>/dev/null || true)
  if [ -n "$kb" ] && [ "$kb" -lt 3500000 ]; then small="UGOT_SMALL=1
UGOT_MEMORY=1500m"; fi
  say "Setting up the server as $host."
  printf 'UGOT_HOST=%s\nUGOT_BIND=%s\n%s\n' "$host" "$bind" "$how${small:+
$small}" > .env.new
  mv .env.new .env
fi

case "$bind" in
  0.0.0.0) say "It can be reached at every address of this machine, from the internet too." ;;
  *) say "It can be reached only at $bind." ;;
esac

say "Building it. The first time, that takes ten minutes or more."
docker compose build
# With UGOT_CERTS, somebody else looks after the certificate.
if [ "$(of UGOT_TLS_CERT)" = /certs/tls.crt ] && [ -z "$(of UGOT_CERTS)" ] && command -v tailscale >/dev/null 2>&1; then case "$host" in *.ts.net)
  certificate "$host"
  # Every week, because one is good for three months. Without cron somebody has to do it.
  every "$(id -u | awk '{ print ($1 * 7) % 60 }') 4 * * 1" renew "Its certificate is renewed by a line in your crontab, once a week." "There is no cron here. Run ./setup.sh renew once a month, or the certificate runs out." ;;
esac; fi
if [ "$bind" = "${here:-}" ]; then
  every @reboot boot "Another line there starts it after a restart of this machine, once Tailscale is up." "There is no cron here. After a restart of this machine, run ./setup.sh boot if the server is not there."
fi
# Only the first time: later, devices know the ports.
if [ -z "$(docker compose ps -aq ugot)" ]; then
  port UGOT_WEB_PORT 443 8443 "its page"
  port UGOT_IMAP_PORT 993 1993 "incoming mail"
  port UGOT_SMTP_PORT 465 1465 "outgoing mail"
fi

docker compose up -d || stop "It did not start. If a port is in use, another program took it. README.md says how to choose others."
n=0
until docker compose exec -T ugot ugot-server health >/dev/null 2>&1; do
  n=$((n + 1)); [ $n -lt 60 ] || stop "It runs, but does not get ready. docker compose logs says why."
  sleep 2
done
if [ -n "$(of UGOT_ACME)$(of UGOT_ACME_EMAIL)" ] && command -v curl >/dev/null 2>&1; then
  say "Waiting for the certificate from Let's Encrypt, whose terms this accepts."
  n=0
  until curl -fsS -m 5 "https://$host/healthz" >/dev/null 2>&1; do
    n=$((n + 1))
    [ $n -lt 40 ] || { say "https://$host does not answer with a valid certificate yet. Does the name point to this machine, and is port 443 open? docker compose logs says more. Then run ./setup.sh link."; exit 1; }
    sleep 3
  done
fi
link
