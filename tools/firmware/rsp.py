"""Purpose: a small GDB remote client, for hosts whose GDB has no PowerPC support.

Reference: Req: ACC-012, docs/debugging.html

usage: rsp.py HOST:PORT [COMMAND...], where a COMMAND is
  break=ADDRESS    set a breakpoint
  continue         run to the next stop
  mem=ADDRESS,LEN  print memory (LEN in bytes)
  regs             print pc, lr and r0 to r31
It reads only, so it also works in strict mode. At the end it detaches.
When the simulator refuses a command, the next one still runs, and the exit status is 1.
"""
import socket
import sys


class Refused(Exception):
    pass


class Target:
    def __init__(self, address):
        host, port = address.rsplit(":", 1)
        self.link = socket.create_connection((host, int(port)), timeout=300)
        self.data = b""

    def byte(self):
        while not self.data:
            self.data = self.link.recv(4096)
            if not self.data:
                raise ConnectionError("the simulator closed the connection")
        first, self.data = self.data[:1], self.data[1:]
        return first

    def ask(self, text):
        body = text.encode()
        self.link.sendall(b"$%s#%02x" % (body, sum(body) & 0xFF))
        while self.byte() != b"$":
            pass
        reply = b""
        while (part := self.byte()) != b"#":
            reply += part
        self.byte(), self.byte()
        self.link.sendall(b"+")
        # "E16" is also a valid hexadecimal number, so an error must not pass as data.
        if len(reply) == 3 and reply[:1] == b"E":
            raise Refused(f"the simulator refuses it with {reply.decode()}")
        return reply.decode()


def execute(target, command):
    name, _, value = command.partition("=")
    if name == "break":
        print(command, target.ask(f"Z1,{int(value, 0):x},2"))
    elif name == "continue":
        print("stopped", target.ask("c"))
    elif name == "mem":
        address, length = (int(n, 0) for n in value.split(","))
        print(f"{address:08x}: {target.ask(f'm{address:x},{length:x}')}")
    elif name == "regs":
        for number, label in [(32, "pc"), (35, "lr"), *((n, f"r{n}") for n in range(32))]:
            print(label, target.ask(f"p{number:x}"), end=" ")
        print()
    else:
        sys.exit(f"unknown command: {command}")


def main():
    target = Target(sys.argv[1])
    target.ask("?")
    status = 0
    for command in sys.argv[2:]:
        try:
            execute(target, command)
        except Refused as reason:
            print(f"{command}: {reason}", file=sys.stderr)
            status = 1
    target.ask("D")
    return status


if __name__ == "__main__":
    sys.exit(main())
