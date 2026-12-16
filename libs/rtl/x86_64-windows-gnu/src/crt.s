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
	# 32 byte shadow space + 16-byte hizalama (Win64 ABI)
	subq $40, %rsp

	# Girişi tetikle
	call qw_entry

	addq $40, %rsp

	# 0 ile Çıkış yap
	xorl %eax, %eax
	ret
