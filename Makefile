CARGO       ?= cargo
TARGET_DIR  := target
RELEASE_BIN := $(TARGET_DIR)/release/ferrumite
DEV_BIN     := $(TARGET_DIR)/debug/ferrumite

.PHONY: all build build-dev build-release run run-dev run-release check test test-all clean help

all: build

# ── Build ────────────────────────────────────────────────────────────────
build: build-release

build-dev:
	$(CARGO) build

build-release:
	$(CARGO) build --release

# ── Run ──────────────────────────────────────────────────────────────────
run: run-release

run-dev: build-dev
	$(DEV_BIN)

run-release: build-release
	$(RELEASE_BIN)

# ── Quality gates ────────────────────────────────────────────────────────
check:
	$(CARGO) check --workspace --all-targets

test:
	$(CARGO) test -p ferrum-shm-bridge

test-all:
	$(CARGO) test --workspace

clean:
	$(CARGO) clean

help:
	@echo "Targets:"
	@echo "  build         - build release (default)"
	@echo "  build-dev     - build debug"
	@echo "  build-release - build release"
	@echo "  run           - run release"
	@echo "  run-dev       - build + run debug"
	@echo "  run-release   - build + run release"
	@echo "  check         - cargo check --workspace --all-targets"
	@echo "  test          - cargo test for the new SHM bridge crate"
	@echo "  test-all      - cargo test for every workspace crate"
	@echo "  clean         - cargo clean"
