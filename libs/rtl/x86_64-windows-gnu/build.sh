#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Copyright Kadir Aydın
#
# obj/ içeriğini src/ içinden yeniden üretir.
#   ./build.sh                      start objeleri + import kütüphaneleri
#   ./build.sh <compiler-rt dizini> ayrıca libclang_rt.builtins.a
# compiler-rt dizini llvm-project içindeki compiler-rt/ klasörüdür.

set -eu
cd "$(dirname "$0")"
TRIPLE=x86_64-w64-mingw32
mkdir -p obj

for s in qrt cqrt crt dllmain; do
	llvm-mc -triple "$TRIPLE" -filetype=obj "src/$s.s" -o "obj/$s.o"
done

for d in kernel32 msvcrt m; do
	llvm-dlltool -m i386:x86-64 -d "src/$d.def" -l "obj/lib$d.a"
done

[ $# -ge 1 ] || exit 0

B="$1/lib/builtins"
[ -f "$B/CMakeLists.txt" ] || { echo "compiler-rt builtins not found: $B" >&2; exit 1; }

# CMakeLists.txt'teki listeler: GENERIC, TF, BF16, x86 ve 80-bit long double.
# emutls/enable_execute_stack/eprintf/clear_cache/gcc_personality libc gerektirir, alınmaz.
srcs=$(awk '
	/^set\((GENERIC_SOURCES|GENERIC_TF_SOURCES|BF16_SOURCES|x86_80_BIT_SOURCES)$/ { on = 1; next }
	on && /^\)/ { on = 0 }
	on { gsub(/[ \t]/, ""); if ($0 ~ /\.c$/) print }
' "$B/CMakeLists.txt")
srcs="$srcs cpu_model/x86.c i386/fp_mode.c x86_64/floatdidf.c x86_64/floatdisf.c x86_64/floatdixf.c x86_64/chkstk.S"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# int_util.c Windows'ta stdlib.h'yi koşulsuz içerir; freestanding derlemede kullanmaz.
mkdir "$tmp/inc"
: > "$tmp/inc/stdlib.h"
for f in $srcs; do
	o="$tmp/$(echo "$f" | tr / _).o"
	clang --target="$TRIPLE" -O2 -ffreestanding -fno-builtin -fomit-frame-pointer \
		-DCOMPILER_RT_HAS_FLOAT16 -I"$B" -isystem "$tmp/inc" -c "$B/$f" -o "$o"
done
rm -f obj/libclang_rt.builtins.a
llvm-ar rcs obj/libclang_rt.builtins.a "$tmp"/*.o
