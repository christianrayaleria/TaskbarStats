using System.Diagnostics;
using System.Net.NetworkInformation;
using LibreHardwareMonitor.Hardware;

static class Program
{
    [STAThread]
    static void Main(string[] args)
    {
        if (args.Contains("--probe")) { Probe.Run(); return; }
        if (args.Contains("--selftest")) { SelfTest(); return; }
        if (args.Contains("--fpstest")) { FpsTest(args); return; }
        if (args.Contains("--layouttest")) { LayoutTest(); return; }
        ApplicationConfiguration.Initialize();
        if (args.Contains("--uninstall")) { Installer.Uninstall(); return; }
        // any copy outside Program Files acts as the setup program (--run skips that for development)
        if (!Installer.IsInstalledCopy && !args.Contains("--run")) { Installer.RunSetup(); return; }
        using var single = new Mutex(true, @"Global\TaskbarStats", out bool first);
        if (!first) return;
        Application.Run(new StatsBar());
    }

    static void SelfTest()
    {
        Trace.Assert(Fmt.Speed(33587) == "32.8 KB/s");
        Trace.Assert(Fmt.Speed(4.3 * 1048576) == "4.3 MB/s");
        Trace.Assert(Fmt.Temp(null) == "—");
        byte[] req = [0x11, 1, 0, 0x0A, 0x10, 0x04];
        Trace.Assert(LogitechBatteries.Match([0x11, 1, 0, 0x0A, 6, 0, 0], req).payload![0] == 6);
        Trace.Assert(LogitechBatteries.Match([0x11, 1, 0xFF, 0, 0x0A, 5, 0], req) == (true, null));
        Trace.Assert(!LogitechBatteries.Match([0x11, 2, 0, 0x0A, 6, 0, 0], req).done);
        // HID field: 7-bit value 85 starting at bit 9 (spans two bytes)
        Trace.Assert(HidBatteries.ReadBits([0x00, 0xAA, 0x00], 9, 7) == 85);
        // steady 60 fps, then 99 frames at 10 ms plus one 100 ms hitch
        var steady = Enumerable.Range(0, 101).Select(i => i / 60.0).ToArray();
        Trace.Assert(Fps.Compute(steady) == (60, 60));
        var hitch = new List<double> { 0 };
        for (int i = 0; i < 99; i++) hitch.Add(hitch[^1] + 0.01);
        hitch.Add(hitch[^1] + 0.1);
        Trace.Assert(Fps.Compute(hitch.ToArray()) == (92, 10));
        Trace.Assert(Fps.Compute(new double[5]) == null);
        File.WriteAllText(Path.Combine(AppContext.BaseDirectory, "selftest.txt"), "ok");
    }

    // development aid: --layouttest logs what the taskbar scan sees on every monitor to layouttest.txt
    static void LayoutTest()
    {
        var bars = new List<nint> { Native.FindWindow("Shell_TrayWnd", null) };
        nint s = 0;
        while ((s = Native.FindWindowEx(0, s, "Shell_SecondaryTrayWnd", null)) != 0) bars.Add(s);
        var lines = new List<string>();
        foreach (var b in bars)
            for (int i = 0; i < 3; i++)
            {
                var sw = Stopwatch.StartNew();
                var m = TaskbarLayout.Measure(b);
                sw.Stop();
                lines.Add($"taskbar on {Screen.FromHandle(b).DeviceName}: " +
                    (m is { } v ? $"buttons end at {v.appsRight}, tray starts at {v.trayLeft}, free {v.trayLeft - v.appsRight} px" : "no result") + $"  ({sw.Elapsed.TotalMilliseconds:0.0} ms)");
            }
        File.WriteAllLines(Path.Combine(AppContext.BaseDirectory, "layouttest.txt"), lines);
    }

    // development aid: --fpstest <pid> <seconds> logs what the FPS tracker sees for that process to fpstest.txt
    static void FpsTest(string[] a)
    {
        uint pid = uint.Parse(a[Array.IndexOf(a, "--fpstest") + 1]);
        int secs = int.Parse(a[Array.IndexOf(a, "--fpstest") + 2]);
        using var f = new Fps();
        f.Start();
        if (pid != 0) f.ForceTarget(pid);
        var lines = new List<string>();
        for (int i = 0; i < secs; i++)
        {
            Thread.Sleep(1000);
            lines.Add($"{i + 1}s: {(f.Read() is (int avg, int low) ? $"avg {avg} / 1% low {low}" : "no frames")}  running={f.Running} failed={f.Failed}");
        }
        File.WriteAllLines(Path.Combine(AppContext.BaseDirectory, "fpstest.txt"), lines);
    }
}

