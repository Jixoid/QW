// SPDX-License-Identifier: MPL-2.0
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Copyright Kadir Aydın


.syntax unified
.text
.globl _start
.type _start, %function
_start:
	// Frame pointer ve Link Register'ı sıfırla (GDB standardı için)
	mov fp, #0
	mov lr, #0

	// Tam hazır olmasa bile girişi tetikle
	bl qw_entry

	// 0 ile çıkış yap (Linux ARM EABI __NR_exit_group = 248, durum = 0)
	mov r0, #0
	mov r7, #248
	svc #0
.size _start, .-_start


.section .note.GNU-stack, "", %progbits
