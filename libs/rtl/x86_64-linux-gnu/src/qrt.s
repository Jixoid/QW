# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Copyright Kadir Aydın


.text
.globl _start
.type _start, @function
_start:
	# Frame pointer'ı sıfırla (GDB standardı için)
	xorq %rbp, %rbp

	# Stack'i x86_64 ABI standardına göre 16-byte hizala
	andq $~15, %rsp

	# Tam hazır olmasa bile girişi tetikle
	call qw_entry@PLT

	# qw_entry'nin verdiği kodla çık
	movl %eax, %edi
	movq $231, %rax
    syscall
.size _start, .-_start


.section .note.GNU-stack, "", @progbits
