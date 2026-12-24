using System.Windows;
using System.Windows.Threading;

namespace ChronoMock.App;

/// <summary>
/// Carries out a session asked for on the command line (<see cref="LaunchRequest"/>), which is what a double click
/// on a session shortcut does: the form is filled, the session starts, and a window that was asked to keep out
/// of the way closes once there is nothing to say. This is the one way a session starts without a press of
/// Start, and the press was the double click on something somebody made for that purpose (rule 7).
/// </summary>
internal sealed class RequestedRun(Window window, SessionViewModel session, IShellInteraction shell)
{
    /// <summary>
    /// Show the window - minimized when the request says so - and start once it has been drawn, so whatever
    /// there is to refuse stands on it. Queued below drawing rather than hung on ContentRendered, which is about
    /// a picture that a minimized window does not have.
    /// </summary>
    internal void Show(LaunchRequest request)
    {
        if (request.Background)
        {
            StartMinimized();
        }

        window.Show();
        // Through the dispatcher's own delegate, so a fault reaches its net at once and not a task's finalizer.
        window.Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle, new Action(async () => await RunAsync(request)));
    }

    /// <summary>Fill the form, start, and see to the window when the session is over.</summary>
    internal async Task RunAsync(LaunchRequest request)
    {
        if (await session.Commands.Requests.FillAsync(request) is { } refusal)
        {
            BringUp();
            shell.Tell(DroppedTarget.TitleFor(refusal.Key), refusal.Key, refusal.Detail);
            return;
        }

        await session.StartAsync();

        // A window somebody opened meanwhile is being looked at, and one they are closing is on its way out.
        if (!request.Background || window.WindowState != WindowState.Minimized || session.IsClosing)
        {
            return;
        }

        if (session.EndedWithNothingToSay)
        {
            window.Close();
        }
        else
        {
            BringUp();
        }
    }

    /// <summary>
    /// Minimized from the first moment. Opened later - from the taskbar or by <see cref="BringUp"/> - the window
    /// takes the state it would have opened in, which Windows does not know: it never saw it.
    /// </summary>
    private void StartMinimized()
    {
        var asItWouldOpen = window.WindowState;
        window.WindowState = WindowState.Minimized;
        window.StateChanged += Opened;

        void Opened(object? sender, EventArgs e)
        {
            if (window.WindowState == WindowState.Minimized)
            {
                return;
            }

            window.StateChanged -= Opened;
            window.WindowState = asItWouldOpen;
        }
    }

    private void BringUp()
    {
        if (window.WindowState == WindowState.Minimized)
        {
            window.WindowState = WindowState.Normal;
        }

        window.Activate();
    }
}
