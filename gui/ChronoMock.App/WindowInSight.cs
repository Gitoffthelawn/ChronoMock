using System.Windows;

namespace ChronoMock.App;

/// <summary>Bringing a window that waits minimized back to where somebody can read what it has to say.</summary>
internal static class WindowInSight
{
    /// <summary>Open the window when it is minimized and make it the active one. True when it was minimized.</summary>
    internal static bool BringUp(this Window window)
    {
        var wasMinimized = window.WindowState == WindowState.Minimized;
        if (wasMinimized)
        {
            window.WindowState = WindowState.Normal;
        }

        window.Activate();
        return wasMinimized;
    }
}
