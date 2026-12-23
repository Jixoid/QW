#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Copyright Kadir Aydın
#
# Builds <triple>/obj/libclang_rt.builtins.a, the functions LLVM calls for what the processor
# cannot do itself (128-bit division, `f128` arithmetic), for the Linux targets.
#   ./build-builtins.sh <compiler-rt directory of llvm-project> [triple...]

set -eu
cd "$(dirname "$0")"

B="$1/lib/builtins"
shift
[ -f "$B/CMakeLists.txt" ] || { echo "compiler-rt builtins not found: $B" >&2; exit 1; }
[ $# -gt 0 ] || set -- x86_64-linux-gnu i686-linux-gnu aarch64-linux-gnu aarch64-linux-android arm-linux-gnu

list() {
	awk -v names="$1" '
		$0 ~ "^set\\((" names ")$" { on = 1; next }
		on && /^\)/ { on = 0 }
		on { gsub(/[ \t]/, ""); if ($0 ~ /\.c$/) print }
	' "$B/CMakeLists.txt" | grep -vE '^(apple_versioning|os_version_check|trampoline_setup)\.c$'
}

for triple in "$@"; do
	clang_triple=$triple
	case $triple in
		x86_64-*) names='GENERIC_SOURCES|GENERIC_TF_SOURCES|x86_80_BIT_SOURCES'; extra= ;;
		i686-*) names='GENERIC_SOURCES|x86_80_BIT_SOURCES'; extra= ;;
		aarch64-*) names='GENERIC_SOURCES|GENERIC_TF_SOURCES'; extra= ;;
		arm-*)
			names='GENERIC_SOURCES'
			clang_triple=armv7-linux-gnueabihf
			extra='arm/aeabi_ldivmod.S arm/aeabi_uldivmod.S arm/aeabi_idivmod.S arm/aeabi_uidivmod.S'
			;;
	esac
	tmp=$(mktemp -d)
	for f in $(list "$names") $extra; do
		echo "$f"
	done | xargs -P "$(nproc)" -I{} sh -c '
		clang --target="$1" -O2 -fPIC -ffreestanding -fno-builtin -fomit-frame-pointer -nostdlibinc \
			-fvisibility=hidden -DVISIBILITY_HIDDEN -I"$2" -c "$2/$4" -o "$3/$(echo "$4" | tr / _).o"
	' _ "$clang_triple" "$B" "$tmp" {}
	rm -f "$triple/obj/libclang_rt.builtins.a"
	llvm-ar rcsD "$triple/obj/libclang_rt.builtins.a" "$tmp"/*.o
	rm -rf "$tmp"
done
