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
	xorl %ebp, %ebp

	# Stack'i 16-byte hizala
	andl $-16, %esp

	# qw_entry çağrısı öncesi yığını 16b hizala
	subl $12, %esp

	# Tam hazır olmasa bile girişi tetikle
	call qw_entry

	# qw_entry'nin verdiği kodla çık
	movl %eax, %ebx
	movl $252, %eax
	int $0x80
.size _start, .-_start


.section .note.GNU-stack, "", @progbits
