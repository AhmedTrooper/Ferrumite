#!/bin/bash
# run_smoke.sh
# This script runs the demo application to serve as an in-tree smoke UI testing environment.
# The demo app UI (ui/index.html) exercises the following capabilities:
# 1. Window API (Center, Focus)
# 2. Invoke / Shell (Open URL)
# 3. Dialog (Message Box)
# 4. File System (Read AppData)
#
# Prerequisite: Rust 1.85+ and dependencies (see README.md).

set -e

echo "Building and running the Ferrumite smoke UI (demo-app)..."
cargo run -p demo-app --release