static class Fmt
{
    public static string Temp(float? v) => v is float f ? $"{f:0}°C" : "—";
    public static string Pct(float? v) => v is float f ? $"{f:0}%" : "—";
    public static string Watt(float? v) => v is float f ? $"{f:0} W" : "—";
    public static string Speed(double b) => b < 1048576 ? $"{b / 1024:0.0} KB/s" : $"{b / 1048576:0.0} MB/s";
}

sealed class Sensors
{
    // nothing is enabled until Configure() says which stats are on screen: hardware that isn't shown is never polled
    readonly Computer pc = new() { IsCpuEnabled = false, IsGpuEnabled = false, IsMemoryEnabled = false };
    IHardware? cpu, gpu, mem;
    bool cpuOn, gpuOn, memOn;
    int gpuTick;
    public float? CpuTemp, CpuLoad, CpuPower, GpuTemp, GpuLoad, GpuPower, RamLoad, RamUsed, RamAvail;
    public static readonly Sensors None = new(false);

    public Sensors() : this(true) { }
    Sensors(bool open) { if (open) pc.Open(); }

    public void Configure(bool wantCpu, bool wantGpu, bool wantMem)
    {
        if (wantCpu == cpuOn && wantGpu == gpuOn && wantMem == memOn) return;
        pc.IsCpuEnabled = cpuOn = wantCpu; pc.IsGpuEnabled = gpuOn = wantGpu; pc.IsMemoryEnabled = memOn = wantMem;
        cpu = pc.Hardware.FirstOrDefault(h => h.HardwareType == HardwareType.Cpu);
        mem = pc.Hardware.FirstOrDefault(h => h.HardwareType == HardwareType.Memory && !h.Name.Contains("Virtual"));
        // the discrete card has the most dedicated VRAM; this skips the Ryzen iGPU
        gpu = pc.Hardware.Where(h => h.HardwareType is HardwareType.GpuAmd or HardwareType.GpuNvidia or HardwareType.GpuIntel)
            .OrderByDescending(h => { h.Update(); return Find(h, SensorType.SmallData, "GPU Memory Total", "D3D Dedicated Memory Total") ?? 0; })
            .FirstOrDefault();
    }

    public void Update()
    {
        cpu?.Update(); mem?.Update();
        // the GPU driver query is by far the costliest read (~85% of the app's idle CPU), so the GPU refreshes every other second
        if (gpuTick++ % 2 == 0) gpu?.Update();
        // sensor names: AMD Ryzen first, then Intel; GPU names cover AMD, NVIDIA and Intel Arc/iGPU
        CpuTemp = Find(cpu, SensorType.Temperature, "Core (Tctl/Tdie)", "Core (Tctl)", "CPU Package", "Core (Tdie)", "Core Max", "Core Average");
        CpuLoad = Find(cpu, SensorType.Load, "CPU Total");
        CpuPower = Find(cpu, SensorType.Power, "Package", "CPU Package", "CPU Cores");
        GpuTemp = Find(gpu, SensorType.Temperature, "GPU Core", "GPU Package", "GPU Hot Spot");
        GpuLoad = Find(gpu, SensorType.Load, "GPU Core", "D3D 3D");
        GpuPower = Find(gpu, SensorType.Power, "GPU Package", "GPU Power", "GPU Board Power", "GPU Core");
        RamLoad = Find(mem, SensorType.Load, "Memory");
        RamUsed = Find(mem, SensorType.Data, "Memory Used");
        RamAvail = Find(mem, SensorType.Data, "Memory Available");
    }

    static float? Find(IHardware? h, SensorType t, params string[] names)
    {
        if (h == null) return null;
        // CPU temp/power read 0 (not null) when the driver isn't loaded, so 0 means "unavailable" for those
        bool zeroIsMissing = t is SensorType.Temperature or SensorType.Power;
        var all = h.Sensors.Concat(h.SubHardware.SelectMany(s => s.Sensors))
            .Where(s => s.SensorType == t && s.Value.HasValue && !(zeroIsMissing && s.Value == 0)).ToList();
        foreach (var n in names)
            if (all.FirstOrDefault(s => s.Name == n) is { } s) return s.Value;
        return null;
    }

    public void Close() => pc.Close();
}

sealed class Net
{
    long rx, tx, at;
    public double Down, Up;
    NetworkInterface[] nics = [];
    volatile bool stale = true;
    int ticks;

    public Net()
    {
        NetworkChange.NetworkAddressChanged += (_, _) => stale = true;
        NetworkChange.NetworkAvailabilityChanged += (_, _) => stale = true;
    }

