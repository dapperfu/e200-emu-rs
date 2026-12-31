"""Tests of the client against the `sil_fake` example server.

Run with `python -m unittest` in clients/python, or with pytest. Build the server first:
`cargo build -p sim-native --example sil_fake`. E200_SIL_SERVER can name another binary.

Reference: Req: API-006, COMM-002, plans/20261230_215228_e200-sim-parallel-build.md
"""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve()
sys.path[:0] = [str(HERE.parents[1]), str(HERE.parents[1] / "examples")]

from e200_sil import HIGH, LOW, MS, PULL_DOWN, PULL_UP, RELEASED, CanFrame, Client, SilError, analog  # noqa: E402
from lockstep import lockstep  # noqa: E402

SERVER = Path(
    os.environ.get("E200_SIL_SERVER", HERE.parents[3] / "target/debug/examples/sil_fake")
)
BIG = 2**53 + 1


@unittest.skipUnless(SERVER.exists(), f"not run: {SERVER} does not exist")
class ClientTest(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.path = str(Path(self.dir.name) / "sil")
        self.server = subprocess.Popen(
            [SERVER, "--tcp", "127.0.0.1:0", "--unix", self.path],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        self.addCleanup(self.end)
        assert self.server.stdout is not None
        self.port = int(self.server.stdout.readline().rsplit(":", 1)[1])
        self.server.stdout.readline()
        self.client = Client.tcp("127.0.0.1", self.port, timeout=20)
        self.addCleanup(self.client.close)
        self.client.load_image("dut", 0x1000, [(0x1000, b"\x00\x01")])

    def end(self) -> None:
        self.server.communicate(timeout=20)

    def test_times_are_exact(self) -> None:
        c = self.client
        c.capture("dut.PA0")
        c.wave({"dut.PA0": [(BIG, HIGH), (BIG + 1, LOW)]})
        run = c.run_until(BIG + 2)
        self.assertEqual((run.time, run.reason, run.state), (BIG + 2, "time_reached", "paused"))
        edges = list(c.edges())
        self.assertEqual([(e.time, e.state) for e in edges], [(BIG, "high"), (BIG + 1, "low")])
        self.assertEqual(list(c.edges()), [])
        self.assertEqual(c.lost_edges, 0)

    def test_signals(self) -> None:
        c = self.client
        self.assertEqual(c.observe("dut.PA0")[0].state, "high_z")
        c.drive("dut.PA0", analog(-BIG))
        self.assertEqual(c.observe("dut.PA0")[0].microvolts, -BIG)
        c.drive("dut.PA0", RELEASED)
        c.drive("dut.PA0", HIGH, at=MS)
        c.release("dut.PA0", at=2 * MS)
        c.run_for(MS)
        self.assertEqual(c.observe("dut.PA0", "dut.PA1")[0].state, "high")
        c.run_for(MS)
        self.assertEqual(c.observe("dut.PA0")[0].state, "high_z")
        c.drive("dut.PA0", {"state": "low", "strength": "weak"}, source="pad")
        c.drive("dut.PA0", PULL_UP, source="board")
        self.assertEqual(c.observe("dut.PA0")[0].state, "high")
        c.drive("dut.PA0", PULL_DOWN, source="other")
        self.assertTrue(c.observe("dut.PA0")[0].contention)
        c.drive("dut.PA0", HIGH)
        self.assertEqual(c.observe("dut.PA0")[0].state, "high")
        c.connect("wire", ["dut.PA0", "dut.PA1"])
        c.disconnect("dut.PA0")
        c.fault("f", {"kind": "stuck_high", "endpoint": "dut.PA0"})
        c.fault("f", {"kind": "clear"})

    def test_faulty_memory_cell(self) -> None:
        c = self.client
        c.fault_memory_cell("dut", 0x40000004, at=MS)
        self.assertNotIn("memory_cell_faults", c.ready())
        c.run_for(2 * MS)
        want = {"time": str(MS), "device": "dut", "address": 0x40000004, "wrong_bits": 1}
        self.assertEqual(c.ready()["memory_cell_faults"], [want])
        with self.assertRaises(SilError):
            c.fault_memory_cell("dut", 0x40000004, 3)

    def test_core_fault_is_refused_by_the_server(self) -> None:
        with self.assertRaises(SilError):
            self.client.fault_core("f", "dut", "main", "r99", 1)

    def test_steps_and_snapshots(self) -> None:
        c = self.client
        self.assertEqual(c.step("dut", count=5).retired, {("dut", 0): 5})
        saved = c.snapshot()
        self.assertEqual(c.step("dut").retired, {("dut", 0): 6})
        c.restore(saved)
        self.assertEqual(c.ready()["instructions"][0]["retired"], "5")
        c.reset()
        self.assertEqual(c.ready()["state"], "ready")

    def test_can(self) -> None:
        c = self.client
        c.can_send("dut.CAN0", 0x123, b"\x01\xff", at=MS)
        c.can_send("dut.CAN0", 0x18FF0001, bytes(12), at=MS + 1, extended=True, fd=True, esi=True)
        c.run_for(2 * MS)
        frames, cursor = c.can_receive("dut.CAN0")
        self.assertEqual(frames[0], CanFrame(MS, 0x123, b"\x01\xff", "external"))
        self.assertEqual((frames[1].extended, frames[1].fd, cursor), (True, True, 2))
        self.assertEqual((frames[1].brs, frames[1].esi), (False, True))
        with self.assertRaises(SilError):
            c.can_send("dut.CAN0", 1, b"", brs=True)
        self.assertEqual(c.can_receive("dut.CAN0", cursor), ([], 2))

    def test_errors(self) -> None:
        c = self.client
        with self.assertRaises(SilError) as caught:
            c.observe("dut.PZ9")
        self.assertEqual(caught.exception.code, "unknown_name")
        with self.assertRaises(SilError) as caught:
            c.load_file("dut", b"\x7fELF")
        self.assertEqual(caught.exception.code, "unavailable")
        with self.assertRaises(SilError) as caught:
            Client.tcp("127.0.0.1", self.port, timeout=20)
        self.assertEqual(caught.exception.code, "busy")
        # The connection still works.
        c.ready()

    def test_pause(self) -> None:
        c = self.client
        run = c.send("RUN_UNTIL", until=str(2**64 - 1))
        pause = c.send("PAUSE")
        self.assertEqual(c.receive(run)["stop"]["reason"], "pause_requested")
        self.assertTrue(c.receive(pause)["interrupted"])

    def test_configure(self) -> None:
        c = self.client
        c.run_for(5)
        device = {"name": "ecu", "device": "MPC5744P", "revision": "2"}
        c.configure({"devices": [device], "fidelity": "functional", "strict": True})
        self.assertEqual(c.describe()["cores"][0]["device"], "ecu")
        self.assertEqual(c.ready()["state"], "unconfigured")

    def test_unix_socket_and_reconnect(self) -> None:
        self.client.run_for(7)
        self.client.close()
        with Client.unix(self.path, timeout=20) as c:
            self.assertEqual(c.server["previous"]["time"], "7")
            self.assertEqual(c.ready()["time"], "7")

    def test_lockstep_repeats(self) -> None:
        c = self.client
        start = c.snapshot()
        logs = []
        for _ in range(2):
            c.restore(start)
            c.wave({"dut.PA0": [(MS, HIGH), (3 * MS, LOW)]}, source="firmware")
            logs.append(lockstep(c, "dut.PA1", "dut.PA0", 4 * MS))
        self.assertEqual(logs[0], logs[1])
        self.assertEqual(len(logs[0]), 40)
        self.assertGreater(max(level for _, level in logs[0]), 0.5)


if __name__ == "__main__":
    unittest.main()
