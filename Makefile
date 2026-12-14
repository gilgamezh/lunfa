# Lunfa developer tasks. `make` lists them. CI runs the same commands (`make ci` = the Linux checks job).
# Recipes use plain cargo so they also work where make is missing (Windows CI calls cargo directly).

CARGO   ?= cargo
MSRV    := 1.95.0
SHOTS   := target/screenshots
export CARGO_BUILD_WARNINGS ?= deny
export INSTA_UPDATE ?= no

.DEFAULT_GOAL := help
.PHONY: help build run run-dev cli session test test-unit fmt fmt-check lint doc deny msrv keyring-matrix \
        layers docs docs-check smoke screenshot ci clean need-nextest need-deny

help: ## List the targets
	@grep -hE '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F ':.*## ' '{printf "  %-12s %s\n", $$1, $$2}'

build: ## Build everything (debug)
	$(CARGO) build --workspace --locked

run: ## Run the desktop app
	$(CARGO) run --locked --package lunfa-qt --bin lunfa

run-dev: ## Run the app, loading QML from disk (edit QML without rebuilding)
	LUNFA_QML_DIR=crates/lunfa-qt/src/qml $(CARGO) run --locked --package lunfa-qt --bin lunfa

run-demo: ## Run the app on demo data (no network), QML from disk: the UI team's loop
	LUNFA_QML_DIR=crates/lunfa-qt/src/qml $(CARGO) run --locked --package lunfa-qt --bin lunfa -- --backend demo

cli: ## Run lunfa-cli: make cli ARGS="info"
	@$(CARGO) run --quiet --locked --package lunfa-cli -- $(ARGS)

session: ## Interactive JSON-lines session (one command per line; see docs/commands.md)
	@$(CARGO) run --quiet --locked --package lunfa-cli -- session

test: need-nextest ## All tests (nextest) plus doctests
	$(CARGO) nextest run --workspace --locked --no-tests=fail
	$(CARGO) test --workspace --locked --doc

test-unit: ## All tests with plain cargo test (no nextest needed)
	$(CARGO) test --workspace --locked

fmt: ## Format the code
	$(CARGO) fmt --all

fmt-check: ## Check formatting
	$(CARGO) fmt --all --check

lint: ## Clippy, warnings are errors
	$(CARGO) clippy --workspace --all-targets --all-features --locked

doc: ## Build the API docs, warnings are errors
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc --workspace --no-deps --locked

deny: need-deny ## Advisories, licences, bans, sources
	$(CARGO) deny --locked check

msrv: ## Check the core and CLI build on the minimum Rust version
	$(CARGO) +$(MSRV) check --locked --package lunfa-core --package lunfa-cli

layers: ## Check the layer rules (no Qt in lunfa-core, only lunfa-qt uses the binding)
	$(CARGO) xtask layers

keyring-matrix: ## Linux: --diagnose under each keyring setup (needs dbus, gnome-keyring)
	$(CARGO) xtask keyring-matrix

docs: ## Regenerate docs/commands.md from the command registry
	$(CARGO) xtask docs

docs-check: ## Fail if docs/commands.md is stale
	$(CARGO) xtask docs --check

smoke: ## Run the app offscreen (presage, then demo data); fail on QML warnings; screenshots to target/screenshots/
	$(CARGO) xtask smoke --screenshot $(SHOTS)/lunfa.png
	$(CARGO) xtask smoke --demo --screenshot $(SHOTS)/lunfa-demo.png

screenshot: smoke ## Same as smoke; prints where the PNGs are
	@echo "screenshots: $(SHOTS)/lunfa.png $(SHOTS)/lunfa-demo.png"

ci: fmt-check lint test doc deny layers docs-check smoke ## Everything the Linux CI job runs

clean: ## Remove build output
	$(CARGO) clean

need-nextest:
	@$(CARGO) nextest --version >/dev/null 2>&1 || { echo "cargo-nextest is missing. Install it with: sudo pacman -S cargo-nextest"; exit 1; }

need-deny:
	@$(CARGO) deny --version >/dev/null 2>&1 || { echo "cargo-deny is missing. Install it with: sudo pacman -S cargo-deny"; exit 1; }
