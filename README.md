# TaskbarStats (Rust)

A Rust rewrite of [TaskbarStats](https://github.com/christianrayaleria/TaskbarStats) 1.5.2. It shows CPU, GPU, network, RAM, FPS and device batteries on the Windows taskbar, with the same features, without the .NET runtime.

It's one ~4 MB exe with no dependencies. 3.4 MB of that is the embedded PawnIO driver installer.

## Features (same as 1.5.2)

- **Stats:**
  - CPU temperature, usage and package power.
  - GPU temperature, usage and power.
  - Download / upload speed.
  - RAM.
  - FPS: average and 1% low.
  - Device batteries: Logitech HID++ receivers, Bluetooth, and standard HID battery reporting. Checked every minute, so a device that is switched on or wakes up appears within a minute.
- **Fits the free space** between the taskbar's app buttons and its tray. It finds them through UI Automation.
- **Adaptive layout:**
  1. Two rows.
  2. Three compact rows: watts under CPU / GPU, RAM % under the network speeds.
  3. Tighter gaps.
  4. Only then, dropping the least important columns.
- **Display menu:** show the stats on any monitor, each with its own taskbar and DPI.
- **Event-driven:** a 1 s value tick, WinEvent hooks for taskbar and focus changes, and nothing faster.
- **Hides automatically** only when the window in front covers the bar's monitor, or the taskbar auto-hides.
- **Z-order:** sits just above the taskbar, so it doesn't fight other topmost windows such as dimming overlays.
- **Theme:** follows the taskbar theme, white or black text.
- **Tooltip:** hover the stats for the battery devices list.
- **Self-installer:** run the exe and it copies itself to Program Files.
  - Registers in Settings > Apps, with uninstall.
  - Adds a Start menu shortcut.
  - Installs the PawnIO driver if it's missing.
  - Can add a "Start with Windows" task.
  - Updating over an older version, C# or Rust, keeps the startup choice.
- **Updates:** when the app starts, it asks GitHub once whether a newer release exists. It doesn't check again while it runs.
  - If there is one, it installs it automatically and restarts. Windows then shows a short "updated from X to Y" message.
  - If the automatic update fails, a notification says why. Nothing changes.
  - **Check for updates** in the tray menu checks any time, and asks before installing.
  - The update downloads `TaskbarStats-Setup.exe` from the latest release, checks it against the SHA-256 GitHub lists for it, and runs it.
  - This is the only time the app goes online.
- **Shares settings** (`HKCU\Software\TaskbarStats`) and the single-instance lock with the C# version.

## Sensor sources

| | Source |
|---|---|
| CPU temperature and power | PawnIO driver, with the official signed modules from PawnIO.Modules 0.1.6 (`AMDFamily17.bin`, `IntelMSR.bin`, LGPL-2.1, see `assets/pawnio`). These are the same registers and formulas LibreHardwareMonitor uses. Needs admin rights |
| CPU usage | `GetSystemTimes` |
| AMD GPU | ADL `ADL2_New_QueryPMLogData_Get`: edge temperature, GFX activity, and ASIC power (board power on RDNA 3) |
| NVIDIA GPU | NVML: temperature, utilization, power |
| Other GPUs | Windows "GPU Engine" performance counters: load only |
| Network | `GetIfEntry2` over the adapters that have a gateway. The adapter list refreshes on `NotifyIpInterfaceChange` |
| RAM | `GlobalMemoryStatusEx` |
| FPS | DXGI `Present` events from a real-time ETW session. The session only exists while FPS is switched on, and is filtered to the foreground process |

## Building

You need Rust and a MinGW-LLVM toolchain. This project was built with `stable-x86_64-pc-windows-gnullvm` and [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) on `PATH`.

```
cargo build --release
```

The build downloads the official `PawnIO_setup.exe` (2.2.0) once and checks its SHA-256, as the C# project does. The result is `target\release\TaskbarStats.exe`.

## Development checks

| Command | What it does |
|---|---|
| `--selftest` | Runs the formatting, HID++, FPS maths and update-check parsing checks, and writes `selftest.txt` |
| `--layouttest` | Writes what the taskbar scan sees on every monitor to `layouttest.txt` |
| `--fpstest <pid> <seconds>` | Logs average and 1% low FPS for that process to `fpstest.txt` |
| `--run` | Runs from any folder, instead of acting as the setup program |

## Differences from the C# version

- **Show menu:** it closes after each click. Win32 menus can't stay open; the C# menu could.
- **Polling:** batteries and network aren't polled at all while their sections are switched off.
- **Intel and other non-AMD, non-NVIDIA GPUs:** load only, from Windows counters, with no temperature or power.
- **NVIDIA:** read through NVML only. LibreHardwareMonitor also uses NvAPI.
