#!/usr/bin/env python
# -*- coding: utf-8 -*-
import os

# ---- banner ----
def banner():
    pass


# lead
@dec
# between
def deco(): return 1  # trails

X = 1  # x
"""doc of X"""

    # indented
# not
def after():
    # first in body
    return 1
    # last in body


class K:
    # f
    f = 1  # trailing f
    # lighthouse:disable-next-line design/x -- why
    def m(self): return 1  # both

# lead y
y, z = 1, 2


class Joined:
    # one
    # two
    def m(self):
        pass


# runs at import
banner()
