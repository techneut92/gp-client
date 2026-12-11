#!/bin/sh
# Fetches gp-protocol into ../gp-protocol beside the checkout, where Cargo.toml reads it, at the commit the workspace
# builds against. Goes away when Cargo.toml takes gp-protocol as a git dependency pinned by rev.
set -eu

rev=0c00fa4b0545e2b84f058012e6c9fded44a41dec
dir=$(dirname "$0")/../../gp-protocol

if [ -e "$dir" ]; then
  echo "ci-gp-protocol.sh: $dir already exists" >&2
  exit 1
fi
git init -q "$dir"
git -C "$dir" fetch -q --depth 1 https://github.com/techneut92/gp-protocol "$rev"
git -C "$dir" checkout -q --detach FETCH_HEAD
