<p align="center"><img src="res/app.ico" width="72" alt="TaskbarStats icon"></p>

<h1 align="center">TaskbarStats</h1>

<p align="center">
  See your PC's temperatures, usage and battery levels <b>right on the Windows taskbar</b>, without opening any app.
</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/christianrayaleria/TaskbarStats?label=download&color=2ea44f" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?logo=windows" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/built%20with-Rust-B7410E?logo=rust" alt="Built with Rust">
  <img src="https://img.shields.io/badge/size-4%20MB-informational" alt="4 MB">
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#using-it">Using it</a> ·
  <a href="#animated-icons">Animated icons</a> ·
  <a href="#performance">Performance</a> ·
  <a href="#is-it-safe">Is it safe?</a> ·
  <a href="#which-device-batteries-can-it-show">Device batteries</a> ·
  <a href="#requirements">Requirements</a>
</p>

```
CPU 64°C   GPU 44°C   ↓ 14.6 KB/s    RAM 69%          VRAM 22%        CPU 53 W   🖱 69%
CPU 9%     GPU 19%    ↑ 15.8 KB/s    21.5 / 31.1 GB   3.5 / 16.0 GB   GPU 80 W
```

| It shows | Meaning |
|---|---|
| **CPU** 64°C / 9% | Processor temperature and how busy it is |
| **GPU** 44°C / 19% | Graphics card temperature and how busy it is |
| **↓ ↑** | Download and upload speed |
| **RAM** | Memory in use |
| **VRAM** | Graphics card memory in use (AMD and NVIDIA) |
| **CPU / GPU W** | How much power the processor and graphics card are drawing |
| **🖱 ⌨ 🎧** | Battery level of your wireless mouse, keyboard or headset |
| **FPS** 144 / 1% 98 | Average FPS and 1% low of the game in front, over the last 10 seconds. Off by default |

