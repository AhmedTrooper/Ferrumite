CARGO             ?= cargo
BUN               ?= bun
TARGET_DIR        := target
CLI_BIN_RELEASE   := $(TARGET_DIR)/release/ferrumite-cli
CLI_BIN_DEV       := $(TARGET_DIR)/debug/ferrumite-cli

# Resource bounds for Servo/workspace builds & precommit (16 GB RAM / SSD safe)
PRECOMMIT_CORES   ?= 3
PRECOMMIT_THREADS ?= 6
CARGO_JOBS        ?= 2
RUST_TEST_THREADS ?= $(PRECOMMIT_THREADS)
CARGO_INCREMENTAL ?= 0
BOUNDED           := PRECOMMIT_CORES=$(PRECOMMIT_CORES) \
	PRECOMMIT_THREADS=$(PRECOMMIT_THREADS) \
	CARGO_JOBS=$(CARGO_JOBS) \
	RUST_TEST_THREADS=$(RUST_TEST_THREADS) \
	CARGO_INCREMENTAL=$(CARGO_INCREMENTAL) \
	./.githooks/run-bounded.sh

.PHONY: all build build-dev build-release cli-dev cli-release \
	run run-dev run-release run-demo \
	js-deps build-js typecheck-js bridge-check \
	test test-js test-rust test-all \
	fmt fmt-check clippy check-rust check \
	precommit hooks clean help

all: build

# ── Build ────────────────────────────────────────────────────────────────
build: build-release build-js

build-dev:
	$(BOUNDED) $(CARGO) build -j $(CARGO_JOBS) --workspace --all-targets

build-release:
	$(BOUNDED) $(CARGO) build -j $(CARGO_JOBS) --workspace --release

cli-dev:
	$(BOUNDED) $(CARGO) build -j $(CARGO_JOBS) -p ferrumite-cli

cli-release:
	$(BOUNDED) $(CARGO) build -j $(CARGO_JOBS) --release -p ferrumite-cli

# ── Run ──────────────────────────────────────────────────────────────────
run: run-release

run-dev:
	$(CARGO) run -p minimal

run-release:
	$(CARGO) run --release -p minimal

run-demo:
	$(CARGO) run --release -p capability-demo

# ── JavaScript / TypeScript (Bun only) ───────────────────────────────────
js-deps:
	@if [ ! -x packages/api/node_modules/.bin/tsc ]; then (cd packages/api && $(BUN) install --frozen-lockfile); fi
	@if [ ! -x packages/test/node_modules/.bin/tsc ]; then (cd packages/test && $(BUN) install --frozen-lockfile); fi

build-js: js-deps
	(cd packages/api && $(BUN) run build)
	(cd packages/test && $(BUN) run build)

typecheck-js: js-deps
	(cd packages/api && $(BUN) x tsc --noEmit)
	(cd packages/test && $(BUN) x tsc --noEmit)

bridge-check:
	@set -e; \
	trap 'rm -f bridge-manifest.json' EXIT; \
	$(BOUNDED) $(CARGO) run --quiet -j $(CARGO_JOBS) -p ferrum-bridge-contract --bin ferrum-bridge-manifest -- manifest --out bridge-manifest.json --workspace .; \
	$(BOUNDED) $(CARGO) run --quiet -j $(CARGO_JOBS) -p ferrum-bridge-contract --bin ferrum-bridge-manifest -- shim --workspace . --shim packages/api/shim.js; \
	FERRUM_HEADLESS=1 $(BOUNDED) $(BUN) packages/test/test_ui_smoke.js

# ── Quality gates ────────────────────────────────────────────────────────
test-js: build-js bridge-check
	$(BUN) packages/api/test_drift.js
	$(BUN) packages/test/test_shim_isolation.js

test-rust:
	@if [ -z "$$DISPLAY" ] && [ -z "$$WAYLAND_DISPLAY" ] && command -v xvfb-run >/dev/null 2>&1; then \
		$(BOUNDED) xvfb-run -a $(CARGO) test -j $(CARGO_JOBS) --workspace; \
	else \
		$(BOUNDED) $(CARGO) test -j $(CARGO_JOBS) --workspace; \
	fi

test: test-js test-rust

test-all: test

fmt:
	$(CARGO) fmt --all

fmt-check:
	$(CARGO) fmt --all -- --check

clippy:
	$(BOUNDED) $(CARGO) clippy -j $(CARGO_JOBS) --workspace --all-targets --all-features -- -D warnings

check-rust:
	$(BOUNDED) $(CARGO) check -j $(CARGO_JOBS) --workspace --all-targets

check: check-rust typecheck-js

precommit:
	$(MAKE) test
	$(MAKE) fmt-check
	$(MAKE) clippy
	$(MAKE) build-js
	$(MAKE) check

hooks:
	git config core.hooksPath .githooks

clean:
	$(CARGO) clean
	rm -rf packages/api/dist packages/test/dist bridge-manifest.json

help:
	@echo "Targets:"
	@echo "  build         - build release Rust workspace + JS/TS packages (default)"
	@echo "  build-dev     - cargo build --workspace --all-targets (bounded)"
	@echo "  build-release - cargo build --workspace --release (bounded)"
	@echo "  cli-dev       - build debug ferrumite-cli ($(CLI_BIN_DEV))"
	@echo "  cli-release   - build release ferrumite-cli ($(CLI_BIN_RELEASE))"
	@echo "  run           - run release minimal example (default)"
	@echo "  run-dev       - run debug minimal example"
	@echo "  run-release   - run release minimal example"
	@echo "  run-demo      - run release capability-demo example"
	@echo "  js-deps       - install frozen Bun deps in packages/api and packages/test"
	@echo "  build-js      - compile TypeScript packages via Bun"
	@echo "  typecheck-js  - run tsc --noEmit via Bun in packages/api and packages/test"
	@echo "  bridge-check  - verify Rust bridge manifest vs shim.js + headless UI smoke"
	@echo "  test          - run JS bridge/drift/isolation tests + workspace Rust tests"
	@echo "  test-js       - run JS/TS drift, shim isolation, and bridge contract tests"
	@echo "  test-rust     - run cargo test --workspace (bounded; auto-uses xvfb-run if headless)"
	@echo "  test-all      - alias for test"
	@echo "  fmt           - format all Rust crates"
	@echo "  fmt-check     - verify Rust formatting (cargo fmt --all -- --check)"
	@echo "  clippy        - cargo clippy --workspace --all-targets --all-features -- -D warnings (bounded)"
	@echo "  check-rust    - cargo check --workspace --all-targets (bounded)"
	@echo "  check         - run check-rust + typecheck-js"
	@echo "  precommit     - run all pre-commit phases in order (bounded)"
	@echo "  hooks         - enable checked-in .githooks/pre-commit via core.hooksPath"
	@echo "  clean         - remove Rust target/ and JS dist/ build outputs"
	@echo ""
	@echo "Resource bounds (override via make VAR=...):"
	@echo "  PRECOMMIT_CORES=$(PRECOMMIT_CORES) PRECOMMIT_THREADS=$(PRECOMMIT_THREADS) CARGO_JOBS=$(CARGO_JOBS) CARGO_INCREMENTAL=$(CARGO_INCREMENTAL)"
