# Python client

`e200_sil.py` is a client for the [SIL protocol](https://dapperfu.github.io/e200-emu-rs/protocol.html). It is one file, uses only the standard library and needs Python 3.10 or later. Copy it or add this folder to `PYTHONPATH`.

```python
from e200_sil import HIGH, MS, Client

with Client.tcp("127.0.0.1", 5744) as sim:
    sim.capture("dut.PA4")
    sim.drive("dut.PB0", HIGH, at=1 * MS)
    run = sim.run_until(10 * MS)
    assert run.reason == "time_reached", run.stop
    for edge in sim.edges():
        print(edge.time, edge.endpoint, edge.state)
```

Times are integers in picoseconds. An error reply raises `SilError` with a `code`.

`examples/lockstep.py` runs a small plant model against the simulator in steps of 100 µs.

## pytest

```python
import pytest
from e200_sil import Client

@pytest.fixture
def sim():
    with Client.tcp("127.0.0.1", 5744, timeout=60) as client:
        client.reset()
        yield client
```

The server keeps its simulation between connections, and `reset()` does not set the time back to zero. To start every test from the same state, take a `snapshot()` once and `restore()` it. The timeout has to be longer than the longest run.

## Tests

```
cargo build -p sim-native --example sil_fake
cd clients/python && python3 -m unittest discover -s tests
```

## Simulink

**This section is untested.** No MATLAB was available. It follows from the documented Python interface of MATLAB.

MATLAB can call the client through its `py.` interface. Add the folder to the Python path once:

```matlab
insert(py.sys.path, int32(0), '/path/to/clients/python');
sim = py.e200_sil.Client.tcp('127.0.0.1', int32(5744));
```

In a Simulink model, keep the client in a MATLAB System block that runs with interpreted execution and has a fixed sample time. In each step it sets the inputs, runs the simulator to the time of the block and reads the outputs:

```matlab
function y = stepImpl(obj, u)
    levels = {py.e200_sil.LOW, py.e200_sil.HIGH};
    obj.sim.drive('dut.PB0', levels{1 + (u > 0.5)});
    obj.sim.run_for(obj.period);
    seen = obj.sim.observe('dut.PA4');
    y = double(string(seen{1}.state) == "high");
end
```

Create `obj.period` as a Python integer, for example `py.int(int64(100000000))` for 100 µs. A MATLAB double is exact only up to 2^53, so use `run_for` with a constant period and do not compute absolute picosecond times in doubles. The outputs are one sample period behind the inputs, which avoids an algebraic loop.
