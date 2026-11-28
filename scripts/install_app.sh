#!/bin/sh
# Builds the desktop app in release, packs it as Trama.app, signs it ad hoc and installs it in
# ~/Applications, where the Dock, Finder and Spotlight find it. Run it again to update: the new
# bundle replaces the old one. The script neither opens the app nor touches the instance
# (~/.trama); the person opens it.
#
# Usage: scripts/install_app.sh
#
# It stops before the release build when the disk holding the build has less than
# TRAMA_APP_MIN_FREE_GIB free (20 by default). Cargo determines the build directory.
# The ad hoc signature (`codesign -s -`) is enough to open the app on the Mac that built it; a
# developer ID signature and notarization wait for distribution.
set -eu

app_name=Trama
executable=trama-app
min_free_gib=${TRAMA_APP_MIN_FREE_GIB:-20}

fail() {
    printf 'install_app: %s\n' "$*" >&2
    exit 1
}

[ "$(uname -s)" = Darwin ] || fail "Trama.app is a macOS bundle; run this script on a Mac."
case $min_free_gib in
    *[!0-9]*) fail "TRAMA_APP_MIN_FREE_GIB must be a non-negative integer." ;;
esac
[ "$min_free_gib" -ge 0 ] 2>/dev/null || fail "TRAMA_APP_MIN_FREE_GIB is out of range."
command -v python3 >/dev/null || fail "Python 3 is required."

root=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
macos="$root/scripts/macos"
cd "$root"
metadata=$(cargo metadata --format-version=1 --no-deps --locked)
build_dir=$(printf '%s\n' "$metadata" | python3 -c '
import json
import sys

metadata = json.load(sys.stdin)
print(metadata.get("build_directory") or metadata["target_directory"])
')

# The workspace version, from the [workspace.package] table of the root Cargo.toml.
version=$(awk '
    /^\[/ { section = $0; next }
    section == "[workspace.package]" && $1 == "version" {
        split($0, quoted, "\""); print quoted[2]; exit
    }
' "$root/Cargo.toml")
[ -n "$version" ] || fail "no version in the [workspace.package] table of $root/Cargo.toml."

# Before the first build, check the nearest existing ancestor of the build directory.
disk=$build_dir
while [ ! -d "$disk" ]; do
    disk=$(dirname "$disk")
done
disk_usage=$(df -Pk "$disk") || fail "could not check free space on the disk of $disk."
free_kib=$(printf '%s\n' "$disk_usage" | awk 'NR == 2 { print $4 }')
case $free_kib in
    ''|*[!0-9]*) fail "could not read free space on the disk of $disk." ;;
esac
free_gib=$((free_kib / 1048576))
if [ "$free_gib" -lt "$min_free_gib" ]; then
    fail "only $free_gib GiB free on the disk of $disk; the release build needs $min_free_gib GiB. Free some space and run again."
fi

applications="$HOME/Applications"
installed="$applications/$app_name.app"
mkdir -p "$applications"
work=$(mktemp -d "$applications/.$app_name-install.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

printf 'Building %s %s in release (%s GiB free)\n' "$app_name" "$version" "$free_gib"
cargo build --release --locked -p trama-app --bin "$executable" \
    --message-format=json-render-diagnostics > "$work/build.jsonl"
binary=$(python3 - "$work/build.jsonl" "$executable" <<'PY'
import json
import sys

log, name = sys.argv[1:]
with open(log) as messages:
    for line in messages:
        event = json.loads(line)
        if (event.get("reason") == "compiler-artifact" and event.get("executable")
                and event["target"]["name"] == name):
            print(event["executable"])
            break
PY
)
[ -f "$binary" ] || fail "Cargo did not report the release executable."

# Keep the private staging bundle on the same volume as the installed app for the rename.
staging="$work/$app_name.app"
mkdir -p "$staging/Contents/MacOS" "$staging/Contents/Resources"
sed "s/@VERSION@/$version/g" "$macos/Info.plist" > "$staging/Contents/Info.plist"
plutil -lint -s "$staging/Contents/Info.plist" || fail "the generated Info.plist is not valid."
printf 'APPL????' > "$staging/Contents/PkgInfo"
cp "$binary" "$staging/Contents/MacOS/$executable"
chmod 755 "$staging/Contents/MacOS/$executable"
cp "$macos/AppIcon.icns" "$staging/Contents/Resources/AppIcon.icns"
codesign --force --sign - --timestamp=none "$staging"
codesign --verify --strict "$staging"

# Publish a fresh install exclusively, or atomically swap with the previous bundle.
python3 - "$staging" "$installed" <<'PY'
import ctypes
import errno
import os
import sys

rename = ctypes.CDLL(None, use_errno=True).renamex_np
rename.argtypes = (ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint)
RENAME_EXCL = 0x04
RENAME_SWAP = 0x02
source, destination = map(os.fsencode, sys.argv[1:])
result = rename(source, destination, RENAME_EXCL)
if result == -1 and ctypes.get_errno() == errno.EEXIST:
    result = rename(source, destination, RENAME_SWAP)
if result == -1:
    sys.exit(f"install_app: could not publish Trama.app: {os.strerror(ctypes.get_errno())}")
PY

printf 'Installed %s %s in %s\n' "$app_name" "$version" "$installed"
printf 'Open it from the Dock, Finder or Spotlight. If it was running, quit and reopen it to use this version.\n'
