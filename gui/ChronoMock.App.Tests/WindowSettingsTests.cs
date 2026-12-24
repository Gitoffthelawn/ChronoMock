using System.Diagnostics;
using System.Windows;
using System.Windows.Interop;
using ChronoMock.App.Calc;
using ChronoMock.App.Settings;

namespace ChronoMock.App.Tests;

/// <summary>
/// What the settings do to the main window: where it opens, what its forms begin with, and whether the
/// session that has just ended is saved.
/// </summary>
public class WindowSettingsTests
{
    private static readonly Rect Primary = new(0, 0, 1920, 1040);

    private static readonly Size Smallest = new(1000, 360);

    private static WindowPlacement At(double left, double top, double width = 1200, double height = 800)
        => new() { Left = left, Top = top, Width = width, Height = height };

    [Theory]
    [InlineData(100, 50)]
    [InlineData(-1080, 50)] // most of it past the left edge, its right end still to be taken by
    [InlineData(1800, 1000)] // the bottom right corner, a strip of 120 by 32 left
    [InlineData(2500, 100)] // on the second screen
    public void A_window_opens_where_it_was_closed_while_its_title_bar_can_be_reached(double left, double top)
    {
        var spot = WindowPlaces.Fit(At(left, top), Smallest, [Primary, new Rect(1920, 0, 1280, 984)]);

        Assert.Equal(new Point(left, top), spot?.Corner);
    }

    [Theory]
    [InlineData(2500, 100)] // the second screen is not there any more
    [InlineData(-1150, 50)] // 50 wide is too little to take it by
    [InlineData(100, 1035)] // under the taskbar
    [InlineData(100, -700)] // the title bar above the screen, the rest of the window on it
    [InlineData(-32000, -32000)] // where Windows keeps a minimized one
    public void A_window_whose_title_bar_is_on_no_screen_opens_in_the_middle_of_the_primary_one(double left, double top)
        => Assert.Equal(
            new WindowSpot(new Size(1200, 800), new Point(360, 120)),
            WindowPlaces.Fit(At(left, top), Smallest, [Primary]));

    /// <summary>Its right end was on the screen while it was 2400 wide. Fitted to 1920 it would end at -80.</summary>
    [Fact]
    public void A_window_that_loses_its_reachable_end_when_it_is_fitted_opens_in_the_middle()
        => Assert.Equal(
            new WindowSpot(new Size(1920, 800), new Point(0, 120)),
            WindowPlaces.Fit(At(-2000, 50, 2400), Smallest, [Primary]));

    [Fact]
    public void A_window_larger_than_the_screen_keeps_its_title_bar_on_it()
        => Assert.Equal(
            new Point(0, 0),
            WindowPlaces.Fit(At(5000, 5000), Smallest, [new Rect(0, 0, 800, 300)])?.Corner);

    [Theory]
    [InlineData(5000, 3000, 1920, 1040)] // bigger than the screen it opens on now
    [InlineData(200, 100, 1000, 360)] // smaller than the window can be
    public void A_remembered_size_fits_the_screen_and_the_window(double width, double height, double fitWidth, double fitHeight)
        => Assert.Equal(new Size(fitWidth, fitHeight), WindowPlaces.Fit(At(0, 0, width, height), Smallest, [Primary])?.Size);

    [Theory]
    [InlineData(0, 800)]
    [InlineData(1200, -5)]
    [InlineData(double.PositiveInfinity, 800)]
    [InlineData(double.NaN, 800)]
    public void A_size_that_is_none_is_not_used(double width, double height)
        => Assert.Null(WindowPlaces.Fit(At(0, 0, width, height), Smallest, [Primary]));

    [Fact]
    public void This_machine_has_screens_and_the_primary_one_comes_first()
    {
        var (screens, primary) = WpfTestHost.Invoke(() => (WindowPlaces.WorkAreas(), SystemParameters.WorkArea));

        Assert.NotEmpty(screens);
        Assert.Equal(primary.Width, screens[0].Width, tolerance: 1);
        Assert.Equal(primary.Height, screens[0].Height, tolerance: 1);
    }

