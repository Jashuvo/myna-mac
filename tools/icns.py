#!/usr/bin/env python3
"""Packs PNG files into a macOS .icns. Usage: icns.py out.icns folder (holding 16.png ... 1024.png)"""
import struct, sys
out, d = sys.argv[1:3]
kinds = [(b"icp4", 16), (b"icp5", 32), (b"ic11", 32), (b"ic12", 64), (b"ic07", 128), (b"ic13", 256), (b"ic08", 256), (b"ic14", 512), (b"ic09", 512), (b"ic10", 1024)]
body = b""
for k, n in kinds:
    p = open(f"{d}/{n}.png", "rb").read()
    body += k + struct.pack(">I", len(p) + 8) + p
open(out, "wb").write(b"icns" + struct.pack(">I", len(body) + 8) + body)
