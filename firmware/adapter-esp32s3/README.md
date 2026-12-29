# Adapter board firmware

Firmware of the [Terramold adapter board](../../hardware/adapter-board), an
ESP32-S3 that serves one machine's driver to the agent over Wi-Fi
([ADR 0010](../../docs/adr/0010-an-adapter-board-serves-one-machine.md)).
The logic lives in the `terramold-adapter` crate, tested on any computer;
this program adds Wi-Fi, mDNS, the USB host and serial ports, and storage.

> **Status:** builds in CI; never run on a board. Expect the first
> bring-up to need fixes, especially in the USB host code.

## What it does

1. **First start.** It opens the Wi-Fi network `Terramold-XXXX`. A phone
   that joins it and opens <http://192.168.71.1> sees one form to choose
   the workshop's Wi-Fi.
2. **Every start.** It joins that network, announces
   `_terramold-adapter._tcp` over mDNS, waits ten seconds for a machine on
   the USB port, or else uses the serial header, and asks the firmware on
   the other end who it is (`Grbl`, `GrblHAL`, `FluidNC`, Marlin and other
   RepRap firmwares).
3. **Claim.** Pressing the setup button lets one computer claim the board
   within a minute.
4. **Work.** It takes inputs of up to 4 MiB, starts each attempt once and
   feeds the machine line by line, whatever happens to the Wi-Fi.

Holding the setup button while plugging the board in forgets the Wi-Fi and
the claim.

## Building

You need Espressif's Rust toolchain for the Xtensa ESP32-S3:

```sh
cargo install espup espflash ldproxy
espup install --targets esp32s3 --std
. ~/export-esp.sh
cargo build --release
espflash flash --monitor target/xtensa-esp32s3-espidf/release/terramold-adapter
```

The first build downloads ESP-IDF 5.3 and its components (mDNS, USB host
CDC-ACM and the CH34x, CP210x and FTDI drivers), which takes a while.

People who buy a board will never do this: boards ship flashed, and updates
will come from the agent.

## Not done yet

- Streaming inputs from the microSD slot, for files over 4 MiB.
- Checking the machine's limits on the board itself.
- Updates over the air, signed like the agent's.
- Driving the status LEDs.
