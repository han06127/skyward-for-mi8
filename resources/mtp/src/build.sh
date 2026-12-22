#!/bin/bash
set -e
cd "$(dirname "$0")"
NDK=${ANDROID_NDK_HOME:-/root/ndk/android-ndk-r29}
CXX="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android30-clang++"
"$CXX" -std=c++17 -D__ndk1=__1 -nostdlib++ -O2 -fPIE -pie \
  -o twrp_mtp_integrated twrp_mtp_integrated.cpp \
  -L.. -Wl,-rpath,/skyward/mtp -Wl,-rpath-link,.. \
  -Wl,--allow-shlib-undefined -ltwrpmtp-ffs -lc++
python3 patch_interp.py twrp_mtp_integrated twrp_mtp_integrated.patched /skyward/mtp/linker64
cp twrp_mtp_integrated.patched ../twrp_mtp_server
