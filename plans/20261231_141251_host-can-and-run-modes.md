# Host CAN for every bus, and three run modes

Prompt: As one 'top level' SIL function, the CAN busses of each chip shall be connected to SocketCAN (vcan#, can#) on Linux or using the tooling developed in vcan-gui on windows.

Prompt: There should be 3 run modes, wall clock, as fast as possible, and steps, like qemu. So the project can be stepped through with a debugger.

## What exists

- Each FlexCAN of each device already has its own simulated network, also those that no board connector carries.
- `--can NETWORK=IFACE` joins one network to one SocketCAN interface. Nothing joins all of them, and Windows has no adapter.
- vcan-gui has a broker, `vcand`, on 127.0.0.1:29536. A client sends one line of JSON, then exchanges binary frames.
- A run is as fast as the computer allows. CAN bridges stand still while a debugger is connected.

## Design

- `--can-host NETWORK=IFACE,...` for `run` and `serve`. It names an interface for every CAN network of every device. A network without one is an error. `--can` still joins single networks.
- Linux uses SocketCAN. Windows uses the broker. `--can-broker ADDR` uses a broker on any system, at a loopback address.
- The broker client is in `sim-native` and needs only the standard library and `serde_json`. The crates of vcan-gui would bring in tokio and a newer compiler, and their receive call can wait half a second on Windows.
- All interfaces are checked before the run. The error names each problem with the command that solves it.
- `--pace wall|fast|step`:
  - `wall`: virtual time never gets ahead of the clock on the wall. Default with host CAN.
  - `fast`: no waiting. Default otherwise.
  - `step`: like `qemu -S -s`. The run waits for a debugger before the first instruction, and time moves only when the debugger steps or continues. A continue keeps to the wall clock.
- Waiting happens between slices only, so it cannot change what the guest computes.

## TODO

- [x] Save this plan
- [x] Write the requirements
- [x] Add the client of the vcan-gui broker
- [x] Connect every CAN network with one option
- [x] Add the run modes wall, fast and step
- [x] Exchange CAN frames while a debugger is connected
- [ ] Test against vcan interfaces and against a real broker
- [ ] Update the documents

## Questions

Answered by the user:

1. How do buses map to interfaces? Only by an explicit list. A missing bus is an error.
2. When are they connected? With one switch, off by default.
3. What happens when an interface is missing? The program stops and prints the command that creates it.
4. Does a connected run keep to real time? Yes, by default.
5. Which run modes exist? Wall clock, as fast as possible, and stepped with a debugger.

Answered with an assumption, until the user says otherwise:

6. May two buses share an interface? Yes. They then hear each other, as on one wire.
7. Does `--can` for a single bus also default to the wall clock? Yes. Tools on the host need it in the same way.
8. What if the computer is too slow for `wall`? The run falls behind, does not rush to catch up after more than 20 ms, and says how much time it lost.
9. May a real bus be joined? Only with `--allow-physical-can`, as before. With the broker, its own record of the interface decides.
10. Does the program start the broker, or an interface that is down? No. It prints the command.
11. Do scenario files get host CAN? No. Their verdicts have to be repeatable.
12. Is a recording possible with all buses? Yes, in one file.
13. Several chips? `serve` without a target checks the list when the client configures the devices.
14. Does `serve` have `step`? No. There the client already decides when time moves.
15. macOS? The broker does not support it, so host CAN stays unavailable there.
