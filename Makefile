.PHONY: help check-profiles device-tools rescue-image firmware host-linux host-windows dist-linux dist-windows dist-cli host-android android-apk android-release web-wasm web web-test dist dist-all package sync-check test-host test-device test clean

ANDROID_SDK ?= $(or $(ANDROID_HOME),$(ANDROID_SDK_ROOT),$(HOME)/Android/Sdk)
ANDROID_NDK ?= $(or $(ANDROID_NDK_HOME),$(ANDROID_NDK_LATEST_HOME),$(lastword $(sort $(wildcard $(ANDROID_SDK)/ndk/*))))
ANDROID_NDK_BIN ?= $(ANDROID_NDK)/toolchains/llvm/prebuilt/linux-x86_64/bin
ANDROID_JAVA_HOME ?= $(or $(JAVA_HOME),$(if $(wildcard /opt/android-studio/jbr),/opt/android-studio/jbr,))
VERSION ?= $(shell git describe --tags --always --dirty 2>/dev/null | sed 's/^v//' || echo dev)

help:
	@echo "YoudaoPenToolbox Build Targets:"
	@echo "  make dist             Build portable host outputs (dist-cli + web)"
	@echo "  make dist-all         Build all targets (dist-cli + android-release + web)"
	@echo "  make dist-linux       Stage Linux CLI + local WebUI -> dist/linux-x86_64/"
	@echo "  make dist-windows     Stage Windows CLI + local WebUI -> dist/windows-x86_64/"
	@echo "  make dist-cli         Stage Linux and Windows CLIs"
	@echo "  make android-apk      Build Android debug APK"
	@echo "  make android-release  Build Android release APK"
	@echo "  make web              Build static WebUSB + WASM edition -> dist/web/"
	@echo "  make web-test         Build and test WebUSB/WASM + embedded WebUI assets"
	@echo "  make device-tools     Build static aarch64 rescue-ctl/mtp-responder/miniapp_cli"
	@echo "  make rescue-image     Rebuild rescue.itb (mutates tracked profiles/*/rescue.itb)"
	@echo "  make firmware         Full U-Boot + kernel + initramfs + FIT rebuild"
	@echo "  make package          Package release archives + SHA256SUMS.txt -> dist/release/"
	@echo "  make sync-check       Verify shared core parity with sibling RK_MTP_DebugTool"
	@echo "  make test             Run host, device-tools, sync-check, and web tests"
	@echo "  make clean            Remove build outputs (keeps .build_cache)"

check-profiles:
	@test -s profiles/generic-rk3566/rescue.itb || (echo "ERROR: missing profiles/generic-rk3566/rescue.itb" >&2; exit 1)
	@test -s profiles/generic-rk3562/rescue.itb || (echo "ERROR: missing profiles/generic-rk3562/rescue.itb" >&2; exit 1)

device-tools:
	cd firmware/device-tools && cargo build --release --target aarch64-unknown-linux-musl

rescue-image: device-tools
	./firmware/scripts/build_initramfs.sh
	./firmware/scripts/build_fit.sh

firmware: device-tools
	./firmware/scripts/extract_p5_bins.sh
	./firmware/scripts/build_uboot_rk3566.sh
	./firmware/scripts/build_uboot_rk3562.sh
	./firmware/scripts/build_kernel.sh
	./firmware/scripts/build_initramfs.sh
	./firmware/scripts/build_fit.sh

host-linux:
	cargo build --release --package rk-rescue-cli

host-windows:
	cargo build --release --target x86_64-pc-windows-gnu --package rk-rescue-cli

dist-linux: check-profiles host-linux
	rm -rf dist/linux-x86_64
	mkdir -p dist/linux-x86_64
	cp -f target/release/pen-toolbox dist/linux-x86_64/pen-toolbox
	ln -sf pen-toolbox dist/linux-x86_64/rk-rescue
	cp -a profiles dist/linux-x86_64/profiles
	cp -f README.md README_EN.md LICENSE THIRD_PARTY_NOTICES.md dist/linux-x86_64/

dist-windows: check-profiles host-windows
	rm -rf dist/windows-x86_64
	mkdir -p dist/windows-x86_64
	cp -f target/x86_64-pc-windows-gnu/release/pen-toolbox.exe dist/windows-x86_64/pen-toolbox.exe
	cp -f target/x86_64-pc-windows-gnu/release/pen-toolbox.exe dist/windows-x86_64/rk-rescue.exe
	cp -a profiles dist/windows-x86_64/profiles
	cp -f README.md README_EN.md LICENSE THIRD_PARTY_NOTICES.md dist/windows-x86_64/

dist-cli: dist-linux dist-windows

host-android:
	@test -d "$(ANDROID_NDK_BIN)" || (echo "ERROR: Android NDK bin dir not found: $(ANDROID_NDK_BIN)" >&2; exit 1)
	PATH="$(ANDROID_NDK_BIN):$$PATH" cargo build --release --package rk-rescue-jni --target aarch64-linux-android
	PATH="$(ANDROID_NDK_BIN):$$PATH" cargo build --release --package rk-rescue-jni --target x86_64-linux-android
	mkdir -p android/app/src/main/jniLibs/arm64-v8a android/app/src/main/jniLibs/x86_64
	cp -f target/aarch64-linux-android/release/librk_rescue_jni.so android/app/src/main/jniLibs/arm64-v8a/librk_rescue_jni.so
	cp -f target/x86_64-linux-android/release/librk_rescue_jni.so android/app/src/main/jniLibs/x86_64/librk_rescue_jni.so

android-apk: check-profiles host-android
	cd android && $(if $(ANDROID_JAVA_HOME),JAVA_HOME="$(ANDROID_JAVA_HOME)",) ANDROID_HOME="$(ANDROID_SDK)" ./gradlew assembleDebug
	mkdir -p dist/android
	cp -f android/app/build/outputs/apk/debug/app-debug.apk dist/android/youdao-pen-toolbox-debug.apk

android-release: check-profiles host-android
	cd android && $(if $(ANDROID_JAVA_HOME),JAVA_HOME="$(ANDROID_JAVA_HOME)",) ANDROID_HOME="$(ANDROID_SDK)" ./gradlew assembleRelease
	mkdir -p dist/android
	cp -f android/app/build/outputs/apk/release/app-release.apk dist/android/youdao-pen-toolbox-release.apk

web-wasm:
	cargo build --release --target wasm32-unknown-unknown --package pen-web-wasm

web: check-profiles web-wasm
	python3 web/scripts/build_web.py --skip-cargo

web-test: web
	node --test web/tests/web_stack.test.mjs

dist: dist-cli web

dist-all: dist-cli android-release web

package: device-tools dist-all
	./scripts/package_release.sh "$(VERSION)" dist/release

sync-check:
	./scripts/sync_upstream_core.sh --check

test-host:
	cargo test --workspace

test-device:
	cd firmware/device-tools && cargo test --target x86_64-unknown-linux-gnu

test: test-host test-device sync-check
	@if command -v node >/dev/null 2>&1; then \
		$(MAKE) web-test; \
	elif [ "$${CI:-}" = "true" ]; then \
		echo "ERROR: node is required in CI to run web-test" >&2; \
		exit 1; \
	else \
		echo "[SKIP] node not found; skipping web-test"; \
	fi

clean:
	rm -rf target firmware/device-tools/target dist release_assets
