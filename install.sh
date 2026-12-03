#!/bin/sh
# Install okf from a GitHub release, and optionally its agent skill.
#
#   curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/samhvw8/okf/main/install.sh | sh -s -- --skill ~/.claude/skills
#
# Options (or env): --version vX.Y.Z (OKF_VERSION, default: latest)
#                   --bin-dir DIR    (OKF_BIN_DIR, default: ~/.local/bin)
#                   --skill DIR      (OKF_SKILL_DIR: also unpack skills/okf into DIR/okf)
#                   --force          (OKF_FORCE=1: replace an existing DIR/okf)
# OKF_BASE_URL overrides the download base (for tests): <base>/<tag>/<asset>.
# Every archive is checked against the release's SHA256SUMS before it is unpacked.
set -eu

repo=samhvw8/okf
version=${OKF_VERSION:-}
bin_dir=${OKF_BIN_DIR:-$HOME/.local/bin}
skill_dir=${OKF_SKILL_DIR:-}
force=${OKF_FORCE:-}
while [ $# -gt 0 ]; do
  case $1 in
    --version) version=$2; shift 2 ;;
    --bin-dir) bin_dir=$2; shift 2 ;;
    --skill) skill_dir=$2; shift 2 ;;
    --force) force=1; shift ;;
    -h|--help) sed -n '2,12p' "$0" 2>/dev/null || true; exit 0 ;;
    *) echo "okf install: unknown option $1" >&2; exit 2 ;;
  esac
done

die() { echo "okf install: $*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "needs $1"; }
need curl; need tar; need uname

case $(uname -s) in
  Darwin) os=darwin ;;
  Linux) os=linux ;;
  *) die "unsupported OS $(uname -s); build from source: cargo install --git https://github.com/$repo --locked" ;;
esac
case $(uname -m) in
  arm64|aarch64) arch=arm64 ;;
  x86_64|amd64) arch=amd64 ;;
  *) die "unsupported CPU $(uname -m)" ;;
esac

if [ -z "$version" ]; then
  version=$(curl -fsSL "https://api.github.com/repos/$repo/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1)
  [ -n "$version" ] || die "could not read the latest release tag"
fi
base=${OKF_BASE_URL:-https://github.com/$repo/releases/download}

if command -v sha256sum >/dev/null 2>&1; then sha() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
else die "needs sha256sum or shasum"; fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$base/$version/SHA256SUMS" -o "$tmp/SHA256SUMS" || die "no SHA256SUMS for $version"

fetch() { # asset -> verified file in $tmp
  curl -fsSL "$base/$version/$1" -o "$tmp/$1" || die "download failed: $1"
  want=$(grep " \*\{0,1\}$1\$" "$tmp/SHA256SUMS" | cut -d' ' -f1)
  [ -n "$want" ] || die "$1 is not in SHA256SUMS"
  [ "$(sha "$tmp/$1")" = "$want" ] || die "checksum mismatch for $1"
}

asset="okf-$version-$os-$arch.tar.gz"
fetch "$asset"
mkdir -p "$tmp/bin" "$bin_dir"
tar -xzf "$tmp/$asset" -C "$tmp/bin"
install -m 0755 "$tmp/bin/okf" "$bin_dir/okf" 2>/dev/null || { cp "$tmp/bin/okf" "$bin_dir/okf"; chmod 0755 "$bin_dir/okf"; }
echo "okf $version -> $bin_dir/okf"
case ":$PATH:" in *":$bin_dir:"*) ;; *) echo "note: $bin_dir is not on PATH" ;; esac
echo "next: okf install    # the plan for the okf skill and hooks in your agent harnesses (--yes applies it)"

if [ -n "$skill_dir" ]; then
  sasset="okf-skill-$version.tar.gz"
  fetch "$sasset"
  mkdir -p "$tmp/skill" "$skill_dir"
  tar -xzf "$tmp/$sasset" -C "$tmp/skill"
  if [ -e "$skill_dir/okf" ] || [ -L "$skill_dir/okf" ]; then
    # A link usually belongs to a skill manager (ccp, a plugin): never replace it silently.
    [ -n "$force" ] || die "$skill_dir/okf exists; pass --force to replace it (a link is replaced by a plain folder)"
    rm -rf "$skill_dir/okf"
  fi
  cp -R "$tmp/skill/skills/okf" "$skill_dir/okf"
  echo "skill -> $skill_dir/okf (set OKF_TEMPLATES=$skill_dir/okf/templates)"
fi