    public void Update()
    {
        if (stale || ++ticks % 60 == 0) // the 60 s refresh is only a safety net; changes arrive as events
        {
            stale = false;
            // only adapters with a gateway = real internet links, so virtual adapters don't double count
            nics = NetworkInterface.GetAllNetworkInterfaces()
                .Where(n => n.OperationalStatus == OperationalStatus.Up && n.GetIPProperties().GatewayAddresses.Count > 0).ToArray();
            at = 0; // a different adapter set makes the old counters meaningless: skip one sample
        }
        long r = 0, s = 0;
        foreach (var n in nics)
        { var st = n.GetIPStatistics(); r += st.BytesReceived; s += st.BytesSent; }
        long now = Environment.TickCount64;
        if (at != 0 && now > at)
        {
            double dt = (now - at) / 1000.0;
            Down = Math.Max(0, (r - rx) / dt); Up = Math.Max(0, (s - tx) / dt);
        }
        rx = r; tx = s; at = now;
    }
}

// Per-user display choices, HKCU\Software\TaskbarStats (survives reinstalls; everything shown by default).
static class Settings
{
    const string Key = @"Software\TaskbarStats";
    static readonly Dictionary<string, bool> cache = [];
    public static bool Show(string section)
    {
        if (cache.TryGetValue(section, out bool v)) return v;
        using var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(Key);
        var raw = k?.GetValue("Show" + section);
        return cache[section] = section == "Fps" ? raw is 1 : raw is not 0; // FPS is opt-in: it needs a Windows trace session
    }
    public static void SetShow(string section, bool on)
    {
        using var k = Microsoft.Win32.Registry.CurrentUser.CreateSubKey(Key);
        k.SetValue("Show" + section, on ? 1 : 0);
        cache[section] = on;
    }
    static string? monitor;
    /// <summary>Device name of the display the bar is shown on (e.g. \\.\DISPLAY2); empty = the main display.</summary>
    public static string Monitor
    {
        get
        {
            if (monitor != null) return monitor;
            using var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(Key);
            return monitor = k?.GetValue("Monitor") as string ?? "";
        }
        set
        {
            using var k = Microsoft.Win32.Registry.CurrentUser.CreateSubKey(Key);
            k.SetValue("Monitor", value);
            monitor = value;
        }
    }
}

sealed class StatsBar : Form
{
    volatile Sensors? sensors; // opened on a background thread so the bar appears immediately
    readonly Net net = new();
    readonly Fps fps = new();
    Native.WinEventProc? hookProc;
    nint locHook, fgHook, hookedTray;
    int tickCount;
    readonly Dictionary<(string, int), int> widths = [];
    readonly Batteries batteries = new();
    readonly System.Threading.Timer batteryTimer;
    Font font = null!, iconFont = null!, font3 = null!, iconFont3 = null!;
    int fontDpi, fontH;
    bool can3;
    string fontFamily = "";
    sealed record Span(int Apps, int Tray);
    nint targetBar, layoutFor;
    Rectangle targetBounds;
    volatile Span? layout;
    volatile bool layoutStale = true, scanning;
    long lastScan;
    int shownRows = 2;
    List<string[]> shown = [];           // the columns that fit, and the gap between them
    int gapUsed = 18;
    readonly ToolTip tip = new();
    readonly NotifyIcon tray;
    readonly Graphics measure = Graphics.FromImage(new Bitmap(1, 1));
    readonly StringFormat typo = (StringFormat)StringFormat.GenericTypographic.Clone();
    Color fg = Color.White;
    bool light;
    bool dirty = true;
    Rectangle drawn;
    Point placedAt;
    // text column = [top, bottom, widest top, widest bottom]; widest values keep the bar from jittering
    sealed record Col(int Prio, string[] Two, string[]? Three, bool Skip3);
    List<Col> cols = [];
    // Segoe Fluent Icons code points: keyboard, mouse, headphones, battery
    static string Glyph(string kind) => ((char)(kind switch { "Keyboard" => 0xE765, "Mouse" => 0xE962, "Headset" => 0xE7F6, _ => 0xE83F })).ToString();

    static readonly (string key, string label)[] Sections =
    [
        ("Cpu", "CPU (temperature, usage)"), ("Gpu", "GPU (temperature, usage)"), ("Net", "Download / upload"),
        ("Ram", "RAM"), ("Fps", "FPS (average, 1% low)"), ("Power", "Power (CPU / GPU watts)"), ("Batteries", "Device batteries (mouse, keyboard, ...)"),
    ];

