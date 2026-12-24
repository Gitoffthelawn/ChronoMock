using System.Globalization;
using System.Windows;
using System.Windows.Threading;
using ChronoMock.App.Localization;
using ChronoMock.App.Settings;

namespace ChronoMock.App;

public partial class App : Application
{
    // 🔴 THE THREE DIALOGS BELOW STAY NATIVE, and that is a decision rather than an oversight. Everything
    // this app asks or announces in normal operation goes through Views.MessageDialog, which is themed and
    // speaks the interface language. These three do not, because each of them reports that something the
    // themed window DEPENDS ON has failed: the strings dictionary, the startup path, or the dispatcher. A
    // dialog that cannot draw itself is a worse way to report a failure than a plain grey box that always
    // can, and this is the one place where the ugly thing is the reliable one.
    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);

        // Last-resort net for a UI-thread exception that escaped a view model (a malformed core event,
        // an unreadable file) - shown to the user, never left to terminate the app silently (M-6, rule 6).
        DispatcherUnhandledException += OnDispatcherUnhandledException;
        // The other way a fault goes unseen: a task nobody awaited (R4-N52).
        TaskScheduler.UnobservedTaskException += OnUnobservedTaskException;

        if (!OpensItsWindow)
        {
            return;
        }

        try
        {
            // Merge the interface strings before the first window loads, so translation keys resolve: the
            // language chosen in the settings, or the one Windows is shown in.
            //
            // A damaged strings file degrades the interface instead of stopping the app: the window is in
            // English, and when that file is damaged too it shows raw keys, which is ugly and honest,
            // rather than "cannot be opened", which is total (R3-11). Everything that matters - the
            // target, the verdict, the coverage - is data, not translation.
            var settings = ReadSettings();
            var wanted = LanguageChoice.Resolve(
                settings.Current.Language, CultureInfo.CurrentUICulture, LocalizationService.AvailableCultures());
            var languageProblem = LocalizationService.ApplyOrDegrade(this, wanted);
            var stringsProblem = languageProblem is null || wanted == LocalizationService.DefaultCulture
                ? languageProblem
                : LocalizationService.ApplyOrDegrade(this, LocalizationService.DefaultCulture);

            // The component catalogue, behind a switch nobody reaches by accident. It is how the parts
            // library is looked at in the real toolkit, at a real display scale, rather than trusted
            // from a render - and a catalogue that can only be produced by a test is one nobody opens.
            //
            // Not when a session is asked for: the word may then be an argument of the application it starts.
            var request = LaunchRequest.Parse(e.Args, Environment.CurrentDirectory);
            if (request is null && e.Args.Contains(CatalogueSwitch, StringComparer.OrdinalIgnoreCase))
            {
                ShowCatalogue();
                return;
            }

            var window = new MainWindow(new WindowSettings(settings));
            if (request is not null)
            {
                window.ShowAndRun(request);
            }
            else
            {
                // A program the window was opened with - "Open with", or a file dropped on the program's icon -
                // fills the target as a drop does, once the window is drawn. Nothing starts.
                window.OfferOnFirstRender(e.Args);
                window.Show();
            }

            if (stringsProblem is not null)
            {
                // Deliberately a literal, and the one place in the app where that is right: the
                // dictionary this text would be looked up in is precisely what failed to load.
                System.Windows.MessageBox.Show(
                    $"The interface strings could not be loaded, so labels show their internal keys.\n\n{stringsProblem}",
                    "Chrono Mock - interface strings",
                    System.Windows.MessageBoxButton.OK,
                    System.Windows.MessageBoxImage.Warning);
            }
            else if (languageProblem is not null)
            {
                Views.MessageDialog.Tell(
                    window,
                    TranslationKeyConverter.Resolve("settings.section_language"),
                    TextFormat.Translate(
                        TranslationKeyConverter.Resolve,
                        "language.fell_back",
                        LanguageChoice.NativeName(wanted),
                        languageProblem));
            }
        }
        catch (Exception ex)
        {
            // Startup failed before the window is up (a missing strings file, a missing dev artifact, an
            // unreadable history file). DispatcherUnhandledException does not cover OnStartup itself, so
            // show the reason and shut down cleanly rather than crash with a raw stack (M-6). The whole
            // exception goes to the diagnostics folder first and the box names the file (R5/6b, D1) - the
            // message alone was all a failed start ever left.
            System.Windows.MessageBox.Show(
                FaultReports.StartupText(TranslationKeyConverter.Resolve, ex, SaveQuietly(FaultReports.Record(ex, "startup"))),
                "Chrono Mock - startup failed",
                System.Windows.MessageBoxButton.OK, System.Windows.MessageBoxImage.Error);
            Shutdown(1);
        }
    }

    /// <summary>
    /// The settings, which decide the language of everything after them. Damaged ones never stop the start, but
    /// a folder that cannot be named does - and the box that says so needs words, so they are English here.
    /// </summary>
    private SettingsKeeper ReadSettings()
    {
        try
        {
            return new SettingsKeeper(FileSettingsStore.ForApp());
        }
        catch (InvalidOperationException)
        {
            LocalizationService.ApplyOrDegrade(this, LocalizationService.DefaultCulture);
            throw;
        }
    }

    /// <summary>
    /// Write a fault record to the diagnostics folder, or nothing. The save itself never throws for a folder it
    /// cannot write, but finding the folder can (<see cref="WritableFolder.In"/>), and this runs where a fault
    /// is being reported - anything that escaped here would replace that report with a crash.
    /// </summary>
    private static string? SaveQuietly(string record)
    {
        try
        {
            return FileDiagnosticsLog.ForApp().Save(record);
        }
        catch (Exception)
        {
            return null; // the box still shows the message - only the file line goes
        }
    }

    /// <summary>The switch that opens the component catalogue instead of the application.</summary>
    internal const string CatalogueSwitch = "--catalogue";

    /// <summary>
    /// Whether this App opens the application's window as it starts. The test host builds this App for its
    /// resources, and WPF runs OnStartup for it all the same: with the TEST RUNNER's arguments, which the
    /// window read as files to run and answered with a modal refusal in the middle of the run (measured
    /// 2026-10-27), and with the settings and the Windows language of whoever runs the tests, which then
    /// decided what language they started in (measured 2026-12-22). The host turns it off before it builds
    /// the App.
    /// </summary>
    internal static bool OpensItsWindow { get; set; } = true;

    /// <summary>
    /// Open the catalogue in a plain window.
    /// </summary>
    /// <remarks>
    /// Deliberately not a FluentWindow and deliberately scrollable: the catalogue is a sheet to read, and
    /// it is taller than any screen once it holds every part. The window is plain so that what is being
    /// judged is the parts, not the frame around them.
    /// </remarks>
    private static void ShowCatalogue() => new Window
    {
        Title = "Chrono Mock - component catalogue",
        Content = new Views.ComponentCatalogue(),
        Width = CatalogueWindowWidth,
        Height = CatalogueWindowHeight,
    }.Show();

    private const double CatalogueWindowWidth = 960;
    private const double CatalogueWindowHeight = 900;

    protected override void OnExit(ExitEventArgs e)
    {
        // A task finalized while the app shuts down must not reach a handler whose dispatcher is gone.
        TaskScheduler.UnobservedTaskException -= OnUnobservedTaskException;
        base.OnExit(e);
    }

    private void OnDispatcherUnhandledException(object sender, DispatcherUnhandledExceptionEventArgs e)
    {
        // Surface the failure and keep the app alive - a recoverable slip (one bad event, one bad preset)
        // should not take down the whole session. Marked handled so the dispatcher does not tear down.
        // Once per signature, not per occurrence and not per run - FaultReports has why.
        Report(e.Exception, "dispatcher");
        e.Handled = true;
    }

    /// <summary>
    /// A task that failed with nobody awaiting it (R4-N52). The runtime raises this from the finalizer, long
    /// after the fault and on no thread the window owns, and without a handler the fault was simply gone -
    /// the app went on as if the work had succeeded. Marked observed, recorded here, then shown on the UI
    /// thread the same way as a dispatcher fault.
    /// </summary>
    private void OnUnobservedTaskException(object? sender, UnobservedTaskExceptionEventArgs e)
    {
        e.SetObserved();
        Report(FaultReports.Unwrap(e.Exception), "unobserved task");
    }

    /// <summary>
    /// Record a fault and show it, once per signature. Recorded on the thread that reported it, BEFORE any
    /// box is queued: a fault that arrives while the dispatcher is shutting down cannot be shown, and it used
    /// to vanish without a trace. The file keeps the whole exception, which the box does not.
    /// </summary>
    private void Report(Exception fault, string source)
    {
        var notice = _faults.Hear(fault);
        if (notice == FaultNotice.None)
        {
            return;
        }

        var saved = SaveQuietly(FaultReports.Record(fault, source, notice == FaultNotice.RecordLast));
        // Past the cap on boxes the fault is still written (R5/6b, D1), and only shown while under it.
        if (notice != FaultNotice.Show || Dispatcher.HasShutdownStarted)
        {
            return;
        }

        var text = FaultReports.DialogText(TranslationKeyConverter.Resolve, fault, saved);
        Dispatcher.BeginInvoke(() => System.Windows.MessageBox.Show(
            text, "Chrono Mock",
            System.Windows.MessageBoxButton.OK, System.Windows.MessageBoxImage.Error));
    }

    /// <summary>Which faults were already shown this run, shared by both handlers.</summary>
    private readonly FaultReports _faults = new();
}
