using System.Diagnostics;
using System.Runtime.InteropServices;

// Average FPS and 1% low of the foreground app, from the DXGI "Present" events Windows already emits (the source PresentMon uses).
// Built to cost nothing when idle: no session exists unless the FPS stat is switched on, and the provider is filtered to the one
// foreground process in the app that emits the events, so nothing is delivered from any other process. The trace thread sleeps in
// the kernel between buffer flushes (1 s). Offsets below were checked against the Windows SDK headers (x64).
sealed class Fps : IDisposable
{
    static readonly Guid Dxgi = new("CA11C036-0102-4A2D-A6AD-F03CFED5D3C9");
    const string Session = "TaskbarStatsFps";
    const int PresentStart = 42;
    const double WindowSeconds = 10, StaleSeconds = 2;

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode)] static extern uint StartTraceW(out ulong h, string name, nint props);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode)] static extern uint ControlTraceW(ulong h, string name, nint props, uint code);
    [DllImport("advapi32.dll")] static extern uint EnableTraceEx2(ulong h, ref Guid provider, uint control, byte level, ulong any, ulong all, uint timeout, ref EnableParams p);
    [DllImport("advapi32.dll")] static extern ulong OpenTraceW(nint logfile);
    [DllImport("advapi32.dll")] static extern uint ProcessTrace(ulong[] handles, uint count, nint start, nint end);
    [DllImport("advapi32.dll")] static extern uint CloseTrace(ulong h);
    [DllImport("user32.dll")] static extern nint GetForegroundWindow();

    [StructLayout(LayoutKind.Sequential)] struct EnableParams { public uint Version, EnableProperty, ControlFlags; public Guid SourceId; public nint Filter; public uint FilterCount; }
    [StructLayout(LayoutKind.Sequential)] struct FilterDesc { public ulong Ptr; public uint Size, Type; }
    delegate void RecordCallback(nint record);

    readonly object gate = new();
    readonly long[] ring = new long[1 << 14]; // present timestamps (QPC ticks), newest overwrites oldest
    int head, filled;
    ulong session, trace;
    Thread? thread;
    RecordCallback? callback;
    nint nameMem, logfile;
    uint target;      // pid whose frames we count (0 = none)
    bool paused;      // true while the bar isn't visible: nobody can see the numbers, so stop the event flow
    uint ownPid = (uint)Environment.ProcessId, shellPid;
    public uint Target => target;
    public bool Failed { get; private set; }
    public bool Running => session != 0;

    public void Start()
    {
        if (Running || Failed) return;
        nint props = 0;
        try
        {
            props = Props();
            uint rc = StartTraceW(out session, Session, props);
            if (rc == 183) // a session left behind by a crashed run
            {
                ControlTraceW(0, Session, props, 1);
                Marshal.FreeHGlobal(props); props = Props();
                rc = StartTraceW(out session, Session, props);
            }
            if (rc != 0) { session = 0; Failed = true; return; }

            callback = OnRecord;
            nameMem = Marshal.StringToHGlobalUni(Session);
            logfile = Marshal.AllocHGlobal(448);
            for (int i = 0; i < 448; i += 8) Marshal.WriteInt64(logfile, i, 0);
            Marshal.WriteIntPtr(logfile, 8, nameMem);                                      // LoggerName
            Marshal.WriteInt32(logfile, 28, 0x10000100);                                   // REAL_TIME | EVENT_RECORD
            Marshal.WriteIntPtr(logfile, 424, Marshal.GetFunctionPointerForDelegate(callback)); // EventRecordCallback
            trace = OpenTraceW(logfile);
            if (trace == ulong.MaxValue) { trace = 0; Stop(); Failed = true; return; }
            thread = new Thread(() => ProcessTrace([trace], 1, 0, 0)) { IsBackground = true, Name = "FpsTrace", Priority = ThreadPriority.BelowNormal };
            thread.Start();
            lock (gate) { head = filled = 0; }
            Foreground(GetForegroundWindow());
        }
        catch { Stop(); Failed = true; }
        finally { if (props != 0) Marshal.FreeHGlobal(props); }
    }

    public void Stop()
    {
        if (session != 0)
        {
            var p = Props();
            ControlTraceW(session, null!, p, 1); // ends the session; ProcessTrace then returns
            Marshal.FreeHGlobal(p);
        }
        if (trace != 0) CloseTrace(trace);
        session = trace = 0;
        thread?.Join(2000); thread = null;
        if (nameMem != 0) { Marshal.FreeHGlobal(nameMem); nameMem = 0; }
        if (logfile != 0) { Marshal.FreeHGlobal(logfile); logfile = 0; }
        lock (gate) { head = filled = 0; }
    }

    // EVENT_TRACE_PROPERTIES + room for the logger name; real-time, QPC timestamps, tiny buffers flushed every second
    static nint Props()
    {
        int size = 120 + (Session.Length + 1) * 2;
        nint p = Marshal.AllocHGlobal(size);
        for (int i = 0; i < size; i++) Marshal.WriteByte(p, i, 0);
        Marshal.WriteInt32(p, 0, size);          // Wnode.BufferSize
        Marshal.WriteInt32(p, 40, 1);            // Wnode.ClientContext = QPC
        Marshal.WriteInt32(p, 44, 0x00020000);   // WNODE_FLAG_TRACED_GUID
        Marshal.WriteInt32(p, 48, 16);           // BufferSize (KB)
        Marshal.WriteInt32(p, 52, 2);            // MinimumBuffers
        Marshal.WriteInt32(p, 56, 4);            // MaximumBuffers
        Marshal.WriteInt32(p, 64, 0x100);        // EVENT_TRACE_REAL_TIME_MODE
        Marshal.WriteInt32(p, 68, 1);            // FlushTimer (s)
        Marshal.WriteInt32(p, 116, 120);         // LoggerNameOffset
        return p;
    }

    void OnRecord(nint rec)
    {
        if (Marshal.ReadInt16(rec, 40) != PresentStart || (uint)Marshal.ReadInt32(rec, 12) != target) return;
        long ts = Marshal.ReadInt64(rec, 16);
        lock (gate) { ring[head] = ts; head = (head + 1) & (ring.Length - 1); if (filled < ring.Length) filled++; }
    }

    // called when the foreground window changes (the bar already listens for that)
    public void Foreground(nint hwnd)
    {
        if (!Running) return;
        uint pid = 0;
        if (hwnd != 0) Native.GetWindowThreadProcessId(hwnd, out pid);
        if (shellPid == 0) { var tray = Native.FindWindow("Shell_TrayWnd", null); if (tray != 0) Native.GetWindowThreadProcessId(tray, out shellPid); }
        if (pid == ownPid || pid == shellPid) pid = 0; // desktop, taskbar and this app aren't games
        if (pid == target) return;
        target = pid;
        lock (gate) { head = filled = 0; }
        Apply();
    }

    public void ForceTarget(uint pid) { target = pid; Apply(); } // tests only

    public void SetPaused(bool value)
    {
        if (paused == value) return;
        paused = value;
        Apply();
    }

    // (Re)points the provider at the current foreground process, or switches it off
    void Apply()
    {
        if (!Running) return;
        var provider = Dxgi;
        var p = new EnableParams { Version = 2 };
        if (target == 0 || paused)
        {
            EnableTraceEx2(session, ref provider, 0, 4, 0, 0, 0, ref p); // EVENT_CONTROL_CODE_DISABLE_PROVIDER
            return;
        }
        nint pidMem = Marshal.AllocHGlobal(4), descMem = Marshal.AllocHGlobal(16);
        try
        {
            Marshal.WriteInt32(pidMem, (int)target);
            Marshal.WriteInt64(descMem, 0, pidMem);
            Marshal.WriteInt32(descMem, 8, 4);
            Marshal.WriteInt32(descMem, 12, unchecked((int)0x80000004)); // EVENT_FILTER_TYPE_PID
            p.Filter = descMem; p.FilterCount = 1;
            EnableTraceEx2(session, ref provider, 1, 4, 0, 0, 0, ref p); // ENABLE_PROVIDER (re-enabling replaces the filter)
        }
        finally { Marshal.FreeHGlobal(pidMem); Marshal.FreeHGlobal(descMem); }
    }

    /// <summary>(average fps, 1% low fps) over the last 10 s of frames, or null when nothing is being presented.</summary>
    public (int avg, int low)? Read()
    {
        if (!Running) return null;
        long[] copy;
        lock (gate)
        {
            if (filled < 10) return null;
            copy = new long[filled];
            int start = (head - filled) & (ring.Length - 1);
            for (int i = 0; i < filled; i++) copy[i] = ring[(start + i) & (ring.Length - 1)];
        }
        double freq = Stopwatch.Frequency;
        long last = copy[^1];
        if ((Stopwatch.GetTimestamp() - last) / freq > StaleSeconds) return null; // game stopped presenting (paused, alt-tabbed)
        int first = copy.Length;
        while (first > 0 && (last - copy[first - 1]) / freq <= WindowSeconds) first--;
        var t = new double[copy.Length - first];
        for (int i = 0; i < t.Length; i++) t[i] = copy[first + i] / freq;
        return Compute(t);
    }

    /// <summary>Pure maths on frame timestamps (seconds). 1% low = average fps of the slowest 1% of frames.</summary>
    public static (int avg, int low)? Compute(ReadOnlySpan<double> t)
    {
        if (t.Length < 10) return null;
        double span = t[^1] - t[0];
        if (span <= 0) return null;
        var d = new double[t.Length - 1];
        for (int i = 1; i < t.Length; i++) d[i - 1] = t[i] - t[i - 1];
        Array.Sort(d);
        int k = Math.Max(1, (int)Math.Ceiling(d.Length * 0.01));
        double worst = 0;
        for (int i = d.Length - k; i < d.Length; i++) worst += d[i];
        return ((int)Math.Round(d.Length / span), worst > 0 ? (int)Math.Round(k / worst) : 0);
    }

    public void Dispose() => Stop();
}