    public StatsBar()
    {
        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false;
        TopMost = true;
        StartPosition = FormStartPosition.Manual;
        fontFamily = FontFamily.Families.Any(f => f.Name == "Segoe UI Variable Small") ? "Segoe UI Variable Small" : "Segoe UI";
        EnsureFonts(DeviceDpi, 48);
        typo.FormatFlags |= StringFormatFlags.MeasureTrailingSpaces | StringFormatFlags.NoWrap;

        var menu = new ContextMenuStrip();
        var startup = new ToolStripMenuItem("Start with Windows") { CheckOnClick = true, Enabled = Installer.IsInstalledCopy };
        startup.Checked = Installer.IsInstalledCopy && Installer.StartWithWindows;
        startup.CheckedChanged += (_, _) =>
        {
            try { Installer.StartWithWindows = startup.Checked; }
            catch (Exception e) { MessageBox.Show(e.Message, "TaskbarStats"); }
        };
        var show = new ToolStripMenuItem("Show");
        foreach (var (key, label) in Sections)
        {
            var item = new ToolStripMenuItem(label) { CheckOnClick = true, Checked = Settings.Show(key) };
            item.CheckedChanged += (_, _) => { Settings.SetShow(key, item.Checked); Tick(); };
            show.DropDownItems.Add(item);
        }
        // keep the submenu open so several items can be toggled in a row
        show.DropDown.Closing += (_, e) => e.Cancel = e.CloseReason == ToolStripDropDownCloseReason.ItemClicked;
        var display = new ToolStripMenuItem("Display");
        display.DropDownOpening += (_, _) => FillDisplayMenu(display);
        FillDisplayMenu(display);
        menu.Items.Add(show);
        menu.Items.Add(display);
        menu.Items.Add(startup);
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Exit", null, (_, _) => Close());
        // menu lives only on the tray icon (^ overflow); right-clicking the stats on the taskbar does nothing
        Icon = Icon.ExtractAssociatedIcon(Environment.ProcessPath!);
        tray = new NotifyIcon { Icon = Icon, Text = "TaskbarStats", ContextMenuStrip = menu, Visible = true };

        batteryTimer = new System.Threading.Timer(_ => batteries.Poll(), null, 0, 60_000);
        Task.Run(() =>
        {
            try { sensors = new Sensors(); } catch { return; }
            try { BeginInvoke(Tick); } catch { }
        });
        ReadTheme();
        var t = new System.Windows.Forms.Timer { Interval = 1000 };
        t.Tick += (_, _) => Tick();
        t.Start();
        // no fast timer: the taskbar tells us when it moves (auto-hide slide, resize, new monitor) and when focus changes
        hookProc = (_, ev, hwnd, idObject, _, _, _) => { if (ev == Native.EVENT_SYSTEM_FOREGROUND) fps.Foreground(hwnd); if (idObject == 0) { layoutStale = true; Place(); } };
        fgHook = Native.SetWinEventHook(Native.EVENT_SYSTEM_FOREGROUND, Native.EVENT_SYSTEM_FOREGROUND, 0, hookProc, 0, 0, Native.WINEVENT_SKIPOWNPROCESS);
        Microsoft.Win32.SystemEvents.DisplaySettingsChanged += (_, _) => { try { BeginInvoke(() => { RefreshTarget(); layoutStale = true; Place(); }); } catch { } };
        Microsoft.Win32.SystemEvents.UserPreferenceChanged += (_, _) => { try { BeginInvoke(() => { ReadTheme(); dirty = true; Place(); }); } catch { } };
        Tick();
    }

    // same font and size as the Windows 11 taskbar clock ("Small" optical cut of Segoe UI Variable, 12px at 100%),
    // sized for the DPI of the monitor the bar is on
    void EnsureFonts(int dpi, int h)
    {
        if (dpi <= 0 || (dpi == fontDpi && h == fontH)) return;
        fontDpi = dpi; fontH = h;
        float scale = dpi / 96f;
        font?.Dispose(); iconFont?.Dispose(); font3?.Dispose(); iconFont3?.Dispose();
        font = new Font(fontFamily, 12f * scale, GraphicsUnit.Pixel);
        iconFont = new Font("Segoe Fluent Icons", 15f * scale, GraphicsUnit.Pixel);
        // compact 3-row text: the largest size (up to 11 px at 100%) whose three lines fit the taskbar height
        float px = 11f * scale;
        font3 = new Font(fontFamily, px, GraphicsUnit.Pixel);
        while (3 * font3.GetHeight() > h - 2 * scale && px > 6f * scale)
        {
            font3.Dispose(); px -= 0.5f * scale;
            font3 = new Font(fontFamily, px, GraphicsUnit.Pixel);
        }
        can3 = px >= 8f * scale; // smaller than this is unreadable: stay with 2 rows
        iconFont3 = new Font("Segoe Fluent Icons", px * 1.25f, GraphicsUnit.Pixel);
        widths.Clear();
        dirty = true;
    }

