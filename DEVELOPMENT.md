# ClockControl Development Guide

## Project focus

- target: ESP32-S3 (`xtensa-esp32s3-espidf`)
- network: open Wi-Fi access point
- HTTP: port 80
- time source: DS3231 at I2C address 0x68
- fallback: ESP32 elapsed-minute simulation
- pulse output: GPIO5, active-high
- I2C: SDA GPIO8, SCL GPIO9
- logging: USB-UART serial

## Architecture

- `src/main.rs` owns Wi-Fi setup, the HTTP server, DS3231 polling, timing,
  web controls, and the relay/LED scheduler.
- The relay pulse queue ensures overlapping requests produce non-overlapping
  1000 ms output intervals.
- The Wi-Fi access point uses DHCP address `192.168.4.1`.

## Verification gates

1. `cargo check`
2. Flash through the UART/JTAG USB connector.
3. Confirm the `ClockControl_xx` access point appears.
4. Connect to it and open `http://192.168.4.1/`.
5. Verify `/api/status` reports the active clock source.
6. Verify GPIO5 toggles on each DS3231 minute boundary.
7. Disconnect the DS3231 and confirm pulses stop after reboot-required detection.
8. Verify skip, extra-pulse, advance, pause, resume, and clear behavior.

## Coding practices

- Keep pulse scheduling separate from HTTP request handling.
- Never block indefinitely in a handler or relay loop.
- Stop all pulses when a connected DS3231 becomes invalid.
- Keep GPIO5 hardware-independent: it may drive an LED or relay module.
- Keep timed mode state in memory; reboot restores regular operation.
