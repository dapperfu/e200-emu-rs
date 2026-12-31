"""Lockstep co-simulation: a plant model and the simulator advance in equal steps.

Usage: python lockstep.py HOST PORT INPUT OUTPUT

INPUT is an endpoint this script drives and OUTPUT one that the firmware drives. The plant
is a one-pole filter that follows OUTPUT. INPUT is high while the filter is above one half.
"""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from e200_sil import HIGH, LOW, MS, US, Client  # noqa: E402

STEP = 100 * US


def lockstep(client: Client, sensor: str, actuator: str, duration: int) -> list[tuple[int, float]]:
    """Runs for `duration` picoseconds and returns the plant level after each step."""
    level = 0.0
    log: list[tuple[int, float]] = []
    now = int(client.ready()["time"])
    end = now + duration
    while now < end:
        run = client.run_until(min(now + STEP, end))
        if run.reason != "time_reached":
            raise RuntimeError(f"the run ended early: {run.stop}")
        now = run.time
        # Time stands still here, so the order of these calls is the order of effect.
        target = 1.0 if client.observe(actuator)[0].state == "high" else 0.0
        level += 0.1 * (target - level)
        client.drive(sensor, HIGH if level > 0.5 else LOW)
        log.append((now, level))
    return log


if __name__ == "__main__":
    host, port, sensor_name, actuator_name = sys.argv[1:]
    with Client.tcp(host, int(port)) as sim:
        for time, value in lockstep(sim, sensor_name, actuator_name, 10 * MS):
            print(f"{time / MS:8.3f} ms  {value:.3f}")
