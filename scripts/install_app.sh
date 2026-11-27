#!/bin/sh
# Builds the desktop app in release, packs it as Trama.app, signs it ad hoc and installs it in
# ~/Applications, where the Dock, Finder and Spotlight find it. Run it again to update: the new
# bundle replaces the old one. The script neither opens the app nor touches the instance
# (~/.trama); the person opens it.
#
# Usage: scripts/install_app.sh
#
# It stops before the release build when the disk holding the build has less than
# TRAMA_APP_MIN_FREE_GIB free (20 by default). The build goes to CARGO_TARGET_DIR, or target/.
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

root=$(cd "$(dirname "$0")/.." && pwd)
macos="$root/scripts/macos"
target=${CARGO_TARGET_DIR:-"$root/target"}
case $target in
    /*) ;;
    *) target="$root/$target" ;;
esac

# The workspace version, from the [workspace.package] table of the root Cargo.toml.
version=$(awk '
    /^\[/ { section = $0; next }
    section == "[workspace.package]" && $1 == "version" {
        split($0, quoted, "\""); print quoted[2]; exit
    }
' "$root/Cargo.toml")
[ -n "$version" ] || fail "no version in the [workspace.package] table of $root/Cargo.toml."

# The free space where the build writes: the target folder or, before the first build, the
# nearest folder above it that exists.
disk=$target
while [ ! -d "$disk" ]; do
    disk=$(dirname "$disk")
done
free_kib=$(df -Pk "$disk" | awk 'NR == 2 { print $4 }')
free_gib=$((free_kib / 1048576))
if [ "$free_gib" -lt "$min_free_gib" ]; then
    fail "only $free_gib GiB free on the disk of $disk; the release build needs $min_free_gib GiB. Free some space and run again."
fi

cd "$root"
printf 'Building %s %s in release (%s GiB free)\n' "$app_name" "$version" "$free_gib"
cargo build --release --locked -p trama-app --bin "$executable"

# The bundle is put together and signed next to the build, then copied into place.
staging="$target/app/$app_name.app"
rm -rf "$staging"
mkdir -p "$staging/Contents/MacOS" "$staging/Contents/Resources"
sed "s/@VERSION@/$version/g" "$macos/Info.plist" > "$staging/Contents/Info.plist"
plutil -lint -s "$staging/Contents/Info.plist" || fail "the generated Info.plist is not valid."
printf 'APPL????' > "$staging/Contents/PkgInfo"
cp "$target/release/$executable" "$staging/Contents/MacOS/$executable"
chmod 755 "$staging/Contents/MacOS/$executable"
cp "$macos/AppIcon.icns" "$staging/Contents/Resources/AppIcon.icns"
codesign --force --sign - --timestamp=none "$staging"
codesign --verify --strict "$staging"

# The new bundle lands beside the old one and takes its place, so an update never leaves files
# of the previous version behind.
applications="$HOME/Applications"
installed="$applications/$app_name.app"
incoming="$applications/.$app_name.app.incoming"
mkdir -p "$applications"
rm -rf "$incoming"
ditto "$staging" "$incoming"
rm -rf "$installed"
mv "$incoming" "$installed"
codesign --verify --strict "$installed"

printf 'Installed %s %s in %s\n' "$app_name" "$version" "$installed"
printf 'Open it from the Dock, Finder or Spotlight. If it was running, quit and reopen it to use this version.\n'
