.PHONY: build test universal bench lint doctor

# The SDK `make doctor` found to build SwiftUI's macros (build.noindex/sdkroot).
ifneq ($(wildcard build.noindex/sdkroot),)
export SDKROOT ?= $(shell cat build.noindex/sdkroot)
endif

build:
	cargo build --release

test:
	cargo test --workspace

universal:
	MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --release -p grain-cli --target aarch64-apple-darwin
	MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --release -p grain-cli --target x86_64-apple-darwin
	mkdir -p target/universal
	lipo -create -output target/universal/grain target/aarch64-apple-darwin/release/grain target/x86_64-apple-darwin/release/grain

bench:
	cargo run --release -p grain-cli -- bench

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets --all-features -- -D warnings
	scripts/ffi-lint.sh

doctor:
	scripts/doctor.sh
