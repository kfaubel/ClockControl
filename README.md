# ClockControl (ESP32-S3)

ClockControl advances a mechanical clock with a 1000 ms relay pulse at each
DS3231 minute boundary. During development, GPIO5 can drive an LED instead of
a relay without changing the firmware.

## Hardware

- ESP32-S3 development board
- DS3231 real-time clock
- Relay or LED output: GPIO5, active-high
- Manual pulse button: GPIO4, active-low, normally open to ground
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
the final two bytes of the ESP32 MAC address. Open `http://192.168.4.1/`, or
use `http://ClockControl_xx/`. The device also advertises `ClockControl_xx.local`
through mDNS where supported.

The ESP32 can run simultaneously as this local access point and as a Wi-Fi
Station. Save an external SSID and password in the web UI to enable Station
mode. Credentials are stored in NVS. Use **Reconnect now** to retry immediately
or **Forget network** to remove them.

When Station connection fails and the web UI has not been opened, retries start
every minute. After ten attempts they move to every ten minutes. Opening the
web UI marks the device as configured and pauses automatic retries until a
manual reconnect or new credentials are submitted.

The page provides:

- DS3231/simulation status
- Relay closed/open status
- Skip-pulse controls for `HH:MM`, up to `23:59`
- Extra-pulse controls for `HH:MM`, with configurable intervals from 2-10 seconds
- Configurable pulse duration (250-5000 ms; default 1000 ms)
- Configurable extra-pulse interval (2-10 seconds; default 5 seconds)
- One-pulse manual advance
- Pause, resume, and clear timed-mode controls

Skip mode and extra-pulse mode are mutually exclusive. Manual advance is blocked
while paused. Pulse modes are not persisted across reboot.

## Hardware verification

After flashing, verify these behaviors:

1. Confirm the `ClockControl_xx` access point appears.
2. Connect to the AP and open `http://192.168.4.1/`.
3. Confirm `/api/status` reports the active clock source.
4. Confirm GPIO5 closes for the configured pulse duration at each DS3231 minute
   boundary.
5. With the default 1000 ms pulse duration, confirm the output remains active
   for about one second.
6. Confirm closing GPIO4 to ground generates a pulse, with pulses limited by
   the configured extra-pulse interval.
7. Confirm skip, extra-pulse, Pulse, Pause, Resume, and clear timed-mode controls.
8. Configure an external SSID and confirm the device remains reachable through
   both the ClockControl AP and its Station connection.

## Development environment setup for Windows and VS Code

These instructions are for Windows 10 or 11. The ESP32-S3 toolchain can change
versions and component names over time, so use the versions printed by the
commands below and the versions pinned by this repository if a newer release
behaves differently.

### 1. Install prerequisites

