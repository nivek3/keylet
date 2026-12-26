#!/bin/bash
set -euo pipefail
umask 077
unset CDPATH
cd "$(dirname "$0")/.."

mode=${1-}
if [[ $# -gt 1 || ( $# -eq 1 && $mode != --all && $mode != --portable ) ]]; then
  echo 'Usage: check-native.sh [--all|--portable]' >&2
  exit 2
fi

if [[ $mode == --portable ]]; then
  # The examples import the package through its generated declarations.
  pnpm --dir node exec tsc -p tsconfig.json
  pnpm --dir node run check
else
  export CARGO_TARGET_DIR="$PWD/target"
  export MACOSX_DEPLOYMENT_TARGET=14.0
  if [[ $mode == --all ]]; then
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
  fi
  cargo test --workspace --locked
fi

python3 -m unittest discover -s tests -p 'test_*.py'

if [[ $mode == --all ]]; then
  pnpm --dir node run build
  pnpm --dir node run check
  pnpm --dir node test
fi