    [Fact]
    public void The_window_opens_with_the_place_from_the_settings()
    {
        // Small enough for the smallest screen the tests run on, and unlike the size a window opens at by itself.
        var store = new InMemorySettingsStore(new AppSettings { Window = At(20, 40, 1010, 600) });
        var (left, top, startup, size) = WpfTestHost.InvokeSettled(() =>
        {
            var window = new MainWindow(new WindowSettings(new SettingsKeeper(store)));
            return (window.Left, window.Top, window.WindowStartupLocation, new Size(window.Width, window.Height));
        });

        Assert.Equal((20, 40, WindowStartupLocation.Manual), (left, top, startup));
        Assert.Equal(new Size(1010, 600), size);
    }

    /// <summary>A store whose file somebody else holds, until it is let go or for longer than a close waits.</summary>
    private sealed class HeldStore(ManualResetEventSlim letGo) : ISettingsStore
    {
        public WindowPlacement? Saved { get; private set; }

        public SettingsRead Load() => new(new AppSettings { Window = At(20, 40, 1010, 600) }, Readable: true);

        public string Change(Func<AppSettings, AppSettings> change) => string.Empty;

        public void Remember(WindowPlacement placement)
        {
            if (letGo.Wait(TimeSpan.FromSeconds(8)))
            {
                Saved = placement;
            }
        }
    }

    /// <summary>The place is written while the window still answers, and a file that stays held costs the place,
    /// never the close.</summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_closing_window_waits_for_its_place_without_holding_its_thread(bool letGo)
    {
        using var held = new ManualResetEventSlim();
        var store = new HeldStore(held);
        await WpfTestHost.RunAsync(async () =>
        {
            var window = new MainWindow(new WindowSettings(new SettingsKeeper(store)));
            var closed = new TaskCompletionSource();
            window.Closed += (_, _) => closed.SetResult();
            new WindowInteropHelper(window).EnsureHandle(); // a place on the desktop, with nothing shown

            var clock = Stopwatch.StartNew();
            window.Close();
            var heldTheThread = clock.Elapsed;
            Assert.False(closed.Task.IsCompleted);
            window.Close(); // a second press changes nothing
            Assert.False(closed.Task.IsCompleted);
            if (letGo)
            {
                held.Set();
            }

            await closed.Task.WaitAsync(TimeSpan.FromSeconds(6), TestContext.Current.CancellationToken);
            Assert.True(heldTheThread < TimeSpan.FromSeconds(2), $"the window did not answer for {heldTheThread.TotalSeconds:F1} s");
            return true;
        });

        if (letGo)
        {
            Assert.NotNull(store.Saved);
            Assert.Equal((20, 40, 1010, 600), Rounded(store.Saved));
        }
        else
        {
            Assert.Null(store.Saved);
            held.Set();
        }

        static (int, int, int, int) Rounded(WindowPlacement place)
            => ((int)Math.Round(place.Left), (int)Math.Round(place.Top), (int)Math.Round(place.Width), (int)Math.Round(place.Height));
    }

    /// <summary>A window closed from the taskbar opens the next time as it was before it was minimized. A session
    /// shortcut closes one that way after every session (ADR-35).</summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_window_closed_while_it_is_minimized_remembers_how_it_was_open(bool maximized)
    {
        var store = new InMemorySettingsStore(new AppSettings { Window = At(20, 40, 1010, 600) with { Maximized = maximized } });
        await WpfTestHost.RunAsync(async () =>
        {
            var window = new MainWindow(new WindowSettings(new SettingsKeeper(store)));
            var closed = new TaskCompletionSource();
            window.Closed += (_, _) => closed.SetResult();
            new WindowInteropHelper(window).EnsureHandle();
            Assert.Equal(maximized ? WindowState.Maximized : WindowState.Normal, window.WindowState); // the premise
            window.WindowState = WindowState.Minimized;
            store.Change(settings => settings with { Window = null }); // so what is there after is what the close wrote

            window.Close();
            await closed.Task.WaitAsync(TimeSpan.FromSeconds(6), TestContext.Current.CancellationToken);
            return true;
        });

        Assert.Equal(maximized, store.Load().Settings.Window?.Maximized);
    }

