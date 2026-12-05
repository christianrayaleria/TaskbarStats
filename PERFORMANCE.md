# Performance report: 1.3.1 → 1.5.2

What was measured in 1.3.1, what was found, what changed, and what it bought. Every number here was measured, not estimated.
Where a result is noisy or a condition differs between versions, it says so.

## Test setup

| | |
|---|---|
| PC | Ryzen 7 5700X3D (8 cores / 16 threads, 96 MB L3), Radeon RX 7700 XT, 32 GB, Windows 11 build 26300 |
| Displays | 1920×1080 main + 1080×1920 portrait second monitor, each with its own taskbar |
| Builds | Both versions built from this repo's own `TaskbarStats.csproj` (self-contained single file, PawnIO embedded) with the .NET 8 SDK |
| Launch | Side-by-side runs used `--run` without admin rights, so neither version could read CPU temperature or watts. The installed copy (admin + PawnIO) was measured separately |
| Load | A DirectX game was running throughout. That adds noise, so every comparison was repeated and alternated |

**Metrics** (sampled from outside the process):

- **Startup CPU**: CPU time used in roughly the first 10 s.
- **Idle CPU**: CPU milliseconds per second over a 45 s steady state.
- **Wake-ups**: context switches per second across the process's threads, from the `Thread\Context Switches/sec` counter. This is the best proxy for how often the app stops the CPU from resting.
- **Memory and handles**: working set, private bytes and handle count at the end of a run.
- **Growth**: the same values sampled every minute for 7 to 10 minutes.

## Results

### 1.3.1 vs 1.5.2, same conditions, no admin rights

| | 1.3.1 | 1.5.2 |
|---|---|---|
| Idle CPU | 8.8 – 19.4 ms/s (4 runs) | 5.8 – 8.5 ms/s |
| Wake-ups | 211 – 226 /s | 53 – 68 /s |
| Working set | 130 MB | 88 – 89 MB |
| Private memory | 57 – 58 MB | 30 MB |
| Handles | 863 – 879 | 536 – 582 |
| Startup CPU | 1.50 – 1.63 s | 1.11 – 1.41 s |
| Bar visible on screen | **no** (hid itself, see finding 4) | yes |

These ranges cover all runs of each version. One 1.5.1 run reached 224 wake-ups/s while the game was loading.

1.3.1's figures were taken while it was hidden, so they exclude its drawing cost. 1.5.2 was drawing on the taskbar every second during its runs, and still used less of everything.

### Memory and handles over time

| | start | end | over |
|---|---|---|---|
| 1.3.1 | 57 MB private, 488 handles | 65 MB, 699 handles | 3 min |
| 1.5.1 | 28 MB, 568 handles | 48 MB, 673 handles | 10 min |
| 1.5.2 | 28 MB, 577 handles | 26 – 29 MB, 535 – 554 handles (flat) | 8 min |

### Installed copy (admin rights + PawnIO driver, CPU temperature and watts read)

| | 1.5.2 |
|---|---|
| Idle CPU | 7.7 ms/s (≈ 0.05% of this 16-thread CPU) |
| Private memory | 24 MB |
| Handles | 544 |

### Other measurements

| What | Result |
|---|---|
| FPS stat while tracking a game at ~75 – 150 fps | < 15 ms of CPU in total over 25 s (too small to measure reliably) |
| FPS stat accuracy | 198 fps measured on a 200 Hz animation, 118 avg / 70 1% low on a game |
| Taskbar layout scan (UI Automation) | 18 – 90 ms per scan, off the UI thread, only after taskbar / focus changes |
| Z-order swaps with a screen-dimming overlay running | 23 in 12 s → 0 in 25 s |
| Executable size | 77 MB → 191 MB (see finding 3) |

## What was found in 1.3.1

1. **A 50 ms timer (20 wake-ups a second) just to follow the taskbar.** Each tick looked up the taskbar windows, measured every column's text and moved the window. This was the bulk of the ~220 wake-ups a second.
2. **Per-second waste in the 1 s tick.**
   - The registry was opened about 7 times a second (once per section, plus the theme) and the keys were never disposed. This is also where much of the handle growth came from.
   - All network adapters were enumerated, with their IP properties, every second.
   - Every column's text width was measured every second.
3. **The compressed single-file build costs about 100 MB of RAM.** `EnableCompressionInSingleFile` makes the runtime decompress assemblies into memory at every launch. With compression on, the working set was 177 MB (126 MB private); with it off, 81 MB (29 MB private).
4. **The bar hid itself whenever Windows reported "busy" (`QUNS_BUSY`).** Windows reports that state while any fullscreen app exists, even in the background. On a PC with a game open, the bar never appeared, even with the game minimized.
5. **Fixed position, left of the tray.**
   - With centered or many pinned apps, the bar sat on top of the app buttons.
   - It always used the main display.
   - Fonts were sized for the DPI at startup only.
