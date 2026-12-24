// SPDX-License-Identifier: MPL-2.0
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Copyright Kadir Aydın


.syntax unified
.text
.globl main
.type main, %function
main:
	// Frame pointer ve Link Register'ı kaydet (8-byte hizalı)
	push {fp, lr}
	mov fp, sp

	// Girişi tetikle
	bl qw_entry

	// qw_entry'nin verdiği kodla dön

	// Frame pointer'ı geri yükle ve dön
	pop {fp, pc}
.size main, .-main


.section .note.GNU-stack, "", %progbits
