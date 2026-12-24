#!/bin/sh
# Packs what `cargo build --release` made into OUT: a tarball, and a PKGBUILD that installs it.   package.sh BUILD_DIR OUT
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd); built=$1; out=$2
v=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1); name=ugot-$v-linux-x86_64
mkdir -p "$out"; rm -rf "$out/$name"
install -Dm755 "$built/ugot" "$out/$name/bin/ugot"
install -Dm755 "$built/ugot-page" "$out/$name/lib/ugot/ugot-page"
strip "$out/$name/bin/ugot" "$out/$name/lib/ugot/ugot-page"
install -Dm644 "$root/packaging/linux/ugot.desktop" "$out/$name/share/applications/ugot.desktop"
for n in 32 48 128 256; do install -Dm644 "$root/packaging/linux/icons/$n.png" "$out/$name/share/icons/hicolor/${n}x$n/apps/ugot.png"; done
install -m755 "$root/packaging/linux/install.sh" "$out/$name/install.sh"
cp "$root/LICENSE" "$out/$name/"
tar -C "$out" --owner=0 --group=0 -czf "$out/$name.tar.gz" "$name"; rm -rf "$out/$name"
sum=$(sha256sum "$out/$name.tar.gz" | cut -d' ' -f1)
sed "s/^pkgver=.*/pkgver=$v/; s/'SKIP'/'$sum'/" "$root/packaging/linux/PKGBUILD" > "$out/PKGBUILD"
