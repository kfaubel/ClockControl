# ClockControl (ESP32-S3)

ClockControl advances a mechanical clock with a 1000 ms relay pulse at each
DS3231 minute boundary. During development, GPIO5 can drive an LED instead of
a relay without changing the firmware.

## Hardware

- ESP32-S3 development board
- DS3231 real-time clock
- Relay or LED output: GPIO5, active-high
- DS3231 SDA: GPIO8
- DS3231 SCL: GPIO9
- DS3231 I2C address: 0x68

USB-C provides power and development logs. It is not used for clock I/O.

## Clock timing

- The DS3231 is polled once per second.
- One pulse is queued when the DS3231 seconds reach `00`.
- If the DS3231 is absent at startup, elapsed ESP32 time provides a 60-second
  simulation schedule.
- If the DS3231 becomes unavailable after startup, pulse generation stops until
  reboot.

## Wi-Fi and web control

The ESP32 creates an open access point named `ClockControl_xx`, where `xx` is
the final two bytes of the ESP32 MAC address. Open `http://192.168.4.1/`.

The page provides:

- DS3231/simulation status
- Relay closed/open status
- Skip-pulse controls for `HH:MM`, up to `23:59`
- Extra-pulse controls for `HH:MM`, with pulses every five seconds
- One-pulse manual advance
- Pause, resume, and clear timed-mode controls

Skip mode and extra-pulse mode are mutually exclusive. Manual advance is blocked
while paused. Pulse modes are not persisted across reboot.

## Build

```bash
cargo build
```

For a release image:

```bash
./build-release.sh
```

PowerShell:

```powershell
.\build-release.ps1
```

The merged image is named `clock-control.bin`.

## Download and flash without building

1. Open the [Releases page](https://github.com/kfaubel/ClockControl/releases).
2. Download `ClockControl.bin` from the latest release.
3. Open [ESP Launchpad](https://espressif.github.io/esp-launchpad/).
4. Choose DIY, select the ESP32-S3, and load `ClockControl.bin` at address `0x0`.
5. Flash the board and connect the UART port for serial diagnostics.

## Quick setup for the DS32311 module
If running without a battery: Snip diode D1 (or resistor 201) and bridge the battery holder's + terminal to GND.

If running with a CR2032: Snip diode D1 (or resistor 201) and insert a standard CR2032.

Optional power/heat tip: The ZS-042 also has a bright red power LED (ON) fed by a 1kΩ resistor that draws ~2–3 mA and slightly warms the board next to the temperature-compensated crystal. Snipping that LED or its resistor reduces heat near the crystal and improves timing accuracy slightly further.