    // priority: lower = kept longer when space runs out. two = 2-row lines, three = 3-row lines (null = same as two); skip3 = hidden in 3-row mode
    void Add(int priority, string[] two, string[]? three = null, bool skip3 = false) => cols.Add(new Col(priority, two, three, skip3));

    // one entry per connected display, built each time the submenu opens so it is always current
    void FillDisplayMenu(ToolStripMenuItem display)
    {
        display.DropDownItems.Clear();
        string cur = Settings.Monitor;
        void Option(string text, string device)
        {
            var item = new ToolStripMenuItem(text) { Checked = cur == device };
            item.Click += (_, _) => { Settings.Monitor = device; RefreshTarget(); layoutStale = true; lastScan = 0; Tick(); };
            display.DropDownItems.Add(item);
        }
        Option("Main display", "");
        foreach (var sc in Screen.AllScreens)
        {
            string n = sc.DeviceName.Replace(@"\\.\DISPLAY", "");
            Option($"Display {n}: {sc.Bounds.Width}×{sc.Bounds.Height}{(sc.Primary ? " (main)" : "")}", sc.DeviceName);
        }
    }

    void ReadTheme()
    {
        using var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        light = k?.GetValue("SystemUsesLightTheme") is 1;
        fg = light ? Color.Black : Color.White;
    }

    // (re)hook the taskbar's own thread; explorer restarting gives it a new window
    void WatchTaskbar(nint tray)
    {
        if (tray == hookedTray) return;
        if (locHook != 0) Native.UnhookWinEvent(locHook);
        hookedTray = tray; locHook = 0;
        if (tray == 0) return;
        uint tid = Native.GetWindowThreadProcessId(tray, out uint pid);
        locHook = Native.SetWinEventHook(Native.EVENT_OBJECT_LOCATIONCHANGE, Native.EVENT_OBJECT_LOCATIONCHANGE, 0, hookProc!, pid, tid, Native.WINEVENT_SKIPOWNPROCESS);
    }

    protected override CreateParams CreateParams
    {
        get { var cp = base.CreateParams; cp.ExStyle |= 0x80 /*TOOLWINDOW*/ | 0x08000000 /*NOACTIVATE*/ | 0x80000 /*LAYERED*/; return cp; }
    }