1. Install the latest stable [Visual Studio Code](https://code.visualstudio.com/).
2. Install [Git for Windows](https://git-scm.com/download/win).
3. Install [GitHub Desktop](https://desktop.github.com/) if you prefer a graphical
   Git interface. It is optional; Git command-line tools are sufficient.
4. Install [Visual Studio Build Tools 2022](https://visualstudio.microsoft.com/downloads/)
   with **Desktop development with C++**.
5. Install [Python 3.12](https://www.python.org/downloads/) or the version
   recommended by the current Espressif tools. You normally do not need to use
   Python directly.

During Visual Studio Build Tools setup, keep the options for:

- MSVC C++ build tools
- Windows 10 or 11 SDK
- C++ CMake tools
- C++ core features

Restart VS Code after installing build tools.

> Version note: component names and Visual Studio Build Tools may change in
> future releases. The stable choice is the current release containing the
> MSVC C++ compiler and Windows SDK, not a specific Visual Studio version.

### 2. Clone the project

Open **Terminal > New Terminal** in VS Code.

```powershell
cd C:\src
git clone https://github.com/kfaubel/ClockControl.git
cd ClockControl
code .
```

If `C:\src` does not exist:

```powershell
mkdir C:\src
cd C:\src
```

Do not place the project inside a deep, synchronized, or special-character
folder if a build fails. ESP-IDF build paths are sensitive to path length.

> Version note: GitHub, repository names, and the default branch can change.
> Use the repository URL shown on the GitHub project page and the branch shown
> by `git branch --show-current`.

### 3. Install VS Code Rust support

Open VS Code Extensions with `Ctrl+Shift+X` and install:

- **rust-analyzer**
- **C/C++**
- **Espressif IDF** (only if you want Espressif's IDE integration)

The Rust and Espressif tools used by this project can be installed from a
terminal even if VS Code Extensions is not.

> Version note: extension names and settings occasionally change. rust-analyzer
> and Microsoft C/C++ are the important features; Espressif IDF extension support
> is optional for the command-line build.

### 4. Install Rust

Use the official Rust installer:

```powershell
winget install --id Rustlang.Rustup -e
```

Close and reopen VS Code and its terminal after installation.

Verify it:

```powershell
rustup --version
cargo --version
rustc --version
```

The project contains [rust-toolchain.toml](rust-toolchain.toml), which requests
the Espressif `esp` Rust toolchain. It is not the normal stable Windows Rust
toolchain.

Install Espressif's ecosystem:

```powershell
cargo install espup --locked
espup install
```

Restart VS Code after `espup install`.

The ESP toolchain should report:

```powershell
rustup toolchain list
rustup show active-toolchain
rustc --version
cargo --version
```

The active toolchain should be `esp` when the terminal is inside the project.

> Version note: `espup` and the Espressif Rust release are updated regularly.
> Do not pin or copy an old `rustc` version unless ESP-IDF dependency changes
> require it. Repository files currently control the target and ESP-IDF version.

### 5. Install ESP-IDF command-line tools

This project expects ESP-IDF `v5.5.3`, as specified in
[.cargo/config.toml](.cargo/config.toml). The build normally downloads the
ESP-IDF workspace through `espup` and `embuild`.

Verify and install common ESP tools:

```powershell
cargo install espflash --locked
cargo install ldproxy --locked
espflash list-ports
```

If `espflash` or `ldproxy` is not found after installation, close and reopen
VS Code and verify that Cargo's binary directory is on `PATH`:

```powershell
$env:USERPROFILE\.cargo\bin
Get-Command espflash
Get-Command ldproxy
```

> Version note: ESP-IDF is likely to change between releases. Before upgrading,
> read the ESP-IDF migration notes and update the `ESP_IDF_VERSION` value in
> `.cargo/config.toml`, `rust-toolchain.toml`, and the GitHub workflows together.

### 6. Open the correct project folder

In VS Code:

1. Choose **File > Open Folder**.
2. Open `C:\src\ClockControl`.
3. Confirm `.cargo/config.toml`, `Cargo.toml`, `src`, and `README.md` are
   visible in Explorer.
4. Accept rust-analyzer and project-extension prompts if shown.

Do not open only `src` or only `target` as the workspace. Build settings come
from the repository root.

### 7. Download and build

Run from the repository root:

```powershell
cd C:\src\ClockControl
cargo fetch
cargo check --target xtensa-esp32s3-espidf
cargo build --target xtensa-esp32s3-espidf
```

The configured target is already in `.cargo/config.toml`, so this usually works:

```powershell
cargo check
cargo build
```

The first build may take several minutes while ESP-IDF and components download
and compile.

### 8. Connect the ESP32-S3

Use the UART or USB-JTAG port intended for flashing.

List serial ports:

```powershell
espflash list-ports
```

Flash and open the serial monitor:

```powershell
cargo run
```

If `cargo run` waits or reports a connection timeout:

1. Hold **BOOT**.
2. Press and release **RESET**.
3. Release **BOOT** after the flashing connection starts.

> Version note: ESP32-S3 board vendors and USB-JTAG drivers differ. Use the
> port reported by Windows Device Manager or `espflash list-ports`, not the
> location of a connector on the board.

### 9. Watch diagnostics

During development, logs are written through the USB-UART serial connection:

```powershell
cargo run
```

Look for:

```text
ClockControl Wi-Fi access point: ClockControl_xx
ClockControl HTTP server listening on http://192.168.4.1/
ClockControl AP IP: 192.168.4.1
```

Connect a phone or computer to the `ClockControl_xx` Wi-Fi access point, then open
`http://192.168.4.1/`.

### 10. Build a merged firmware image

PowerShell:

```powershell
.\build-release.ps1
```

Git Bash:

```bash
./build-release.sh
```

The output is `clock-control.bin` at the repository root. It is a merged
4 MB-flash image suitable for ESP Launchpad at address `0x0`.

> Version note: release partition size, flash size, bootloader names, and
> `espflash` options can change. Keep `build-release.ps1` and
> `.github/workflows/release-firmware.yml` synchronized.

## Common Windows problems

### `rustup` or `espup` cannot remove a toolchain

Close VS Code and all terminals, stop rust-analyzer processes, then retry:

```powershell
espup install
```

If the `esp` toolchain remains incomplete:

```powershell
rustup toolchain uninstall esp
Rename-Item "$env:USERPROFILE\.rustup\toolchains\esp" "esp.backup"
espup install
```

Do not delete Cargo cache or ESP-IDF directories unless the standard reinstall
does not fix the problem.

### `cargo check` says ESP-IDF `soc` component is missing

Delete only the generated ESP-IDF workspace copy:

```powershell
Remove-Item -Recurse -Force .embuild
cargo check
```

This also removes downloaded ESP-IDF component caches. Rebuilding downloads
them again.

### Port or board connection fails

```powershell
espflash list-ports
cargo run
```

Use the port reported by Windows rather than a guessed `COM` number.

### Build works locally but fails on GitHub

The repository tracks `Cargo.lock`. GitHub Actions should use the same resolved
dependency versions. Commit `Cargo.lock` changes intentionally; do not ignore it.

### A package or ESP-IDF version changed

Check these locations together:

- `rust-toolchain.toml`
- `Cargo.toml`
- `Cargo.lock`
- `.cargo/config.toml`
- `sdkconfig.defaults`
- `.github/workflows/rust_ci.yml`
- `.github/workflows/release-firmware.yml`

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
