# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Copyright Kadir Aydın

.text
.globl _start
.def _start; .scl 2; .type 32; .endef
.globl mainCRTStartup
.def mainCRTStartup; .scl 2; .type 32; .endef
_start:
mainCRTStartup:
	# Frame pointer'ı sıfırla (GDB standardı için)
	xorq %rbp, %rbp

	# 32 byte shadow space + 16-byte hizalama (Win64 ABI)
	subq $40, %rsp

	# Tam hazır olmasa bile girişi tetikle
	call qw_entry

	# 0 ile çıkış yap (kernel32.dll ExitProcess(0))
	xorl %ecx, %ecx
	call ExitProcess

	# Güvenlik mekanizması
	addq $40, %rsp
	ret
