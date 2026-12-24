// SPDX-License-Identifier: MPL-2.0
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Copyright Kadir Aydın


.text
.globl main
.type main, @function
main:
	// Frame pointer ve Return Address'i kaydet (16-byte hizalı)
	stp x29, x30, [sp, #-16]!
	mov x29, sp

	// Girişi tetikle
	bl qw_entry

	// Frame pointer ve Return Address'i geri yükle
	ldp x29, x30, [sp], #16

	// qw_entry'nin verdiği kodla dön
	ret
.size main, .-main


.section .note.GNU-stack, "", @progbits
