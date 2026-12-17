#!/usr/bin/env bash
# Build linkscope into ./dist/linkscope.
#   ./build.sh          check tools, build
#   ./build.sh clean    remove build output
set -euo pipefail
cd "$(dirname "$0")"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
fail() { printf '\033[31m%s\033[0m\n' "$*" >&2; exit 1; }

if [[ "${1:-}" == "clean" ]]; then
  cargo clean
  rm -rf dist
  bold "Cleaned."
  exit 0
fi

# Rust
if ! command -v cargo >/dev/null 2>&1; then
  [[ -f "$HOME/.cargo/env" ]] && source "$HOME/.cargo/env"
fi
command -v cargo >/dev/null 2>&1 || fail "Rust is not installed. Install it with:
  curl https://sh.rustup.rs -sSf | sh"

# C++ compiler (for Ableton Link)
if ! xcrun --find clang++ >/dev/null 2>&1; then
  fail "No C++ compiler found. Install the Xcode command line tools with:
  xcode-select --install"
fi

# CMake (for Ableton Link)
if ! command -v cmake >/dev/null 2>&1; then
  if command -v brew >/dev/null 2>&1; then
    read -r -p "CMake is needed to build Ableton Link. Install it with Homebrew now? [Y/n] " answer
    if [[ -z "$answer" || "$answer" =~ ^[Yy] ]]; then
      brew install cmake
    else
      fail "CMake is required. Install it with: brew install cmake"
    fi
  else
    fail "CMake is required. Install Homebrew (https://brew.sh), then: brew install cmake"
  fi
fi

bold "Building linkscope (release)…"
cargo build --release

mkdir -p dist
cp target/release/linkscope dist/linkscope
bold "Built dist/linkscope ($(du -h dist/linkscope | cut -f1))"

[[ -z "${LINKSCOPE_RUN:-}" ]] && echo "Start it with:  ./run.sh   (or double-click linkscope.command in Finder)"
exit 0
