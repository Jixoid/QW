# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Copyright Kadir Aydın


.text
.globl main
.def main; .scl 2; .type 32; .endef
main:
	# Stack'i 16-byte hizala (cdecl)
	subq $8, %rsp

	# Girişi tetikle (cdecl)
	call qw_entry

	# Stack'i geri yükle (cdecl caller cleanup)
	addq $8, %rsp

	# 0 ile Çıkış yap
	xorl %eax, %eax
	ret