6. **The bar re-pinned itself to the very top every tick.** Any other topmost window that does the same, such as a screen-dimming overlay, fought it for the top. Both flickered, and the bar showed undimmed for a few frames at a time.
7. **Memory and handles crept up.** On CPUs with a large cache, the runtime lets tens of MB of garbage build up before its first collection. Handles held by unreleased GDI, registry and COM wrappers pile up with it. Capping the young-generation budget (`DOTNET_GCgen0size=0x400000`) kept memory flat at about 30 MB, which confirmed the cause.
8. **The GPU dominates the sensor cost.** With nothing else shown, the app idled at 1.0 ms/s. With only the GPU stats shown, it idled at 13.3 ms/s. LibreHardwareMonitor's GPU update was about 85% of all idle CPU. The CPU stats cost about 3 ms/s, and network plus RAM about 2 ms/s.
9. **Sensors loaded on the UI thread.** `Computer.Open()` and GPU detection ran before the bar could appear.
10. **Device batteries were scanned every 30 s,** a full HID enumeration each time.

## What changed

| Area | Change |
|---|---|
| Taskbar tracking | 50 ms timer removed. `SetWinEventHook` on the taskbar's own thread (location changes) plus foreground changes, plus the 1 s tick as a backstop |
| Settings and theme | Read once and cached. Theme re-read on `UserPreferenceChanged`, plus every 10 s |
| Network | Adapter list cached and refreshed on `NetworkChange` events (60 s backstop) |
| Text | Widths measured once per string and font |
| Sensors | Only hardware that is shown is opened and polled. Opened on a background thread. GPU refreshed every other second |
| Batteries | Polled every 60 s |
| Build | `EnableCompressionInSingleFile=false`, `PublishReadyToRun=true`, `TieredPGO=false`, `ConcurrentGarbageCollection=false` |
| Fullscreen detection | Hides only if the window in front covers the monitor the bar is on. Exclusive fullscreen and presentation mode count only when that window is on the same monitor |
| Layout | The bar reads where the taskbar buttons end and the tray starts, via one cached UI Automation query (`TaskbarLayout.cs`). It then uses the roomiest layout that fits: 2 rows, then 3 compact rows (watts under CPU/GPU, RAM % under the network speeds), with gaps tightened, and only then drops the least important columns |
| Displays | New **Display** menu: the main display or any connected monitor, each with its own taskbar and DPI |
| Z-order | The bar sits directly above the taskbar and only re-inserts itself when something comes between them, so it no longer competes for the very top |
| Memory | A young-generation collection every 15 s and a full one every minute (each about a millisecond at this heap size) |
| New: FPS | Opt-in **Show → FPS**: average FPS and 1% low (average of the slowest 1% of frames) over the last 10 s, for the app in front (`Fps.cs`) |

### How the FPS stat stays cheap

- It reads the DXGI `Present` events Windows already emits, the same source PresentMon uses, through a real-time ETW session.
- The session only exists while FPS is switched on.
- The provider is filtered to the foreground process (`EVENT_FILTER_TYPE_PID`), so no other app's events are delivered.
- It switches off entirely while the bar is hidden.
- The trace thread sleeps in the kernel between 1 s buffer flushes.

## Trade-offs

- **Executable size:** 77 MB → 191 MB, because the uncompressed single-file exe is what saves about 100 MB of RAM at runtime. A zipped release would bring the download back down.
- **GPU refresh:** every 2 s instead of 1 s. CPU stats still refresh every second.
- **3-row layout detail:** RAM shows as a percentage only, without used / total GB.
- **FPS coverage:** apps that render in a helper process (browsers, Electron apps) don't count toward FPS. DirectX games (DX9 – DX12) do.

## Not covered

- **One PC only:** one machine with an AMD CPU and AMD GPU. Intel and NVIDIA sensor paths are unchanged from 1.3.1, but were not re-measured.
- **1.3.1's drawing cost:** it could not be measured, because 1.3.1 stays hidden whenever `QUNS_BUSY` is reported.
- **Long runs:** the longest continuous run was 10 minutes.

## Development checks added

These test the hard-to-see parts without a UI:

- `--selftest`: now also covers the FPS maths.
- `--layouttest`: writes what the taskbar scan sees on every monitor, and how long it takes, to `layouttest.txt`.
- `--fpstest <pid> <seconds>`: logs average and 1% low for that process each second to `fpstest.txt`.
