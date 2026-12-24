.PHONY: all device-tools rescue-image firmware host-linux host-android android-apk android-release dist clean test

ANDROID_SDK ?= $(or $(ANDROID_HOME),$(ANDROID_SDK_ROOT),$(HOME)/Android/Sdk)
ANDROID_NDK ?= $(or $(ANDROID_NDK_HOME),$(ANDROID_NDK_LATEST_HOME),$(lastword $(sort $(wildcard $(ANDROID_SDK)/ndk/*))))
ANDROID_NDK_BIN ?= $(ANDROID_NDK)/toolchains/llvm/prebuilt/linux-x86_64/bin
ANDROID_JAVA_HOME ?= $(or $(JAVA_HOME),$(if $(wildcard /opt/android-studio/jbr),/opt/android-studio/jbr,))

all: dist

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

host-android:
	@test -d "$(ANDROID_NDK_BIN)" || (echo "ERROR: Android NDK bin dir not found: $(ANDROID_NDK_BIN)" >&2; exit 1)
	PATH="$(ANDROID_NDK_BIN):$$PATH" cargo build --release --package rk-rescue-jni --target aarch64-linux-android
	PATH="$(ANDROID_NDK_BIN):$$PATH" cargo build --release --package rk-rescue-jni --target x86_64-linux-android
	mkdir -p android/app/src/main/jniLibs/arm64-v8a android/app/src/main/jniLibs/x86_64
	cp -f target/aarch64-linux-android/release/librk_rescue_jni.so android/app/src/main/jniLibs/arm64-v8a/librk_rescue_jni.so
	cp -f target/x86_64-linux-android/release/librk_rescue_jni.so android/app/src/main/jniLibs/x86_64/librk_rescue_jni.so

android-apk: rescue-image host-android
	cd android && $(if $(ANDROID_JAVA_HOME),JAVA_HOME="$(ANDROID_JAVA_HOME)",) ANDROID_HOME="$(ANDROID_SDK)" ./gradlew assembleDebug
	mkdir -p dist/android
	cp -f android/app/build/outputs/apk/debug/app-debug.apk dist/android/youdao-pen-toolbox-debug.apk

android-release: rescue-image host-android
	cd android && $(if $(ANDROID_JAVA_HOME),JAVA_HOME="$(ANDROID_JAVA_HOME)",) ANDROID_HOME="$(ANDROID_SDK)" ./gradlew assembleRelease
	mkdir -p dist/android
	cp -f android/app/build/outputs/apk/release/app-release.apk dist/android/youdao-pen-toolbox-release.apk

dist: rescue-image host-linux android-release
	mkdir -p dist/linux-x86_64
	cp -f target/release/rk-rescue dist/linux-x86_64/rk-rescue
	ln -sf rk-rescue dist/linux-x86_64/pen-toolbox
	rm -rf dist/linux-x86_64/profiles
	cp -a profiles dist/linux-x86_64/profiles

test:
	cargo test --workspace
	cd firmware/device-tools && cargo test --target x86_64-unknown-linux-gnu

clean:
	rm -rf target firmware/device-tools/target dist
