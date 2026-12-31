"""Purpose: close the loop of firmware/acceptance/pwm-adc-loop with a plant, over the SIL protocol.

Reference: Req: ACC-010, BOARD-010, docs/acceptance.html

usage: pwm_adc_loop.py E200_SIM ELF
Exit status: 0 all checks passed, 1 not all of them. The output does not depend on the host.

A scenario file has only stimuli that are fixed before the run, so the plant is here. It is a
one-pole filter: PWM pin -> gain -> 2 ms -> ADC pin. The simulator advances in steps of 1 us. After
each step the plant follows the edges that the PWM pin had, and its new voltage goes to the ADC pin.
The plant does not know when the firmware samples.

Expected values, before any look at the simulator. "RM" is the MPC5744P RM Rev. 6.
- Sampling point: trigger 400 counts of 62.5 ns after the PWM edge (T0CR), then 2 clocks of trigger
  processing and 20 of sampling (RM 36.5.11): 422 counts, 26.375 us.
- on = 800 + 2048 - code, 80 to 1520 counts (main.c), code = V * 4096 / 3.3 V rounded down. A result
  acts in the next cycle (RM 40.4.3.1).
- `Model` computes with these three rules and the exact solution of the filter which on time every
  cycle must have. The plant above holds its voltage for 1 us and moves at most 2 codes in that time,
  and rounding adds one, so 3 counts of difference pass.
- `balance` solves the steady state directly: the on time whose periodic waveform gives the code that
  asks for this on time. A cycle can round either way, so the mean over 20 cycles may differ by 2.
- With gain 0.6 a constant duty would let the code fall to about 0.6 * 2048 = 1229. The loop gain is
  0.6 * 4096 / 1600 = 1.54, so the error must be 1 / (1 + 1.54) of that: a code of about 1725.
"""

from __future__ import annotations

import math
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "clients/python"))

from e200_sil import US, Client, analog  # noqa: E402

PWM, SENSE, TRIGGER = "dut.PA11", "dut.PB7", "dut.PC14"
COUNT = 62_500  # ps
PERIOD, SAMPLE = 1600, 422  # counts
SUPPLY, TAU = 3.3, 2000 * US
STEP = 1 * US
CYCLES, DISTURBED, GAIN_BEFORE, GAIN_AFTER = 240, 120, 1.0, 0.6
FIRST_EDGE_LIMIT = 100_000 * US


def code_of(volts: float) -> int:
    return min(4095, math.floor(volts * 4096 / SUPPLY))


def on_time(code: int) -> int:
    return max(80, min(1520, 800 + 2048 - code))


class Filter:
    """The exact response of the plant to a level that holds for a time."""

    def __init__(self) -> None:
        self.volts, self.gain = 0.0, GAIN_BEFORE

    def hold(self, high: bool, duration: float) -> None:
        target = self.gain * SUPPLY if high else 0.0
        self.volts = target + (self.volts - target) * math.exp(-duration / TAU)


def model() -> list[int]:
    """The on time of every cycle from the rules above."""
    plant, on, out = Filter(), 800, []
    for cycle in range(CYCLES):
        plant.gain = GAIN_BEFORE if cycle < DISTURBED else GAIN_AFTER
        out.append(on)
        before = min(on, SAMPLE)
        plant.hold(True, before * COUNT)
        plant.hold(False, (SAMPLE - before) * COUNT)
        code = code_of(plant.volts)
        rest = max(on - SAMPLE, 0)
        plant.hold(True, rest * COUNT)
        plant.hold(False, (PERIOD - SAMPLE - rest) * COUNT)
        on = on_time(code)
    return out


def balance(gain: float) -> float:
    """The steady on time in counts, not rounded. It is above SAMPLE for both gains."""

    def code(on: float) -> float:
        decay = lambda counts: math.exp(-counts * COUNT / TAU)  # noqa: E731
        low = 1 - (1 - decay(PERIOD - on)) / (1 - decay(PERIOD)) * decay(SAMPLE)
        return gain * low * 4096

    lower, upper = float(SAMPLE), 1520.0
    for _ in range(60):
        on = (lower + upper) / 2
        lower, upper = (on, upper) if 2848 - code(on) > on else (lower, on)
    return lower


