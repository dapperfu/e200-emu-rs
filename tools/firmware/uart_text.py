"""Purpose: check the text that firmware sends on a UART pin, from a VCD file of the simulator.

Reference: Req: ACC-007, ACC-008, docs/acceptance.md

usage: uart_text.py FILE.vcd SIGNAL BAUD [EXPECTED...]
Prints the received lines. Each EXPECTED is a regular expression for whole lines, and they must
match different lines in this order. Exit status: 0 all found, 1 not all found or a framing error.

A frame is 8N1. As a receiver does, a falling edge starts it and the level is read in the middle
of each bit, so a wrong bit rate garbles the text.
"""
import re
import sys


def changes(path, signal):
    """Yield (time in seconds, level) of one signal."""
    code, scale, now = None, None, 0
    units = {"s": 1.0, "ms": 1e-3, "us": 1e-6, "ns": 1e-9, "ps": 1e-12}
    with open(path, encoding="utf-8") as file:
        header = ""
        for line in file:
            header += line
            if "$enddefinitions" in line:
                break
        amount, unit = re.search(r"\$timescale\s+(\d+)\s*(\w+)", header).groups()
        scale = int(amount) * units[unit]
        for match in re.finditer(r"\$var\s+\w+\s+1\s+(\S+)\s+(\S+)", header):
            if match.group(2) == signal:
                code = match.group(1)
        if code is None:
            sys.exit(f"no signal {signal} in {path}")
        for line in file:
            line = line.strip()
            if line.startswith("#"):
                now = int(line[1:])
            elif line[1:] == code and line[0] in "01xz":
                yield now * scale, line[0]
    yield now * scale, "end"


def receive(edges, baud):
    """Return the bytes and the number of framing errors."""
    bit, data, errors, end = 1 / baud, bytearray(), 0, -1.0
    last = edges.pop()[0]
    for i, (start, level) in enumerate(edges):
        if level != "0" or start < end or i == 0 or edges[i - 1][1] != "1":
            continue
        if start + 9.5 * bit > last:
            break  # The recording ends inside this frame.
        value, j = 0, i
        for n in range(1, 10):
            middle = start + (n + 0.5) * bit
            while j + 1 < len(edges) and edges[j + 1][0] <= middle:
                j += 1
            high = edges[j][1] == "1"
            if n < 9:
                value |= high << (n - 1)
            elif not high:
                errors += 1
        data.append(value)
        end = start + 9.5 * bit
    return bytes(data), errors


def main():
    path, signal, baud, *expected = sys.argv[1:]
    data, errors = receive(list(changes(path, signal)), float(baud))
    lines = data.decode("ascii", "backslashreplace").split("\r\n")
    print("\n".join(lines))
    rest = iter(lines)
    missing = [e for e in expected if not any(re.fullmatch(e, line) for line in rest)]
    if missing or errors:
        sys.exit(f"not found in this order: {missing}, framing errors: {errors}")


if __name__ == "__main__":
    main()