    [Fact]
    public void A_window_with_no_place_yet_opens_in_the_middle_at_its_own_size()
    {
        var (startup, width, normal) = WpfTestHost.InvokeSettled(() =>
        {
            var window = new MainWindow();
            return (window.WindowStartupLocation, window.Width, (double)window.FindResource("WindowDefaultWidth"));
        });

        Assert.Equal(WindowStartupLocation.CenterScreen, startup);
        Assert.Equal(normal, width);
    }

    [Theory]
    [InlineData(null, 0, "2038-01-19T03:14:07")]
    [InlineData(0, 0, "2038-01-19T03:14:07")]
    [InlineData(-60, -60, "2038-01-19T04:14:07")]
    [InlineData(480, 480, "2038-01-18T19:14:07")]
    [InlineData(123, 0, "2038-01-19T03:14:07")] // a zone this version does not offer
    public void The_form_opens_in_the_chosen_zone_at_the_same_instant(int? chosen, int zone, string moment)
    {
        var session = new SessionViewModel();

        session.Setup.OpenInZone(chosen);

        Assert.Equal(zone, session.Setup.SelectedZone.BiasMinutes);
        Assert.Equal(moment, session.Setup.Moment.Canonical);
        Assert.True(session.Setup.MomentIsDefault); // the screen still says where that date came from
    }

    [Theory]
    [InlineData(null, null)]
    [InlineData("pl", "pl")]
    [InlineData("PL", "pl")]
    [InlineData("company", null)] // gone: the calculator begins with none once the engine has answered
    public async Task The_calculator_opens_with_the_chosen_calendar(string? chosen, string? expected)
    {
        await WpfTestHost.RunAsync(async () =>
        {
            var model = new CalculatorViewModel(
                new FakeCalcEngine(CalculatorSheetEngine.Answer),
                TestCatalogues.Library(TestCatalogues.Shipped()),
                new CalendarChoices(new FakeCalendarSource(TestCatalogues.ShippedCalendars()), chosen));
            Assert.Equal(chosen, model.SelectedCalendar.Id, ignoreCase: true);

            await model.EnsureComputedAsync();

            Assert.Equal(expected, model.SelectedCalendar.Id);
            return true;
        });
    }

    [Fact]
    public async Task A_session_that_ends_with_the_history_off_is_not_saved_and_the_result_says_so()
    {
        var store = new InMemorySessionHistoryStore();
        var history = new HistoryViewModel(store);
        var kept = SessionStates.Ended();
        await kept.RecordSessionAsync();
        var record = kept.History.Records[0];

        history.OffKey = "history.off";
        await history.RecordAsync(record);

        Assert.Empty(history.Records);
        Assert.Empty(store.Load());
        Assert.True(history.ShowsSection);
        Assert.Equal("history.off", history.LeftOutKey);
        Assert.Equal("result.new_session_note_unsaved", history.NewSessionNoteKey);

        // Turned back on while that result is still on the screen: what happened to it does not change.
        history.OffKey = string.Empty;
        Assert.True(history.WasLeftOut);

        history.ForgetNotes();
        Assert.False(history.ShowsSection);
        await history.RecordAsync(record);
        Assert.Single(store.Load());
        Assert.Equal("result.new_session_note", history.NewSessionNoteKey);
    }

    [Fact]
    public void Turning_the_history_off_reaches_the_open_window()
    {
        var keeper = new SettingsKeeper(new InMemorySettingsStore());
        var (before, after) = WpfTestHost.InvokeSettled(() =>
        {
            var window = new MainWindow(new WindowSettings(keeper));
            var history = ((SessionViewModel)window.DataContext).History;
            var was = history.OffKey;
            _ = keeper.ChangeAsync(s => s with { KeepHistory = false });
            return (was, history.OffKey);
        });

        Assert.Empty(before);
        Assert.Equal("history.off", after);
    }
}
