# Rust 2.0.0 vs C# 1.5.2

Both versions have the same features and were measured on the same PC, in the same conditions, alternating runs. A DirectX game was running throughout, so expect some noise.

## Setup

| | |
|---|---|
| PC | Ryzen 7 5700X3D, Radeon RX 7700 XT, 32 GB, Windows 11 build 26300, two monitors |
| C# | 1.5.2, built from `TaskbarStats.csproj` (self-contained, uncompressed single file, ReadyToRun) |
| Rust | 2.0.0, `cargo build --release` (LTO, `x86_64-pc-windows-gnullvm`) |
| Launch | `--run`, without admin rights unless stated, so neither reads CPU temperature or watts in those runs |

**Metrics** (sampled from outside the process):

- **CPU cycles per second**, from `QueryProcessCycleTime`, which is precise. Windows' CPU-time counter (`TotalProcessorTime`) only ticks in 15.6 ms steps, so it reads close to zero for the Rust build. Cycles are converted to "ms of CPU per second" at the nominal 3.0 GHz.
- **Startup CPU**: CPU time in roughly the first 10 s.
- **Wake-ups**: context switches per second.
- **Memory and handles**: end-of-run values, plus min / max over 8 minutes.

## Results

| | C# 1.5.2 | Rust 2.0.0 | Rust vs C# |
|---|---|---|---|
| Idle CPU | 20.3 – 21.0 M cycles/s (≈ 6.8 – 7.0 ms/s) | 4.7 – 6.0 M cycles/s (≈ 1.6 – 2.0 ms/s) | ~3.5 – 4.5× less |
| Idle CPU, FPS stat on | 22.5 M cycles/s (≈ 7.5 ms/s) | 5.7 M cycles/s (≈ 1.9 ms/s) | ~3.9× less |
| Startup CPU | 1.14 – 1.20 s | 0.06 – 0.09 s | ~15× less |
| Wake-ups | 58 – 77 /s | 22 – 24 /s | ~3× fewer |
| Wake-ups, FPS on | 102 /s | 37 /s | |
| Working set | 89 – 90 MB | 23.5 – 24 MB | ~3.7× less |
| Private memory | 30 – 32 MB | 4.1 – 4.3 MB | ~7× less |
| Threads | 20 | 10 | |
| Handles | 536 | 284 – 291 | |
| Memory over 8 min | flat, 26 – 29 MB (after the 1.5.2 GC fix) | flat, 4 – 5 MB, handles 282 – 291 | both steady |
| Executable | 191 MB | 3.9 MB (3.4 MB of it is the PawnIO installer) | ~50× smaller |

**With admin rights and the PawnIO driver** (CPU temperature and watts read):

| | C# 1.5.2, installed | Rust 2.0.0 |
|---|---|---|
| Idle CPU | 7.7 ms/s (`% Processor Time` counter) | 1.57 ms/s (4.7 M cycles/s) |
| Memory | 24 MB private | 23 MB working set, 4 MB private |

The two admin runs used different counters, so compare them only roughly.

**Readings agree.** A few minutes apart, under the same game:

| | C# | Rust |
|---|---|---|
| CPU | 76 °C, 69 W | 73 °C, 51 %, 74 W |
| GPU | 66 °C, 96 %, 210 W | 66 °C, 91 %, 197 W |

## Why the Rust build is lighter

1. **No runtime.** There's no JIT, garbage collector, tiered compilation, thread pool, or WinForms message infrastructure. Start-up is a native exe mapping a few hundred KB of code.
2. **GPU read directly.** The C# version reads the GPU through LibreHardwareMonitor's full update, which covers every clock, fan, voltage and memory sensor, about 85% of its idle CPU. Rust makes one ADL `QueryPMLogData` call every 2 s and reads the three values it shows.
3. **Fewer threads.** Each background job gets one thread that sleeps until it has work: sensor start-up, the taskbar scan, batteries, and the FPS trace.
4. **Plain GDI drawing** into one bitmap per second, with no GDI+ / `System.Drawing` layer.
5. **Batteries and network** aren't polled at all while their sections are switched off.

Part of point 2 isn't about the language: the C# version could also call ADL directly and recover much of that CPU. The memory, start-up, thread and size gains do come from leaving .NET.

## Not verified

- **Other hardware:** Intel CPUs, NVIDIA GPUs, and Intel or other GPUs (counters path). This PC is AMD / AMD.
- **Device batteries:** no battery-reporting mouse, keyboard or headset was connected, so these show nothing on both versions.
- **Rust installer:** install, update over C#, and uninstall have not been exercised yet.
- **Long-running behaviour:** Explorer restart recovery, auto-hide taskbar, live theme switch, and stability over days.
