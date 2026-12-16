# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Copyright Kadir Aydın

.text
.globl DllMainCRTStartup
.def DllMainCRTStartup; .scl 2; .type 32; .endef
DllMainCRTStartup:
	# BOOL DllMainCRTStartup(HINSTANCE, DWORD reason, LPVOID): her zaman TRUE
	movl $1, %eax
	ret
