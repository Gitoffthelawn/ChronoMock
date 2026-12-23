using System.Windows;
using System.Windows.Threading;
using ChronoMock.App.Localization;

namespace ChronoMock.App.Tests;

/// <summary>
/// One shared WPF host for the whole test assembly (method from the betterwindowsservices project). WPF
/// needs three things at once, none of them the default in a test host: an STA thread, a live message
/// pump (Dispatcher.Run), and a single Application (Application.Current is static - a second `new` throws)
/// with ShutdownMode = OnExplicitShutdown so the first closed window does not end the app. The application
/// loads its real resources (wpfui dark theme + our dictionaries) and the default-culture strings, so a
/// constructed window resolves its StaticResource/DynamicResource references exactly as at runtime.
/// </summary>
/// <remarks>
/// A window counts as open from its constructor on, shown or not, and WPF keeps it in
/// <see cref="Application.Windows"/> until it is closed. A change of language walks every one of them. Tests
/// that build a window only to look inside it closed none, and the language tests then took three times as
/// long after those classes as alone (measured 2026-12-23: 134 s against 42 s). So a window that a piece of
/// work opened and left is closed here, when that work ends. A test that needs one window over several calls
/// has to do them in one. Nobody else's window is open meanwhile, because the tests of this assembly run one
/// after another (AssemblyInfo.cs).
/// </remarks>
internal static class WpfTestHost
{
    private static readonly Lazy<Dispatcher> Dispatcher = new(StartUiThread);

    private static Dispatcher StartUiThread()
    {
        var ready = new ManualResetEventSlim();
        Dispatcher? dispatcher = null;

        var thread = new Thread(() =>
        {
            if (Application.Current is null)
            {
                // WPF runs App.OnStartup for this App too, with the runner's arguments and the settings of
                // whoever runs it - neither is any test's business (App.OpensItsWindow).
                global::ChronoMock.App.App.OpensItsWindow = false;
                var app = new global::ChronoMock.App.App();
                app.InitializeComponent(); // load App.xaml resources (wpfui dark + Values + Colours)
                app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                LocalizationService.Apply(app, LocalizationService.DefaultCulture);
            }

            dispatcher = System.Windows.Threading.Dispatcher.CurrentDispatcher;
            ready.Set();
            System.Windows.Threading.Dispatcher.Run();
        })
        {
            IsBackground = true,
        };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();

        ready.Wait();
        return dispatcher!;
    }

    /// <summary>Run work on the UI thread and return its result.</summary>
    public static T Invoke<T>(Func<T> func) => Dispatcher.Value.Invoke(() =>
    {
        var open = OpenWindows();
        var worked = false;
        try
        {
            var result = func();
            worked = true;
            return result;
        }
        finally
        {
            CloseAllBut(open, worked);
        }
    });

    /// <summary>
    /// Run an asynchronous flow ON the UI thread, the way the application runs a view model: every await
    /// in it resumes on the dispatcher, and translation keys resolve against the real resources. For a flow
    /// whose outcome depends on either - a view model that translates an engine refusal, for one.
    /// </summary>
    public static Task<T> RunAsync<T>(Func<Task<T>> flow) => Dispatcher.Value.InvokeAsync(async () =>
    {
        var open = OpenWindows();
        var worked = false;
        try
        {
            var result = await flow();
            worked = true;
            return result;
        }
        finally
        {
            CloseAllBut(open, worked);
        }
    }).Task.Unwrap();

    /// <summary>
    /// Run work on the UI thread, then drain the queue to ContextIdle so bindings are evaluated before the
    /// caller asserts. Without this last drain an assertion can read state from before the change,
    /// non-deterministically.
    /// </summary>
    public static T InvokeSettled<T>(Func<T> func) => Invoke(() =>
    {
        var result = func();
        Dispatcher.Value.Invoke(() => { }, DispatcherPriority.ContextIdle);
        return result;
    });

    private static HashSet<Window> OpenWindows() => [.. Application.Current.Windows.OfType<Window>()];

    private static void CloseAllBut(HashSet<Window> open, bool worked)
    {
        var refusals = new List<Exception>();
        foreach (var window in OpenWindows().Except(open))
        {
            try
            {
                window.Close();
            }
            catch (Exception refusal)
            {
                refusals.Add(refusal);
            }
        }

        if (refusals.Count == 0)
        {
            return;
        }

        const string Said = "A window the test left open failed while it was being closed";
        if (worked)
        {
            throw new AggregateException(Said, refusals);
        }

        // Thrown from here it would take the place of the failure of the test itself, which is the one to read.
        TestContext.Current.AddWarning($"{Said}: {string.Join(" | ", refusals)}");
    }
}
