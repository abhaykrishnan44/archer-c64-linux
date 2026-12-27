#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Run the virtual-router tests of src/boot on a finished image file.
usage (container): chain_image.py FILE.bin"""
import sys
sys.path[:0]=['/w/src/boot/tests/emu','/w/src/boot/tools']
import test_chain as t
data=open(sys.argv[1],'rb').read()
t.fixture=lambda *a,**k: data
for f in (t.t_install_and_boot,t.t_way_back):
    print('PASS',f.__doc__,'\n    ',f(),flush=True)
