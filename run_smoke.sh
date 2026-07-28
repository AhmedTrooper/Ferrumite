#!/bin/bash
# run_smoke.sh
# Runs the minimal example app (examples/minimal) as an in-tree smoke
# UI testing environment. It exercises the following capabilities:
# 1. Window API (open + close via window:close permission)
# 2. Invoke / IPC (greet + greet_optional handlers)
#
# Prerequisite: Rust 1.85+ and dependencies (see README.md).

set -e

echo "Building and running the Ferrumite smoke UI (examples/minimal)..."
cargo run -p minimal --release