#!/bin/sh
# Package one built target into dist/. Usage: scripts/dist.sh <tag> <rust-target> <os> <arch>
# Writes dist/okf-<tag>-<os>-<arch>.tar.gz (okf, LICENSE, NOTICE). With os=skill it writes
# dist/okf-skill-<tag>.tar.gz (skills/okf) instead and ignores the target.
set -eu
tag=$1; target=${2:-}; os=${3:-}; arch=${4:-}
mkdir -p dist
if [ "$os" = skill ]; then
  tar -czf "dist/okf-skill-$tag.tar.gz" skills/okf skills/wikiskill LICENSE NOTICE
  exit 0
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp "target/$target/release/okf" LICENSE NOTICE "$stage/"
tar -czf "dist/okf-$tag-$os-$arch.tar.gz" -C "$stage" okf LICENSE NOTICE
