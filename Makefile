.DEFAULT_GOAL := release
.PHONY: build release archive package package-offline check-package run daemon ui stop doctor configure install-dicts test lint fmt install-mutants mutants verify

CARGO_TARGET_DIR ?= target
export CARGO_TARGET_DIR

build:
	cargo build --workspace --locked
	install -m755 packaging/linux/kbd53-ui packaging/linux/kbd53-indicator "$(CARGO_TARGET_DIR)/debug/"

release:
	./scripts/build-release.sh

archive: release
	./scripts/package-linux.sh --archive-only

package: release
	./scripts/package-linux.sh

package-offline: export CARGO_NET_OFFLINE = true
package-offline: release
	./scripts/package-linux.sh --offline

check-package:
	./scripts/test-package.sh

run: build
	"$(CARGO_TARGET_DIR)/debug/kbd53d"

daemon: build
	@"$(CARGO_TARGET_DIR)/debug/kbd53d" </dev/null >/dev/null 2>&1 &

ui: build
	"$(CARGO_TARGET_DIR)/debug/kbd53-ui"

stop:
	"$(CARGO_TARGET_DIR)/debug/kbd53" quit

doctor: build
	"$(CARGO_TARGET_DIR)/debug/kbd53" doctor

configure: build
	"$(CARGO_TARGET_DIR)/debug/kbd53" configure

install-dicts:
	./scripts/fetch-dicts.sh

test:
	cargo test --locked --workspace

install-mutants:
	cargo install --locked --version 27.1.0 --root target/tools cargo-mutants

mutants:
	./scripts/test-mutants.sh

verify: lint test mutants
	cargo fmt --all -- --check

lint:
	cargo clippy --locked --workspace --all-targets -- -D warnings

fmt:
	cargo fmt --all
