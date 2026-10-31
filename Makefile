.PHONY: build test universal bench lint doctor ffi clean-rust app dmg test-swift

# The SDK `make doctor` found to build SwiftUI's macros (build.noindex/sdkroot).
ifneq ($(wildcard build.noindex/sdkroot),)
export SDKROOT ?= $(shell cat build.noindex/sdkroot)
endif

build:
	cargo build --release

# grain-ffi's tests need its test-hooks feature, so they run on their own.
test:
	cargo test --workspace --exclude grain-ffi --features grain-core/testkit && cargo test -p grain-ffi --features test-hooks && $(MAKE) ffi && $(MAKE) test-swift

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

# The Rust engine for the app: a universal static library, the Swift bindings
# and the C module the Swift package links (Task 21).
FFI_OUT := build.noindex/ffi
BINDINGS_OUT := build.noindex/bindings
ffi:
	MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --release -p grain-ffi --target aarch64-apple-darwin
	MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --release -p grain-ffi --target x86_64-apple-darwin
	mkdir -p $(FFI_OUT)
	lipo -create -output $(FFI_OUT)/libgrain_ffi.a \
		target/aarch64-apple-darwin/release/libgrain_ffi.a \
		target/x86_64-apple-darwin/release/libgrain_ffi.a
	MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --release -p grain-ffi
	rm -rf $(BINDINGS_OUT)
	cargo run --release -p grain-ffi --bin uniffi-bindgen -- generate \
		--library target/release/libgrain_ffi.dylib --language swift --out-dir $(BINDINGS_OUT)
	mkdir -p app/Sources/GrainFFI app/Sources/grain_ffiFFI/include
	cp $(BINDINGS_OUT)/grain_ffi.swift app/Sources/GrainFFI/grain_ffi.swift
	cp $(BINDINGS_OUT)/grain_ffiFFI.h app/Sources/grain_ffiFFI/include/grain_ffiFFI.h
	cp $(BINDINGS_OUT)/grain_ffiFFI.modulemap app/Sources/grain_ffiFFI/include/module.modulemap
	MACOSX_DEPLOYMENT_TARGET=15.0 cargo rustc --release -p grain-ffi --lib --crate-type staticlib \
		-- --print native-static-libs 2>&1 \
		| sed -n 's/.*native-static-libs: //p' | tail -n 1 > $(FFI_OUT)/native-static-libs.txt
	test -s $(FFI_OUT)/native-static-libs.txt
	@echo "native-static-libs: $$(cat $(FFI_OUT)/native-static-libs.txt)"

clean-rust:
	cargo clean

app:
	$(MAKE) ffi && app/build.sh

dmg:
	$(MAKE) ffi && app/build.sh --dmg

# FILTER=SmokeTests runs one suite or test.
test-swift:
	scripts/swift-test.sh --package-path app $(if $(FILTER),--filter '$(FILTER)')