    void Tick()
    {
        var s = sensors ?? Sensors.None;
        s.Configure(Settings.Show("Cpu") || Settings.Show("Power"), Settings.Show("Gpu") || Settings.Show("Power"), Settings.Show("Ram"));
        s.Update();
        net.Update();
        if (Settings.Show("Fps")) fps.Start(); else if (fps.Running) fps.Stop();
        string ram = s.RamUsed is float u && s.RamAvail is float a ? $"{u:0.0} / {u + a:0.0} GB" : "—";
        cols = [];
        RefreshTarget();
        // with 3 rows the watts go under temperature and usage instead of in their own column
        bool fold = Settings.Show("Cpu") && Settings.Show("Gpu") && Settings.Show("Power");
        if (Settings.Show("Cpu")) Add(1, [$"CPU {Fmt.Temp(s.CpuTemp)}", $"CPU {Fmt.Pct(s.CpuLoad)}", "CPU 100°C", "CPU 100%"],
            fold ? [$"CPU {Fmt.Temp(s.CpuTemp)}", $"CPU {Fmt.Pct(s.CpuLoad)}", $"CPU {Fmt.Watt(s.CpuPower)}", "CPU 100°C", "CPU 100%", "CPU 999 W"] : null);
        if (Settings.Show("Gpu")) Add(2, [$"GPU {Fmt.Temp(s.GpuTemp)}", $"GPU {Fmt.Pct(s.GpuLoad)}", "GPU 100°C", "GPU 100%"],
            fold ? [$"GPU {Fmt.Temp(s.GpuTemp)}", $"GPU {Fmt.Pct(s.GpuLoad)}", $"GPU {Fmt.Watt(s.GpuPower)}", "GPU 100°C", "GPU 100%", "GPU 999 W"] : null);
        bool foldRam = Settings.Show("Net") && Settings.Show("Ram"); // 3 rows: RAM % rides under the network speeds
        if (Settings.Show("Net")) Add(3, [$"↓ {Fmt.Speed(net.Down)}", $"↑ {Fmt.Speed(net.Up)}", "↓ 999.9 KB/s", "↑ 999.9 KB/s"],
            foldRam ? [$"↓ {Fmt.Speed(net.Down)}", $"↑ {Fmt.Speed(net.Up)}", $"RAM {Fmt.Pct(s.RamLoad)}", "↓ 999.9 KB/s", "↑ 999.9 KB/s", "RAM 100%"] : null);
        if (Settings.Show("Fps"))
            Add(1, fps.Read() is (int favg, int flow) ? [$"FPS {favg}", $"1% {flow}", "FPS 999", "1% 999"] : ["FPS —", "1% —", "FPS 999", "1% 999"]);
        if (Settings.Show("Ram")) Add(4, [$"RAM {Fmt.Pct(s.RamLoad)}", ram, "RAM 100%", "99.9 / 99.9 GB"], null, skip3: foldRam);
        if (Settings.Show("Power")) Add(5, [$"CPU {Fmt.Watt(s.CpuPower)}", $"GPU {Fmt.Watt(s.GpuPower)}", "CPU 999 W", "GPU 999 W"], null, skip3: fold);
        // one icon + % per device that reported a battery; devices that can't report never appear
        var bats = batteries.Current;
        if (Settings.Show("Batteries")) foreach (var b in bats) Add(6, [Glyph(b.Kind), $"{b.Percent}%"]);

        var tipText = bats.Count > 0 ? string.Join("\n", bats.Select(b => $"{b.Name} ({b.Link})   {b.Percent}%")) : "TaskbarStats";
        if (s.CpuTemp == null) tipText += "\nCPU temp / watts unavailable (PawnIO driver not loaded)";
        if (Settings.Show("Fps") && fps.Failed) tipText += "\nFPS unavailable (could not start the Windows event trace)";
        if (tip.GetToolTip(this) != tipText) tip.SetToolTip(this, tipText);

        // text colour follows the taskbar theme (white on dark, black on light); the event misses nothing important, this is a backstop
        tickCount++;
        // On CPUs with a large cache the runtime lets tens of MB of short-lived garbage (and the handles held by unreleased GDI / COM
        // wrappers) pile up before its first collection, so memory and handle counts crept up for minutes. A young-generation
        // collection takes about a millisecond here and a full one every minute releases what survived it, keeping both flat.
        if (tickCount % 15 == 0) GC.Collect(0);
        if (tickCount % 60 == 0) GC.Collect(2, GCCollectionMode.Forced, true, false); // handles on wrappers that outlived a young collection
        if (tickCount % 10 == 0) ReadTheme();
        if (tickCount % 30 == 0) layoutStale = true; // backstop: the event hooks catch nearly every taskbar change
        dirty = true;
        Place();
    }

    // Which taskbar the bar lives on: the main one, or the one on the display chosen in the menu (falls back to main if that display
    // is gone or has no taskbar).
    void RefreshTarget()
    {
        var main = Native.FindWindow("Shell_TrayWnd", null);
        string want = Settings.Monitor;
        nint pick = main;
        if (want != "" && (main == 0 || Screen.FromHandle(main).DeviceName != want))
        {
            nint s = 0;
            while ((s = Native.FindWindowEx(0, s, "Shell_SecondaryTrayWnd", null)) != 0)
                if (Screen.FromHandle(s).DeviceName == want) { pick = s; break; }
        }
        targetBar = pick;
        targetBounds = pick != 0 ? Screen.FromHandle(pick).Bounds : Rectangle.Empty;
    }

    // Fullscreen means the window in front covers the whole monitor the bar is on. (QUNS_BUSY is also reported while a fullscreen app
    // merely exists in the background, so exclusive fullscreen / presentation mode only count when that window is on this monitor.)
    static bool ForegroundFullscreenOn(Rectangle b)
    {
        var fg = Native.GetForegroundWindow();
        if (fg == 0) return false;
        var cls = new System.Text.StringBuilder(64);
        Native.GetClassName(fg, cls, 64);
        if (cls.ToString() is "Progman" or "WorkerW" or "Shell_TrayWnd" or "Shell_SecondaryTrayWnd") return false; // these fill the screen too
        if (!Native.GetWindowRect(fg, out var r)) return false;
        if (r.Left <= b.Left && r.Top <= b.Top && r.Right >= b.Right && r.Bottom >= b.Bottom) return true;
        return Native.SHQueryUserNotificationState(out int q) == 0 && (q is 3 or 4) && b.Contains((r.Left + r.Right) / 2, (r.Top + r.Bottom) / 2);
    }

