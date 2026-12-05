using System.Runtime.InteropServices;

// Where the taskbar's own buttons end and its system tray begins, read through UI Automation (the Windows 11 taskbar is XAML, so its
// buttons aren't windows). One cached query per scan: the whole tree comes back in a single round trip. Scans run off the UI thread
// and only when the taskbar may have changed, so the bar can sit in exactly the free space between the two on any monitor.
static class TaskbarLayout
{
    const int BoundingRectangle = 30001, ClassName = 30012, ScopeDescendants = 4;
    static IUIAutomation? ui;
    static IUIAutomationCacheRequest? request;
    static IUIAutomationCondition? everything;

    /// <summary>Screen x where the last app button ends, and where the tray starts, for one taskbar window; null if it can't be read.</summary>
    public static (int appsRight, int trayLeft)? Measure(nint bar)
    {
        try
        {
            ui ??= (IUIAutomation)new CUIAutomation();
            if (request == null) { ui.CreateCacheRequest(out request); request!.AddProperty(BoundingRectangle); request.AddProperty(ClassName); }
            if (everything == null) ui.CreateTrueCondition(out everything);
            if (ui.ElementFromHandle(bar, out var root) != 0 || root == null) return null;
            if (root.FindAllBuildCache(ScopeDescendants, everything!, request!, out var all) != 0 || all == null) return null;

            all.get_Length(out int n);
            double apps = double.MinValue, tray = double.MaxValue;
            for (int i = 0; i < n; i++)
            {
                all.GetElement(i, out var el);
                el.GetCachedPropertyValue(ClassName, out var cls);
                el.GetCachedPropertyValue(BoundingRectangle, out var box);
                if (cls is not string c || box is not double[] { Length: 4 } r || r[2] <= 0) continue; // left, top, width, height
                if (c.StartsWith("SystemTray.")) tray = Math.Min(tray, r[0]);
                else if (c == "ToggleButton" || (c.StartsWith("Taskbar.") && c != "Taskbar.TaskbarFrameAutomationPeer")) apps = Math.Max(apps, r[0] + r[2]); // Start, search, widgets, app buttons
            }
            if (apps == double.MinValue || tray == double.MaxValue) return null;
            return ((int)Math.Ceiling(apps), (int)Math.Floor(tray));
        }
        catch { ui = null; request = null; everything = null; return null; } // explorer restarted or UIA unavailable: start clean next time
    }

    [ComImport, Guid("FF48DBA4-60EF-4201-AA87-54103EEF594E")] class CUIAutomation { }

    // Only the slots that are called have real signatures; the rest just keep the v-table order right.
    [ComImport, Guid("30CBE57D-D9D0-452A-AB13-7AC5AC4825EE"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IUIAutomation
    {
        void s0(); void s1(); void s2();
        [PreserveSig] int ElementFromHandle(nint hwnd, out IUIAutomationElement? element);
        void s4(); void s5(); void s6(); void s7(); void s8(); void s9(); void s10(); void s11(); void s12(); void s13(); void s14(); void s15(); void s16();
        [PreserveSig] int CreateCacheRequest(out IUIAutomationCacheRequest? request);
        [PreserveSig] int CreateTrueCondition(out IUIAutomationCondition? condition);
    }

    [ComImport, Guid("D22108AA-8AC5-49A5-837B-37BBB3D7591E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IUIAutomationElement
    {
        void s0(); void s1(); void s2(); void s3(); void s4();
        [PreserveSig] int FindAllBuildCache(int scope, IUIAutomationCondition condition, IUIAutomationCacheRequest request, out IUIAutomationElementArray? found);
        void s6(); void s7(); void s8();
        [PreserveSig] int GetCachedPropertyValue(int propertyId, [MarshalAs(UnmanagedType.Struct)] out object value);
    }

    [ComImport, Guid("B32A92B5-BC25-4078-9C08-D7EE95C48E03"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IUIAutomationCacheRequest { [PreserveSig] int AddProperty(int propertyId); }

    [ComImport, Guid("14314595-B4BC-4055-95F2-58F2E42C9855"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IUIAutomationElementArray
    {
        [PreserveSig] int get_Length(out int length);
        [PreserveSig] int GetElement(int index, out IUIAutomationElement element);
    }

    [ComImport, Guid("352FFBA8-0973-437C-A61F-F64CAFD81DF9"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IUIAutomationCondition { }
}
