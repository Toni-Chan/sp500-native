#!/usr/bin/env python3
"""Recover EDB payload byte-swap layouts from ScanMain.exe by emulation.

ScanMain.exe (Fuji, proprietary; NOT in this repo) contains two per-EC
dispatchers that convert payloads between host (LE) and wire (BE) order:
  0x004035c0  send side  f(ec, data)            -> AL=1 if ec known
  0x00401fd0  recv side  f(ec, &a, &b, &c, data) -> AL=1 if ec known
We run each with Unicorn on a patterned buffer and observe which byte
ranges get reversed. A reversed run of 2 = u16, 4 = u32. Untouched bytes
are byte arrays / strings (or fields not swapped by ScanMain).

Usage:  SP500_SCANMAIN=/path/to/ScanMain.exe python3 tools/payload_layout_emu.py > layouts.txt
Needs:  pip install pefile unicorn
"""
import os, sys
import pefile
from unicorn import Uc, UC_ARCH_X86, UC_MODE_32
from unicorn.x86_const import UC_X86_REG_ESP, UC_X86_REG_EAX

PE = os.environ.get("SP500_SCANMAIN")
if not PE:
    sys.exit("set SP500_SCANMAIN to the path of ScanMain.exe (md5 noted in docs/PROTOCOL.md)")
p = pefile.PE(PE); base = p.OPTIONAL_HEADER.ImageBase
mu = Uc(UC_ARCH_X86, UC_MODE_32)
mu.mem_map(base, (p.OPTIONAL_HEADER.SizeOfImage + 0xfff) & ~0xfff)
for s in p.sections:
    mu.mem_write(base + s.VirtualAddress, s.get_data())
STK, BUF, RET = 0x10000000, 0x20000000, 0x30000000
mu.mem_map(STK, 0x100000); mu.mem_map(BUF, 0x10000); mu.mem_map(RET, 0x1000)
SCR = BUF + 0x8000
PATS = [bytes((i * 7 + 3) & 0xff for i in range(0x400)), bytes((i * 13 + 5) & 0xff for i in range(0x400))]

def call(fn, args):
    sp = STK + 0x80000
    mu.mem_write(sp, b"".join(a.to_bytes(4, "little") for a in [RET] + args))
    mu.reg_write(UC_X86_REG_ESP, sp)
    mu.emu_start(fn, RET, count=200000)
    return mu.reg_read(UC_X86_REG_EAX) & 0xff

def layout(pt, out):
    res, i = [], 0
    while i < len(pt):
        if out[i] == pt[i]:
            i += 1; continue
        for k in (2, 4, 8):
            if out[i:i + k] == pt[i:i + k][::-1]:
                res.append((i, k)); i += k; break
        else:
            res.append((i, 0)); i += 1
    return res

def scan(side):
    for ec in range(0x1000, 0xc000):
        lays, ok = [], True
        for pt in PATS:
            mu.mem_write(BUF, pt); mu.mem_write(SCR, b"\0" * 16)
            try:
                if side == "send":
                    al = call(0x4035c0, [ec, BUF])
                else:
                    al = call(0x401fd0, [ec, SCR, SCR + 4, SCR + 8, BUF])
            except Exception:
                ok = False; break
            if al != 1:
                ok = False; break
            lays.append(layout(pt, bytes(mu.mem_read(BUF, len(pt)))))
        if ok:
            flag = "" if lays[0] == lays[1] else " INCONSISTENT"
            print(side, hex(ec), " ".join(f"{a:x}:{b}" for a, b in lays[0]) + flag)

if __name__ == "__main__":
    scan("send"); scan("recv")
