using System.Runtime.InteropServices;
using System.Windows;

namespace ChronoMock.App.Settings;

/// <summary>Where a window opens: its size and its top left corner.</summary>
internal sealed record WindowSpot(Size Size, Point Corner);

/// <summary>Whether a remembered place can be used again. Screens come and go between two runs, and a window
/// opened where a screen used to be is running with nothing to show for it.</summary>
internal static class WindowPlaces
{
    /// <summary>The strip at the top of a window that a hand can take it by.</summary>
    private const double GripHeight = 32;

    /// <summary>How much of that strip has to be on a screen for the window to be reachable.</summary>
    private const double GripWidth = 120;

    /// <summary>
    /// The spot for a window closed at <paramref name="last"/>, or null when what was remembered is no size at
    /// all. The size never exceeds the screen it opens on and never goes under <paramref name="smallest"/>. A
    /// place that cannot be reached any more gives way to the middle of the primary screen, worked out here:
    /// left to itself, WPF centres a window on whichever screen the mouse is on.
    /// </summary>
    /// <param name="last">What was remembered.</param>
    /// <param name="smallest">The window's minimum size.</param>
    /// <param name="workAreas">The screens without their taskbars, the primary one first.</param>
    internal static WindowSpot? Fit(WindowPlacement last, Size smallest, IReadOnlyList<Rect> workAreas)
    {
        if (!(double.IsFinite(last.Left) && double.IsFinite(last.Top)
                && double.IsFinite(last.Width) && double.IsFinite(last.Height)
                && last.Width > 0 && last.Height > 0)
            || workAreas.Count == 0)
        {
            return null;
        }

        // Asked of the size the window will have, not of the one it had: made narrower to fit the screen, it
        // keeps its left edge, and what leaves the screen can be the very end it was to be taken by.
        var corner = new Point(last.Left, last.Top);
        var reachable = workAreas
            .Select(area => (Size: SizeOn(area), Area: area))
            .Select(s => (s.Size, Seen: Rect.Intersect(s.Area, new Rect(corner, new Size(s.Size.Width, GripHeight)))))
            .Where(s => !s.Seen.IsEmpty && s.Seen.Width >= GripWidth && s.Seen.Height >= GripHeight / 2)
            .OrderByDescending(s => s.Seen.Width)
            .Select(s => new WindowSpot(s.Size, corner))
            .FirstOrDefault();
        return reachable ?? InTheMiddleOf(workAreas[0], SizeOn(workAreas[0]));

        Size SizeOn(Rect area) => new(
            Math.Max(smallest.Width, Math.Min(last.Width, area.Width)),
            Math.Max(smallest.Height, Math.Min(last.Height, area.Height)));
    }

    /// <summary>The middle of a screen, or its top left corner for a window larger than the screen, so its title
    /// bar is always on it.</summary>
    private static WindowSpot InTheMiddleOf(Rect area, Size size) => new(size, new Point(
        area.Left + Math.Max(0, (area.Width - size.Width) / 2),
        area.Top + Math.Max(0, (area.Height - size.Height) / 2)));

    /// <summary>
    /// The screens without their taskbars, the primary one first, in WPF units. Asked of Windows directly: WPF
    /// itself knows the primary screen and the rectangle around all of them, and that rectangle has corners
    /// no screen covers as soon as two screens differ in size.
    /// </summary>
    internal static IReadOnlyList<Rect> WorkAreas()
    {
        // One scale for every screen, because the application is DPI-aware per system, not per screen.
        var scale = GetDpiForSystem() / 96.0;
        var found = new List<(bool Primary, Rect Area)>();
        EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, (monitor, _, _, _) =>
        {
            var info = new MonitorInfo { Size = Marshal.SizeOf<MonitorInfo>() };
            if (GetMonitorInfo(monitor, ref info))
            {
                var work = info.Work;
                found.Add((
                    (info.Flags & PrimaryMonitor) != 0,
                    new Rect(
                        new Point(work.Left / scale, work.Top / scale),
                        new Point(work.Right / scale, work.Bottom / scale))));
            }

            return true;
        }, IntPtr.Zero);
        return [.. found.OrderByDescending(s => s.Primary).Select(s => s.Area)];
    }

    private const int PrimaryMonitor = 1;

    [StructLayout(LayoutKind.Sequential)]
    private struct PixelRect
    {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    /// <summary>What is read of MONITORINFO: its own size, the screen less its taskbar, and whether it is the
    /// primary one. The whole screen stands between the first two and nothing here asks for it.</summary>
    [StructLayout(LayoutKind.Explicit, Size = 40)]
    private struct MonitorInfo
    {
        [FieldOffset(0)] public int Size;
        [FieldOffset(20)] public PixelRect Work;
        [FieldOffset(36)] public int Flags;
    }

    private delegate bool OnMonitor(IntPtr monitor, IntPtr context, IntPtr clip, IntPtr data);

    [DllImport("user32.dll")]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumDisplayMonitors(IntPtr context, IntPtr clip, OnMonitor found, IntPtr data);

    [DllImport("user32.dll", EntryPoint = "GetMonitorInfoW")]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetMonitorInfo(IntPtr monitor, ref MonitorInfo info);

    [DllImport("user32.dll")]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint GetDpiForSystem();
}