Each stat can also have its own animated icon: see [Animated icons](#animated-icons).

> [!NOTE]
> **Now built in Rust.** TaskbarStats is a single ~4 MB app with nothing else to install. It starts instantly and uses about 5-9 MB of memory.

---

## Install

1. Go to **[Releases](../../releases/latest)** and download **`TaskbarStats-Setup.exe`**.
2. Run it. If Windows shows *"Windows protected your PC"*, click **More info → Run anyway**. This appears because the app isn't signed with a paid certificate.
3. Click **Yes** on the admin prompt, then **Install**.

That's it. The stats appear on your taskbar, and the app starts automatically with Windows. You can untick this during install.

### Updates

TaskbarStats keeps itself up to date:

- **Automatic.** Each time it starts, it checks GitHub once for a newer release. If there is one, it installs it and restarts, and a short message tells you which version you now have. It doesn't check again while it runs.
- **Checked before it runs.** Every update is compared with the checksum GitHub publishes for it, and is only installed if they match.
- **By hand.** Click the tray icon → **Check for updates**.

If an update can't be installed, for example because you're offline, a notification tells you and your current version keeps running.

> [!TIP]
> On a version older than 2.1.0? Download and run the newest `TaskbarStats-Setup.exe` once. It updates in place, keeps your settings, and updates itself from then on.

### Uninstalling

**Settings → Apps → Installed apps → TaskbarStats → Uninstall**. Everything it added is removed.

---

## Using it

Everything is in the **TaskbarStats icon** in the hidden-icons area (the **^** arrow next to the clock). Click it (left or right) to open the settings panel. It slides up from the tray, follows your Windows dark or light theme, and closes when you click outside it or press Esc:

<p align="center">
  <img src="docs/panel-dark.png" width="300" alt="Settings panel in dark mode">
  &nbsp;&nbsp;
  <img src="docs/panel-light.png" width="300" alt="Settings panel in light mode">
</p>

| Section | What's in it |
|---|---|
| **Stats** | One tile per stat (CPU, GPU, FPS, network, RAM, VRAM, power, batteries): click to show or hide it. **Reorder** opens a list you drag to change the order (Alt+↑/↓ with the keyboard), with **Reset to default**. Default: CPU, GPU, FPS, download/upload, RAM, VRAM, power, batteries |
| **Appearance** | **Style**: Icons and text, Icons only, or Text only. **Mode**: **Classic** (always shown) or **OLED** (fades out when you're not using the taskbar) |
| **Gaming overlay** | **Overlay in games** on/off, **Layout** (Grid, Two-line, Slim), **Locked** (also Ctrl+Shift+L) |
| **General** | **Display**: which monitor shows the stats. **Start with Windows** on/off |
| **Check for updates** | Check for a newer version now (shows the version you have) |
| **Exit TaskbarStats** | Close TaskbarStats |

Tiles cross-fade and give a soft press when clicked, switches slide, dropdowns ease in, and rows glide into place while you drag them (all of it off when Windows' *Animation effects* are off). The panel only exists while it's open, so it uses nothing the rest of the time. Tab and the arrow keys move between its controls; Enter or Space changes them.

Other things worth knowing:

- **Click-through:** the stats never get in the way. Clicks and right-clicks go straight to the taskbar underneath.
- **Battery names:** hover over the TaskbarStats tray icon to see the full name of each battery device.
- **Fits your taskbar:** the stats sit in the free space between your apps and the system tray. When space is tight, they switch from two rows to three compact rows. Only after that do they drop the least important columns, so they never cover your apps.
- **Several monitors:** pick where the stats appear under **General → Display** (the main display by default). Each display uses its own taskbar and scaling.
- **Light and dark:** the text uses the Windows 11 taskbar font, and turns white or black to match your taskbar.
- **Auto-hide:** if your taskbar auto-hides, the stats hide and appear with it, and the taskbar stays open while you point at them.
- **Gaming overlay:** turn it on with **Overlay in games** in the panel. While a game is in front, the stats move into a pill over it and the taskbar stats hide; when you leave the game they come back. Pick **Grid** (default), **Two-line** or **Slim** under **Layout**. Press **Ctrl+Shift+L** (or click the padlock) to unlock it, drag it where you want, then lock it again: locked, clicks go straight through to the game. It remembers where you put it. A game counts when it's drawing frames and either fills the screen without a title bar (fullscreen or borderless) or is on Windows' own game list (the one Game Bar uses), so windowed games work too; apps like Windows Settings don't. If a windowed game isn't recognised, open Game Bar (Win+G) in it and tick **Remember this is a game**. It's a normal window, nothing is injected into the game, and it can't show over games in exclusive fullscreen.
- **OLED mode:** to protect OLED screens from burn-in, choose **Mode → OLED** in the panel. The stats fade out one second after the pointer leaves the taskbar, and fade back in as soon as it touches any part of the taskbar. While faded out, the app stops reading sensors and drawing, and only checks where the pointer is 4 times a second. Classic is the default.
- **Fullscreen:** the stats hide while a fullscreen game or video covers their monitor.
- **FPS:** turn on its tile in the panel. It works for DirectX 9 to 12, Vulkan and OpenGL games, only for the app in front, and uses nothing while it's off. Apps that draw from a helper process, such as browsers, aren't counted.

---

## Animated icons

Each stat can have its own small animated icon, drawn in the taskbar's text color:

| Icon | What moves |
|---|---|
| **CPU fan** | Spins faster as the processor gets busier |
| **GPU card** (two fans) | Both fans spin, in opposite directions, faster as the graphics card gets busier |
| **Download / upload arrows** | Blue arrows fall for download, green arrows rise for upload, each at its own speed. Still when nothing is moving |
| **RAM stick** | Its 6 chips light up as memory fills (each chip ≈ 17%) |
| **Speedometer** | FPS: the needle and arc show the average FPS (full at 300): green from 60, yellow from 30, red below |
| **Graphics card with chips** | Its 6 memory chips light up as VRAM fills: green, yellow from 75%, red from 90% |
| **Power bolt** | Flickers brighter as the CPU and GPU draw more power, compared with the highest power seen on your PC |
| **Mouse / keyboard / headset** | The device's outline fills with liquid to its battery level: green 100–50%, light green 49–21%, yellow 20–10%, red 9–0% |


Pick how the stats look under **Style** in the panel: **Icons and text** (default), **Icons only**, or **Text only**. With Windows' *Animation effects* turned off, the icons stay still.

### How each icon is calculated

| Icon | Calculation |
|---|---|
| **CPU / GPU fans** | Spin speed = usage × 300° per second (100% ≈ 0.8 turns a second) |
| **Download / upload arrows** | Speed on a log scale: still below 1 KB/s, 10 KB/s = 20%, 1 MB/s = 60%, 100 MB/s or more = full speed |
| **RAM stick** | Chips lit = RAM in use ÷ installed RAM × 6, rounded down (49% → 2, 69% → 4, 100% → 6) |
| **Speedometer** | Needle and arc = average FPS ÷ 300 (150 FPS → half way) |
| **VRAM card** | Chips lit = VRAM in use ÷ the card's memory × 6, rounded down. Read from the AMD (ADL) or NVIDIA (NVML) driver |
| **Power bolt** | Brightness = CPU W + GPU W ÷ the highest total seen. That max starts at 375 W, rises whenever you go past it, and is remembered between restarts |
| **Device batteries** | Liquid level = the battery %, color by the bands above |

---

## Performance

TaskbarStats is built to stay out of your way. **[Charles Colina](https://github.com/Charlise28)** measured each version on the same PC, under the same conditions, with a DirectX game running throughout:

| | 1.3.1 | 1.5.2 | 2.0 and later |
|---|---|---|---|
| CPU use while idle | 8.8 – 19.4 ms/s | 5.8 – 8.5 ms/s | **1.6 – 2.0 ms/s** |
| CPU wake-ups | 211 – 226 /s | 53 – 68 /s | **22 – 24 /s** |
| Memory (private) | 57 MB | 30 MB | **4 MB** |
| Handles | ~870 | ~540 | **~290** |
| Memory over time | grows | flat | **flat** |
| Start-up CPU | ~1.6 s | ~1.2 s | **~0.07 s** |
| Download size | 77 MB | 191 MB | **3.9 MB** |

1.6 ms of CPU per second is about 0.2% of a single core.

<details>
<summary><b>Test setup and full reports</b></summary>

- **PC:** Ryzen 7 5700X3D, Radeon RX 7700 XT, 32 GB, Windows 11, two monitors.
- **Method:** CPU cycles, context switches, memory and handles were sampled from outside the app, with runs alternated between versions.
- **Readings match:** both versions showed the same temperatures, usage and power within normal variation.
- **Full reports:**
  - [PERFORMANCE.md](PERFORMANCE.md): 1.3.1 → 1.5.2, what was found and fixed.
  - [COMPARISON.md](COMPARISON.md): 1.5.2 → 2.0.0.

</details>

### Icon performance

The icons only redraw as often as they visibly move: each one asks for a new frame only when it would move a visible step, between 2 and 10 times a second. The numbers are still drawn once a second, and nothing is drawn while the stats are hidden.

| | CPU | Wake-ups | Memory (private) |
|---|---|---|---|
| 2.1.1 (before icons) | 5.3 M cycles/s (1.3 ms/s) | 24 /s | 5.3 MB |
| 2.2.0 Text only | **4.6 M cycles/s (1.1 ms/s)** | **14 /s** | 5.5 MB |
| 2.2.0 Icons and text | 9.3 M cycles/s (2.2 ms/s) | 29 /s | 5.8 MB |
| 2.2.0 Icons only | 8.8 M cycles/s (2.1 ms/s) | 30 /s | 6.0 MB |

Text only uses slightly less than before. The icons add about 1 ms of CPU per second, which is about 0.1% of one core.

<details>
<summary><b>Test setup</b></summary>

- **PC:** Ryzen 7 7800X3D, Radeon RX 7800 XT, 32 GB, Windows 11 (build 26300), three monitors.
- **Method:** CPU cycles, context switches (wake-ups), memory and handles sampled from outside the app once a second, for 2 minutes per style. The taskbar was kept shown the whole time, since a hidden taskbar draws nothing.

</details>

---

## Is it safe?

- **Read-only.** It only *reads* temperatures, usage and battery levels. It never changes fan speeds, clock speeds, voltages or device settings.
- **Online only for updates.** The only thing it ever contacts is GitHub, to check for and download new versions of itself. No tracking, no data sent.
- **Light.** About 0.2% of one CPU core and 4–6 MB of memory while showing everything, a little more with the animated icons.
- **Open source.** Everything it does is in this repository, so you can check it yourself.

### Why does it ask for admin?

Windows doesn't let normal apps read **CPU temperature and CPU power**. Every monitoring tool (HWiNFO, Ryzen Master, FanControl and others) needs a small helper **driver** for this.

TaskbarStats uses **PawnIO**, the driver that LibreHardwareMonitor and FanControl use:

- It is digitally signed.
- It works with Windows security features (Secure Boot, Memory Integrity) turned on.
- It replaced an older driver that Microsoft Defender flags as unsafe.

The installer adds PawnIO only if it isn't already on your PC. Uninstalling TaskbarStats removes PawnIO too, unless another app had installed it first.

Don't want a driver at all? Uninstall **PawnIO** from Installed apps. TaskbarStats keeps working; CPU temperature and CPU power just show **"—"**.

### What gets installed

| What | Where |
|---|---|
| The app | `C:\Program Files\TaskbarStats` |
| An entry in Installed apps (with Uninstall) | Windows Settings |
| A Start menu shortcut | Start menu |
| Start with Windows *(if ticked)* | Task Scheduler, task named `TaskbarStats` |
| PawnIO driver *(only if missing)* | `C:\Program Files\PawnIO` |
| Your panel choices (stats shown and their order, style, mode, overlay, display), the overlay's position, and the highest power seen (for the bolt) | `HKEY_CURRENT_USER\Software\TaskbarStats` |

Nothing else: no background services, no tracking.

---

## Which device batteries can it show?

A device only appears if it can report its battery. Devices that can't report are simply left out. TaskbarStats looks for devices every minute, so one you switch on or wake up appears within a minute. A device charging on its cable still shows once.

| Device | Works? |
|---|---|
| Logitech wireless mice, keyboards and headsets (LIGHTSPEED, Unifying, Bolt receivers) | ✅ Yes |
| Bluetooth devices that show a battery % in Windows Settings | ✅ Should work (not yet tested on a real device) |
| USB / 2.4 GHz devices using the standard USB battery report | ✅ Should work (not yet tested on a real device) |
| Most gaming keyboards and mice from other brands | ❌ No. Each brand keeps its battery protocol private |

---

## Requirements

- **Windows 10 or 11**, 64-bit (not ARM). Nothing else to install.
- **Processors:** AMD or Intel.
- **Graphics:**
  - AMD and NVIDIA: temperature, usage and power.
  - Intel and other graphics: usage only.
- **Tested on:** AMD Ryzen with Radeon graphics. On other hardware, any reading it can't find shows **"—"**.
- **Admin:** opening it from the Start menu asks for admin each time. Starting with Windows doesn't.

---

## Credits

- Made by **Christian Ray Aleria**, with contributions from **[Charles Colina](https://github.com/Charlise28)**.
- CPU sensor access: the [PawnIO](https://pawnio.eu/) driver and its official modules (LGPL-2.1, see [`assets/pawnio`](assets/pawnio)).
- Sensor methods follow [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor).
