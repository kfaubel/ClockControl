# ClockControl Development Guide

This guide is for contributors working on the source. Hardware pinout,
behavior, and end-user setup are documented in [README.md](README.md).

## Build and check

From the repository root:

```powershell
cargo fetch
cargo check
cargo build
```

For ESP32-S3 firmware and serial monitoring:

```powershell
cargo run
```

Use the UART or USB-JTAG port reported by `espflash list-ports`.

## Architecture

- `src/main.rs` owns Wi-Fi setup, NVS settings, the HTTP server, DS3231 polling,
  pulse scheduling, the GPIO5 relay/LED output, and the GPIO4 manual input.
- `build.rs` invokes the ESP-IDF build environment.
- `.cargo/config.toml` selects the ESP32-S3 target and ESP-IDF settings.
- `sdkconfig.defaults` supplies ESP-IDF defaults.

## Before submitting a change

1. Run `cargo check`.
2. Run `cargo build`.
3. Confirm no new compiler warnings or diagnostics are introduced.
4. Flash and verify the affected behavior using the hardware gates in README.md.
5. Review `git diff` and commit only intentional source or documentation changes.

## Coding practices

- Keep pulse scheduling separate from HTTP and Wi-Fi request handling.
- Never block indefinitely in an HTTP handler or scheduling loop.
- Keep GPIO5 hardware-independent: it may drive an LED or relay module.
- Keep GPIO4 normally open, active-low behavior debounced.
- Stop all pulses when a connected DS3231 becomes invalid.
- Preserve minimum pulse spacing using the configured extra-pulse interval.
- Store durable settings in NVS; keep current pulse and timed-mode state in memory.
- Return clear HTTP and USB-log feedback for configuration and hardware failures.
