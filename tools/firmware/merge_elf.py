#!/usr/bin/env python3
# Purpose: Join the ELF of each core into one ELF, which the simulator loads like a flash image.
# Rationale: The MPC5748G examples link one program per core and join them as S-records, which
# hold neither an entry point nor segment permissions.
# Constraints: Only program headers are kept. The entry point is that of the first file.
# Reference: Req: ACC-012, docs/acceptance.html
import struct
import sys

HEADER = ">16sHHIIIIIHHHHHH"
SEGMENT = ">8I"
PT_LOAD = 1


def segments(data):
    head = struct.unpack_from(HEADER, data)
    if head[0][:6] != b"\x7fELF\x01\x02":
        sys.exit("not a 32-bit big-endian ELF")
    for i in range(head[10]):
        s = list(struct.unpack_from(SEGMENT, data, head[5] + i * head[9]))
        if s[0] == PT_LOAD and s[5]:
            yield s, data[s[1] : s[1] + s[4]]


def main():
    if len(sys.argv) < 3:
        sys.exit("usage: merge_elf.py OUTPUT INPUT...")
    files = [open(name, "rb").read() for name in sys.argv[2:]]
    parts = [p for f in files for p in segments(f)]
    head = list(struct.unpack_from(HEADER, files[0]))
    size, entry = struct.calcsize(HEADER), struct.calcsize(SEGMENT)
    # No section headers.
    head[5], head[6], head[10], head[11:14] = size, 0, len(parts), [0, 0, 0]
    table, body = b"", b""
    start = size + entry * len(parts)
    for s, content in parts:
        # The alignment asks for an offset congruent to the address.
        align = max(s[7], 1)
        body += b"\0" * ((s[2] - start - len(body)) % align)
        s[1] = start + len(body)
        table += struct.pack(SEGMENT, *s)
        body += content
    with open(sys.argv[1], "wb") as out:
        out.write(struct.pack(HEADER, *head) + table + body)


if __name__ == "__main__":
    main()
