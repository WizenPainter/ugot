#!/bin/bash
# A Wayland session without a screen, for the window tests: Sway, a bus of its own and a keyring.   session.sh OUT COMMAND...
# Settings come from the caller: UGOT_APP and UGOT_RELEASE, see systems.py.
set -u
out=$(realpath "$1"); shift
export XDG_RUNTIME_DIR=$(mktemp -d) HOME=$(mktemp -d) UGOT_SESSION_OUT=$out
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
unset DISPLAY WAYLAND_DISPLAY
exec dbus-run-session bash -c '
  printf "xwayland disable\noutput * resolution %s scale %s bg #305060 solid_color\ndefault_border none\nfor_window [app_id=\"ugot\"] floating enable, move position 0 0\n" "${UGOT_SCREEN:-1920x1200}" "${UGOT_SCALE:-1}" > "$HOME/sway.conf"
  sway -c "$HOME/sway.conf" >"$UGOT_SESSION_OUT/sway.log" 2>&1 & sway=$!
  for _ in $(seq 50); do s=$(ls "$XDG_RUNTIME_DIR" | grep -m1 "^wayland-[0-9]$") && break; sleep 0.2; done
  export WAYLAND_DISPLAY=$s SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.* | head -1)
  # One keyboard that stays. Each call of wtype makes one, and programs miss the first keys of a new one.
  # The key it would press at the end gives it its layout at the start.
  wtype -s 100000000 -k a & keyboard=$!
  command -v mako >/dev/null && { mako & mako=$!; }
  if [ -n "${UGOT_NO_KEYRING:-}" ]; then
    # Without a keyring it has to say so, and must not keep the key anywhere else.
    timeout 12 "$UGOT_RELEASE" 2>"$UGOT_SESSION_OUT/no-keyring.log" & sleep 8; grim "$UGOT_SESSION_OUT/no-keyring.png"; wait $!
    cat "$UGOT_SESSION_OUT/no-keyring.log"; find "$HOME" -name mail.db | grep . && { echo "FAIL a mailbox was made without a keyring"; r=1; }
    grep -qi keyring "$UGOT_SESSION_OUT/no-keyring.log" || { echo "FAIL it does not say what is missing"; r=1; }
  else
    printf test | gnome-keyring-daemon --unlock --components=secrets >/dev/null 2>&1; sleep 1
    "$@"; r=$?
  fi
  kill $keyboard ${mako:-} $sway; exit ${r:-0}' bash "$@"