    // scale a design-time pixel value to the DPI of the monitor the bar is on
    int G(int v) => (int)Math.Round(v * fontDpi / 96.0);
    static readonly int[] Gaps = [18, 12, 8];

    // What to draw for a layout: 3-row mode folds the watts under CPU / GPU, so the separate power column disappears
    List<string[]> Items(int rows, IEnumerable<int> which) =>
        which.Where(i => rows == 2 || !cols[i].Skip3).Select(i => rows == 3 ? cols[i].Three ?? cols[i].Two : cols[i].Two).ToList();

    // Picks the roomiest layout that still shows everything: 2 rows at full size, then 3 rows in a smaller font, each with the gaps
    // tightened as far as needed. Only when even that doesn't fit are the least important columns dropped (from the denser layout).
    (List<string[]> list, int gap, int rows, int width) Fit(int avail)
    {
        var all = Enumerable.Range(0, cols.Count).ToList();
        foreach (int rows in can3 ? new[] { 2, 3 } : new[] { 2 })
        {
            var list = Items(rows, all);
            foreach (int g in Gaps)
            {
                int w = DrawColumns(null, 0, list, G(g), rows);
                if (w <= avail) return (list, G(g), rows, w);
            }
        }
        int dense = can3 ? 3 : 2;
        var keep = new List<int>(all);
        foreach (int drop in all.OrderByDescending(i => cols[i].Prio).ThenByDescending(i => i))
        {
            keep.Remove(drop);
            if (keep.Count == 0) break;
            var list = Items(dense, keep);
            int w = DrawColumns(null, 0, list, G(8), dense);
            if (w <= avail) return (list, G(8), dense, w);
        }
        return ([], G(8), 2, 0);
    }

    // Reads the taskbar's real layout in the background; Place() runs again when the answer arrives.
    void RequestScan(nint bar)
    {
        if (scanning || Environment.TickCount64 - lastScan < 1500) return;
        scanning = true; layoutStale = false; lastScan = Environment.TickCount64;
        Task.Run(() =>
        {
            var m = TaskbarLayout.Measure(bar);
            var next = m is { } v ? new Span(v.appsRight, v.trayLeft) : null;
            bool same = layoutFor == bar && layout?.Apps == next?.Apps && layout?.Tray == next?.Tray;
            layoutFor = bar; layout = next;
            scanning = false;
            if (!same) try { BeginInvoke(() => { dirty = true; Place(); }); } catch { }
        });
    }

    void Place()
    {
        var bar = targetBar;
        if (bar == 0 || !Native.IsWindow(bar)) { RefreshTarget(); bar = targetBar; }
        if (bar == 0 || !Native.GetWindowRect(bar, out var tb)) return;
        WatchTaskbar(bar);
        EnsureFonts((int)Native.GetDpiForWindow(bar), tb.Bottom - tb.Top);
        // an auto-hide taskbar parks itself almost fully below its screen
        bool taskbarHidden = tb.Top >= targetBounds.Bottom - 4;
        bool fullscreen = ForegroundFullscreenOn(targetBounds);
        fps.SetPaused(taskbarHidden || fullscreen); // nobody can see the numbers then, so the trace stops delivering events
        if (taskbarHidden || fullscreen || cols.Count == 0) { if (Visible) Hide(); return; }
        if (layoutStale || layoutFor != bar) RequestScan(bar);

        // free space = between the taskbar's last button and its tray (read via UI Automation); otherwise just left of the tray
        int trayLeft, appsRight;
        if (layoutFor == bar && layout is { } l) { trayLeft = l.Tray; appsRight = l.Apps; }
        else
        {
            var notify = Native.FindWindowEx(bar, 0, "TrayNotifyWnd", null);
            trayLeft = notify != 0 && Native.GetWindowRect(notify, out var nr) && nr.Right > nr.Left ? nr.Left : tb.Right - G(300);
            appsRight = tb.Left;
        }
        int margin = G(8), h = tb.Bottom - tb.Top;
        var (list, gap, rows, w) = Fit(trayLeft - appsRight - 2 * margin);
        if (list.Count == 0) { if (Visible) Hide(); return; }
        if (!Visible) Show();
        if (rows != shownRows) dirty = true;
        shown = list; gapUsed = gap; shownRows = rows;
        var r = new Rectangle(trayLeft - w - margin, tb.Top, w, h);
        if (dirty || r.Size != drawn.Size) Render(r);
        if (r.Location != placedAt)
        {
            Native.SetWindowPos(Handle, 0, r.X, r.Y, 0, 0, Native.SWP_NOSIZE | Native.SWP_NOACTIVATE | Native.SWP_NOZORDER);
            placedAt = r.Location;
        }
        // Sit directly above the taskbar rather than at the very top. Pinning ourselves to the top fights every other topmost
        // window (a dimming overlay, say): each side keeps reclaiming the top and both flicker. The z-order is only touched
        // when something has come between us and the taskbar (e.g. a click on the taskbar raised it above us).
        var above = Native.GetWindow(bar, 3);
        if (above != Handle)
            Native.SetWindowPos(Handle, above == 0 ? Native.HWND_TOPMOST : above, 0, 0, 0, 0, Native.SWP_NOMOVE | Native.SWP_NOSIZE | Native.SWP_NOACTIVATE);
    }

