# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Copyright Kadir Aydın


.text
.globl main
.type main, @function
main:
    # Stack'i 16b ye hizala
    subq $8, %rsp

    # Girişi tetkile
    call qw_entry@PLT

    # Stack'i geri yükle
    addq $8, %rsp

    # 0 ile Çıkış yap
    xorl %eax, %eax
    ret
.size main, .-main


.section .note.GNU-stack, "", @progbits
