#!/bin/sh
# Takes the screenshots of the desktop app for the review (L21): the empty center with the τ, the
# sidebar with a thread open on its transcript and grouped actions (image 3) and the composer with
# a draft (image 8), from sample data in a temporary instance (never ~/.trama).
#
# Usage: scripts/app_screenshots.sh [output directory]
# The default directory is target/screenshots. The renderer is GPUI's, off screen, so the
# screenshots have no window chrome (traffic lights and shadow) and need no screen recording
# permission.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/target/screenshots"}
mkdir -p "$out"
out=$(cd "$out" && pwd)

cd "$root"
cargo run --quiet -p trama-app --example screenshots -- "$out"
