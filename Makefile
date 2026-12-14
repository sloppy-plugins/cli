.DEFAULT_GOAL := help
SHELL := /bin/sh
RUST_TOOLCHAIN ?= 1.97.1
CARGO := sh scripts/cargo.sh $(RUST_TOOLCHAIN)
CARGO_FLAGS ?= --locked
export MACOSX_DEPLOYMENT_TARGET ?= 13.0
export PYTHONDONTWRITEBYTECODE := 1
export PYTHONWARNINGS := error
SHIPPING ?= 0
export SLOPPY_SHIPPING := $(SHIPPING)
SWIFT_SCRATCH ?= $(CURDIR)/native/.build$(if $(filter 1,$(SHIPPING)),-shipping,)
CLI_VERSION = $(shell python3 -c 'import tomllib; from pathlib import Path; print(tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"])')
BUMP ?= patch
VERSION ?=
export BUMP VERSION RUST_TOOLCHAIN
ARCH := $(shell uname -m)
DIST ?= $(CURDIR)/dist
PACKAGE ?= $(DIST)/sloppy-cli-$(CLI_VERSION)-macos-$(ARCH).pkg
TEAM_ID ?= Z6CZAP47V9
APPLICATION_IDENTITY ?= 3B3E88A7B67886B2EA3140EC7D615BA4BF43CFE1
INSTALLER_IDENTITY ?= EAE23164CB8893D3C389A356E4D16B206E44C356
SIGNING_KEYCHAIN ?=
NOTARY_PROFILE ?= sloppy-notary
NOTARY_TIMEOUT ?= 30m
RECEIPT ?= $(DIST)/notary/$(ARCH).json
export SLOPPY_TEAM_ID := $(TEAM_ID)
export SLOPPY_DEVELOPER_APPLICATION_CERT := $(APPLICATION_IDENTITY)
export SLOPPY_DEVELOPER_INSTALLER_CERT := $(INSTALLER_IDENTITY)
export SLOPPY_SIGNING_KEYCHAIN := $(SIGNING_KEYCHAIN)
export SLOPPY_NOTARY_PROFILE := $(NOTARY_PROFILE)
export SLOPPY_NOTARY_TIMEOUT := $(NOTARY_TIMEOUT)

.PHONY: help deps check format-check rust-check build manager-build package release verify notary-finish notary-status notary-log management-check version-bump
help:
	@printf '%s\n' 'make deps           Install pinned Rust toolchain' 'make check          Check release tooling and vendored SDK integrity' 'make rust-check     Format, lint and test portable crates' 'make build          Build the CLI and manager backend' 'make manager-build  Build the macOS companion' 'make package        Create a local development installer' 'make release        Sign, notarize and verify a shipping installer' 'make notary-finish  Resume a saved submission without rebuilding' 'make verify         Verify an existing release installer' 'make version-bump   Bump release version (BUMP=patch|minor|major or VERSION=X.Y.Z)'
deps:
	rustup toolchain install $(RUST_TOOLCHAIN) --profile minimal --component clippy --component rustfmt
check:
	python3 -m unittest discover -s tests -v
	python3 scripts/vendor-sdk.py --check
format-check:
	$(CARGO) fmt --all --check
rust-check: format-check
	$(CARGO) clippy $(CARGO_FLAGS) --workspace --all-targets -- -D warnings
	$(CARGO) test $(CARGO_FLAGS) --workspace
build:
	$(CARGO) build $(CARGO_FLAGS) --release --workspace
manager-build: build
	sh scripts/swift.sh swift build --package-path native --scratch-path "$(SWIFT_SCRATCH)" --cache-path "$(SWIFT_SCRATCH)/cache" --configuration release -Xswiftc -warnings-as-errors -Xcc -Werror -Xlinker -fatal_warnings
package: manager-build
	python3 scripts/package.py --binary-directory "$(SWIFT_SCRATCH)/release" --output "$(PACKAGE)"
release:
	python3 scripts/signing.py preflight --receipt "$(RECEIPT)"
	SLOPPY_RELEASE=1 $(MAKE) package SHIPPING=1
	$(MAKE) notary-finish
notary-finish:
	python3 scripts/signing.py notarize "$(PACKAGE)" --receipt "$(RECEIPT)"
	$(MAKE) verify
notary-status:
	python3 scripts/signing.py status "$(PACKAGE)" --receipt "$(RECEIPT)"
notary-log:
	python3 scripts/signing.py log "$(PACKAGE)" --receipt "$(RECEIPT)"
verify:
	python3 scripts/verify-release.py "$(PACKAGE)" --version "$(CLI_VERSION)"
management-check: manager-build
	"$(SWIFT_SCRATCH)/release/SloppyPluginsManagement" --validate-management

version-bump:
	python3 scripts/version-bump.py --toolchain "$(RUST_TOOLCHAIN)" --part "$$BUMP" $${VERSION:+--version "$$VERSION"}
