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

	# Girişi tetikle
	call qw_entry

	# msvcrt exit ile, qw_entry'nin verdiği kodla çık
	movl %eax, %ecx
	call exit

	# Güvenlik mekanizması
	addq $40, %rsp
	ret


.globl main_stub
.def main_stub; .scl 2; .type 32; .endef
main_stub:
	# 32 byte shadow space + 16-byte hizalama (Win64 ABI)
	subq $40, %rsp

	# Girişi tetikle
	call qw_entry

	addq $40, %rsp

	# qw_entry'nin verdiği kodla dön
	ret