class Bench:
    """A server of its own, and the on time of every PWM cycle since the start."""

    def __init__(self, simulator: str, elf: str, folder: str) -> None:
        path = str(Path(folder) / "sil")
        options = ["--board", "DEVKIT-MPC5744P", "--timing", "instruction-timed"]
        self.server = subprocess.Popen(
            [simulator, "serve", elf, *options, "--unix", path, "--once"],
            stdout=subprocess.DEVNULL,
        )
        while not Path(path).exists():
            if self.server.poll() is not None:
                raise RuntimeError("the server did not start")
            time.sleep(0.01)
        self.sim = Client.unix(path, timeout=60)
        self.sim.capture(PWM, TRIGGER)
        self.now = 0
        self.rises: list[int] = []
        self.on: list[int] = []
        self.triggers: list[int] = []

    def close(self) -> None:
        self.sim.close()
        self.server.wait(timeout=10)

    def volts(self, volts: float, at: int | None = None) -> None:
        self.sim.drive(SENSE, analog(round(volts * 1e6)), at=at)

    def run_until(self, until: int) -> list[tuple[int, bool]]:
        """Advances and returns the edges of the PWM pin on the way."""
        run = self.sim.run_until(until)
        if run.reason != "time_reached":
            raise RuntimeError(f"the run ended early: {run.stop}")
        self.now = until
        edges = []
        for edge in self.sim.edges():
            if edge.endpoint == TRIGGER:
                self.triggers.append(edge.time)
            elif edge.state == "high":
                self.rises.append(edge.time)
                edges.append((edge.time, True))
            elif edge.state == "low":
                if self.rises:
                    self.on.append(edge.time - self.rises[-1])
                edges.append((edge.time, False))
        return edges

    def start(self) -> None:
        """Runs in steps to the first pulse, whenever the firmware makes it."""
        while not self.rises:
            if self.now > FIRST_EDGE_LIMIT:
                raise RuntimeError("the PWM did not start")
            self.run_until(self.now + STEP)


def closed_loop(bench: Bench) -> list[int]:
    plant, high, since, disturbed = Filter(), False, 0, None
    bench.volts(0)
    while len(bench.on) < CYCLES:
        if bench.now > FIRST_EDGE_LIMIT:
            raise RuntimeError("the PWM did not start or stopped")
        edges = bench.run_until(bench.now + STEP)
        if disturbed is None and bench.rises:
            disturbed = bench.rises[0] + DISTURBED * PERIOD * COUNT
        changes: list[tuple[int, bool | None]] = [*edges, (bench.now, None)]
        if disturbed is not None and since < disturbed <= bench.now:
            changes = sorted([*changes, (disturbed, None)], key=lambda change: change[0])
        for at, level in changes:
            plant.hold(high, at - since)
            since, high = at, high if level is None else level
            if at == disturbed:
                plant.gain = GAIN_AFTER
        bench.volts(plant.volts)
    return [on // COUNT for on in bench.on[:CYCLES]]


def sampled(bench: Bench, offset: int) -> int:
    """The on time that follows when the input steps from 1.65 V to 2.0 V, `offset` counts after a
    trigger of the ADC. 800 is the answer to the old voltage and 366 to the new one."""
    bench.volts(1.65)
    bench.run_until(bench.now + 500 * US)
    trigger = bench.triggers[-1] + 2 * PERIOD * COUNT
    bench.volts(2.0, at=trigger + offset * COUNT)
    bench.run_until(trigger + 2 * PERIOD * COUNT)
    following = next(i for i, rise in enumerate(bench.rises) if rise > trigger)
    return bench.on[following] // COUNT


def main() -> int:
    simulator, elf = sys.argv[1:]
    failed = 0

    def check(name: str, good: bool, seen: str) -> None:
        nonlocal failed
        failed += not good
        print(f"{'pass' if good else 'FAIL'}  {name}: {seen}")

    with tempfile.TemporaryDirectory() as folder:
        bench = Bench(simulator, elf, folder)
        bench.volts(1.65)
        bench.start()
        before, after = sampled(bench, 20), sampled(bench, 24)
        bench.close()
    check("a step 20 counts after the trigger is sampled", before == 366, f"{before} counts")
    check("a step 24 counts after the trigger is not", after == 800, f"{after} counts")

    with tempfile.TemporaryDirectory() as folder:
        bench = Bench(simulator, elf, folder)
        seen = closed_loop(bench)
        periods = {b - a for a, b in zip(bench.rises, bench.rises[1:])}
        bench.close()
    check("every period is 100 us", periods == {PERIOD * COUNT}, f"{sorted(periods)} ps")
    wanted = model()
    worst = max(range(CYCLES), key=lambda i: abs(seen[i] - wanted[i]))
    difference = seen[worst] - wanted[worst]
    text = f"largest difference {difference:+} counts in cycle {worst}"
    check(f"the on time of all {CYCLES} cycles follows the model", abs(difference) <= 3, text)
    for gain, end in ((GAIN_BEFORE, DISTURBED), (GAIN_AFTER, CYCLES)):
        mean, want = sum(seen[end - 20 : end]) / 20, balance(gain)
        code = 2848 - mean
        text = f"{mean:.1f} counts, code {code:.0f}, expected {want:.1f} and {2848 - want:.0f}"
        check(f"steady state with gain {gain}", abs(mean - want) <= 2, text)
    print("on times:", *seen)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