    // Draws into a transparent bitmap and hands it to Windows with per-pixel alpha, so text stays smooth on any background.
    void Render(Rectangle r)
    {
        using var bmp = new Bitmap(r.Width, r.Height, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit; // grayscale, like the taskbar clock
            g.TextContrast = 0; // fuller strokes; side-by-side with the clock this matched its weight best
            DrawColumns(g, r.Height, shown, gapUsed, shownRows);
        }
        nint screen = Native.GetDC(0), mem = Native.CreateCompatibleDC(screen), hbmp = bmp.GetHbitmap(Color.FromArgb(0)), old = Native.SelectObject(mem, hbmp);
        try
        {
            var pos = new Native.POINT { X = r.X, Y = r.Y };
            var size = new Native.SIZE { W = r.Width, H = r.Height };
            var src = new Native.POINT();
            var blend = new Native.BLENDFUNCTION { SourceConstantAlpha = 255, AlphaFormat = 1 /*AC_SRC_ALPHA*/ };
            Native.UpdateLayeredWindow(Handle, screen, ref pos, ref size, mem, ref src, 0, ref blend, 2 /*ULW_ALPHA*/);
        }
        finally
        {
            Native.SelectObject(mem, old);
            Native.DeleteObject(hbmp);
            Native.DeleteDC(mem);
            Native.ReleaseDC(0, screen);
        }
        drawn = r;
        placedAt = r.Location;
        dirty = false;
    }

    int TextWidth(string s, Font f)
    {
        var key = (s, f == font ? 0 : f == iconFont ? 1 : f == font3 ? 2 : 3);
        if (widths.TryGetValue(key, out int w)) return w;
        if (widths.Count > 512) widths.Clear();
        return widths[key] = (int)Math.Ceiling(measure.MeasureString(s, f, PointF.Empty, typo).Width);
    }

    // Measures (g == null) or draws all columns; returns total width. rows = 2 (roomy) or 3 (compact: smaller font, three lines).
    int DrawColumns(Graphics? g, int h, List<string[]> list, int gap, int rows)
    {
        var f = rows == 3 ? font3 : font;
        var icon = rows == 3 ? iconFont3 : iconFont;
        int x = 4, lh = (int)Math.Ceiling(f.GetHeight());
        using var brush = new SolidBrush(fg);
        foreach (var c in list)
        {
            if (c.Length == 2) // battery: icon + %
            {
                int iw = TextWidth(c[0], icon), tw = TextWidth("100%", f);
                if (g != null)
                {
                    g.DrawString(c[0], icon, brush, x, (h - icon.GetHeight()) / 2, typo);
                    g.DrawString(c[1], f, brush, x + iw + 6, (h - lh) / 2f, typo);
                }
                x += iw + 6 + tw + gap;
                continue;
            }
            int w = c.Max(t => TextWidth(t, f)); // lines of 3-row columns are [l1, l2, l3, widest l1, l2, l3]; 2-row: [l1, l2, widest l1, l2]
            if (g != null)
            {
                if (c.Length == 6) { float y0 = (h - 3 * lh) / 2f; for (int i = 0; i < 3; i++) g.DrawString(c[i], f, brush, x, y0 + i * lh, typo); }
                else { g.DrawString(c[0], f, brush, x, h / 2f - lh, typo); g.DrawString(c[1], f, brush, x, h / 2f, typo); }
            }
            x += w + gap;
        }
        return Math.Max(1, x - gap + 4);
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        batteryTimer.Dispose();
        if (locHook != 0) Native.UnhookWinEvent(locHook);
        if (fgHook != 0) Native.UnhookWinEvent(fgHook);
        tray.Dispose(); // otherwise a dead icon lingers in the tray until hovered
        sensors?.Close();
        fps.Dispose();
        base.OnFormClosed(e);
    }
}

