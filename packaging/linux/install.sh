#!/bin/sh
# Installs Ugot for you alone, in ~/.local. No administrator needed. `./install.sh --remove` takes it away again.
# Your mail stays in ~/.local/share/Ugot either way.
set -eu
cd "$(dirname "$0")"
to=${PREFIX:-$HOME/.local}
if [ "${1:-}" = --remove ]; then
  rm -f "$to/bin/ugot" "$to/lib/ugot/ugot-page" "$to/share/applications/ugot.desktop"
  for n in 32 48 128 256; do rm -f "$to/share/icons/hicolor/${n}x$n/apps/ugot.png"; done
  rmdir "$to/lib/ugot" 2>/dev/null || true
  echo "Ugot is removed. Your mail is still in ~/.local/share/Ugot"; exit 0
fi
install -Dm755 bin/ugot "$to/bin/ugot"
install -Dm755 lib/ugot/ugot-page "$to/lib/ugot/ugot-page"
for n in 32 48 128 256; do install -Dm644 "share/icons/hicolor/${n}x$n/apps/ugot.png" "$to/share/icons/hicolor/${n}x$n/apps/ugot.png"; done
mkdir -p "$to/share/applications"
# The full path, because ~/.local/bin is not always searched.
sed "s|^Exec=ugot|Exec=\"$to/bin/ugot\"|" share/applications/ugot.desktop > "$to/share/applications/ugot.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$to/share/applications" || true
missing=$(ldd lib/ugot/ugot-page bin/ugot 2>/dev/null | awk '/not found/ { print $1 }' | sort -u)
[ -z "$missing" ] || { echo "These libraries are missing:"; echo "$missing"; echo "Arch: sudo pacman -S webkit2gtk-4.1    Debian and Ubuntu: sudo apt install libwebkit2gtk-4.1-0"; }
echo "Ugot is installed. Open it from your app menu, or with $to/bin/ugot"
