.DEFAULT_GOAL := release
.PHONY: linux macos macos-dmg install-zigbuild install-rcodesign check-macos build release archive package package-offline check-package run daemon ui stop doctor configure install-dicts test lint fmt install-mutants mutants verify

CARGO_TARGET_DIR ?= target
export CARGO_TARGET_DIR

PLATFORM ?= $(if $(filter Darwin,$(shell uname -s)),macos,linux)
ifeq ($(shell uname -s),Darwin)
ifeq ($(origin MACOS_ARCH),undefined)
# Development commands need just the local Rust target.
build release run daemon ui configure: MACOS_ARCH = $(shell uname -m)
endif
endif
MACOS_ARCH ?= universal
DIST_DIR ?= dist
export PLATFORM MACOS_ARCH DIST_DIR LINUX_GLIBC

DEBUG_DIR := $(CARGO_TARGET_DIR)/debug
ifeq ($(shell uname -s),Darwin)
DEBUG_DIR := $(CARGO_TARGET_DIR)/$(shell rustc -vV | sed -n 's/^host: //p')/debug
else ifneq ($(LINUX_GLIBC),)
DEBUG_DIR := $(CARGO_TARGET_DIR)/x86_64-unknown-linux-gnu/debug
endif

build:
	./scripts/build-release.sh --debug

release:
	./scripts/build-release.sh

linux:
	./scripts/build-release.sh --linux --package

macos:
	./scripts/build-release.sh --macos --package

ifeq ($(shell uname -s),Darwin)
macos-dmg: macos
	./scripts/macos-dmg.sh "$(MACOS_PACKAGE)"
else
macos-dmg:
	@echo "Building a DMG requires macOS and hdiutil." >&2
	@exit 2
endif

archive:
	./scripts/build-release.sh --archive-only

package:
	./scripts/build-release.sh --package

package-offline:
	./scripts/build-release.sh --package --offline

check-package:
ifneq ($(PLATFORM),macos)
	./scripts/test-package.sh "$(DIST_DIR)"
endif
ifneq ($(PLATFORM),linux)
	$(MAKE) check-macos
endif

MACOS_PACKAGE = $(DIST_DIR)/kbd53-$(shell python3 scripts/workspace_version.py)-macos-$(MACOS_ARCH).zip
check-macos:
ifeq ($(shell uname -s),Darwin)
	./scripts/test-macos-native.sh "$(MACOS_PACKAGE)"
else
	python3 scripts/test-macos.py "$(MACOS_PACKAGE)"
endif

install-zigbuild:
	python3 -m pip install --only-binary=:all: --no-deps --target target/tools/zig-dist ziglang==0.15.2
	cargo install --locked --version 0.23.0 --root target/tools cargo-zigbuild

install-rcodesign:
	cargo install --locked --version 0.29.0 --root target/tools --bin rcodesign apple-codesign

ifeq ($(shell uname -s),Darwin)
# Start the real bundle via Launch Services so macOS can identify the
# application when requesting permissions, including in a development run.
run ui daemon configure: macos
	mkdir -p "$(CARGO_TARGET_DIR)/macos-$(MACOS_ARCH)"
	ditto -x -k "$(MACOS_PACKAGE)" "$(CARGO_TARGET_DIR)/macos-$(MACOS_ARCH)"
	codesign --verify --deep --strict "$(CARGO_TARGET_DIR)/macos-$(MACOS_ARCH)/kbd53.app"
	open $(if $(filter daemon,$@),,-W) "$(CARGO_TARGET_DIR)/macos-$(MACOS_ARCH)/kbd53.app" $(if $(filter daemon,$@),--args --autostart)
else
run: build
	"$(DEBUG_DIR)/kbd53d"

daemon: build
	@"$(DEBUG_DIR)/kbd53d" </dev/null >/dev/null 2>&1 &

ui: build
	"$(DEBUG_DIR)/kbd53-ui"

configure: build
	"$(DEBUG_DIR)/kbd53" configure
endif

stop:
	"$(DEBUG_DIR)/kbd53" quit

doctor: build
	"$(DEBUG_DIR)/kbd53" doctor

install-dicts:
	./scripts/fetch-dicts.sh

test:
	cargo test --locked --workspace
	python3 tests/test_localization.py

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
