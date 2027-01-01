#!/usr/bin/env bash
# Exercise the packaged launcher without touching the desktop or live profile.
set -euo pipefail
image="$(realpath "${1:?pass the AppImage path}")"
# mcopy deliberately refuses to register executables under /tmp.
work="$(mktemp -d "$HOME/.mcopy-test.XXXXXXXX")"
trap 'rm -rf -- "$work"' EXIT
export HOME="$work/profile"
export LC_ALL=C
export XDG_DATA_HOME="$HOME/.local/share" XDG_RUNTIME_DIR="$HOME/runtime"
export XDG_CACHE_HOME="$HOME/.cache" XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
unset DISPLAY WAYLAND_DISPLAY
mkdir -p "$XDG_CACHE_HOME/mcopy" "$XDG_RUNTIME_DIR" "$work/My Apps"
date +%s > "$XDG_CACHE_HOME/mcopy/update-check"

original="$work/mcopy.AppImage"
moved="$work/My Apps/mcopy.AppImage"
scripts="$XDG_DATA_HOME/nautilus/scripts"
service="$XDG_DATA_HOME/kio/servicemenus/mcopy.desktop"
install -m 755 "$image" "$original"
"$original" --appimage-extract-and-run
test "$(cat "$XDG_DATA_HOME/mcopy/install-exe")" = "$original"
touch "$work/source"
"$original" --appimage-extract-and-run copy "$work/source"

mv "$original" "$moved"
"$moved" --appimage-extract-and-run
test "$(cat "$XDG_DATA_HOME/mcopy/install-exe")" = "$moved"
rm "$scripts/mcopy-copy"
"$moved" --appimage-extract-and-run
"$moved" --appimage-extract-and-run
"$moved" --appimage-extract-and-run status | grep -F "$work/source"
for script in "$scripts/mcopy-copy" "$scripts/mcopy-paste"; do
    test -x "$script"
    grep -Fq "$moved" "$script"
done
test "$(grep -Fc "Exec=\"$moved\" copy" "$service")" = 1
test "$(grep -Fc "Exec=\"$moved\" paste" "$service")" = 1
