using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Windows;
using System.Windows.Controls;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;
using ChronoMock.App.Settings;
using ChronoMock.App.Views;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// The settings window and what its choices do: in force at once, written after, and never claimed when they
/// were not.
/// </summary>
public class SettingsWindowTests
{
    /// <summary>A store that refuses, or that found a file it could not read.</summary>
    private sealed class Store(SettingsRead read, Exception? refuses = null, string setAside = "") : ISettingsStore
    {
        private string _setAside = setAside;

        public AppSettings Saved { get; private set; } = read.Settings;

        /// <summary>What a write fails with, or null while writes go through.</summary>
        public Exception? Refuses { get; set; } = refuses;

        public SettingsRead Load() => read;

        public string Change(Func<AppSettings, AppSettings> change)
        {
            if (Refuses is not null)
            {
                throw Refuses;
            }

            Saved = change(Saved);
            return Interlocked.Exchange(ref _setAside, string.Empty); // the file is moved once
        }

        public void Remember(WindowPlacement placement) => Saved = Saved with { Window = placement };
    }

    private static Store Holding(AppSettings settings) => new(new SettingsRead(settings, Readable: true));

    private static Store Unreadable(string setAside = "") => new(new SettingsRead(AppSettings.Unread, Readable: false), setAside: setAside);

    private static SettingsViewModel Model(
        ISettingsStore store, ICalendarSource? calendars = null, Func<string?, string?>? speak = null)
        => Model(new SettingsKeeper(store), calendars, speak);

    private static SettingsViewModel Model(
        SettingsKeeper keeper, ICalendarSource? calendars = null, Func<string?, string?>? speak = null)
        => new(
            keeper,
            calendars is null
                ? TestCatalogues.OfferedCalendars(keeper.Current.StartCalendar)
                : new CalendarChoices(calendars, keeper.Current.StartCalendar),
            speak ?? (_ => null));

    /// <summary>Run a flow the way the window does, and wait until what it chose is written.</summary>
    private static Task<T> OnWindowAsync<T>(Func<Task<T>> flow) => WpfTestHost.RunAsync(flow);

    private static async Task Until(Func<bool> reached)
    {
        var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(10);
        while (!reached() && DateTime.UtcNow < deadline)
        {
            await Task.Delay(10, TestContext.Current.CancellationToken);
        }

        Assert.True(reached(), "the state the test waits for never came");
    }

    [Fact]
    public async Task A_choice_is_in_force_at_once_and_written_after()
    {
        var store = Holding(AppSettings.Default);
        await OnWindowAsync(async () =>
        {
            var spoken = new List<string?>();
            var model = Model(store, speak: tag => { spoken.Add(tag); return null; });

            model.SelectedLanguage = model.Languages.Single(l => l.Tag == "pl");
            model.SelectedZone = model.Zones.Single(z => z.BiasMinutes == 300);
            model.SelectedCalendar = model.Calendars.Single(c => c.Id == "us-federal");
            model.KeepsHistory = false;

            Assert.Equal(["pl"], spoken);
            Assert.Equal(("pl", 300, "us-federal", false),
                (model.SelectedLanguage.Tag, model.SelectedZone.BiasMinutes, model.SelectedCalendar.Id, model.KeepsHistory));
            await Until(() => store.Saved.KeepHistory == false);
            return true;
        });

        Assert.Equal(new AppSettings { Language = "pl", StartZoneBiasMin = 300, StartCalendar = "us-federal", KeepHistory = false }, store.Saved);
    }

    [Fact]
    public async Task Choosing_a_default_by_hand_leaves_nothing_to_restore()
    {
        var store = Holding(new AppSettings { Language = "pl", StartZoneBiasMin = 300, StartCalendar = "pl", KeepHistory = false });
        await OnWindowAsync(async () =>
        {
            var model = Model(store);
            Assert.True(model.RestoreDefaults.CanExecute(null));

            model.SelectedLanguage = model.Languages[0];
            model.SelectedZone = model.Zones.Single(z => z.BiasMinutes == 0);
            model.SelectedCalendar = CalendarOption.None;
            Assert.True(model.RestoreDefaults.CanExecute(null));
            model.KeepsHistory = true;

            Assert.False(model.RestoreDefaults.CanExecute(null));
            await Until(() => store.Saved.HasDefaultChoices);
            return true;
        });
    }

    [Fact]
    public async Task Restoring_the_defaults_changes_the_language_back_and_leaves_the_window_place()
    {
        var place = new WindowPlacement { Width = 1000, Height = 700 };
        var store = Holding(new AppSettings { Language = "pl", StartZoneBiasMin = 300, KeepHistory = false, Window = place });
        await OnWindowAsync(async () =>
        {
            var spoken = new List<string?>();
            var model = Model(store, speak: tag => { spoken.Add(tag); return null; });

            ((System.Windows.Input.ICommand)model.RestoreDefaults).Execute(null);

            Assert.Equal([null], spoken);
            Assert.Null(model.SelectedLanguage.Tag);
            Assert.True(model.KeepsHistory);
            await Until(() => store.Saved.HasDefaultChoices);
            return true;
        });

        Assert.Equal(place, store.Saved.Window);
    }

    [Fact]
    public async Task A_language_that_cannot_be_read_is_not_chosen_and_the_list_goes_back()
    {
        var store = Holding(AppSettings.Default);
        await OnWindowAsync(async () =>
        {
            var model = Model(store, speak: _ => "the file is broken");
            var (window, box) = Shown(model);
            try
            {
                box.SelectedItem = model.Languages.Single(l => l.Tag == "pl");
                OffScreenWindow.Settle();

                Assert.Null(((LanguageOption)box.SelectedItem).Tag);
                Assert.Contains("the file is broken", model.Problem, StringComparison.Ordinal);

                // The other choices still go back when the language refuses.
                model.KeepsHistory = false;
                ((System.Windows.Input.ICommand)model.RestoreDefaults).Execute(null);
                Assert.True(model.KeepsHistory);
                await Until(() => store.Saved.HasDefaultChoices);
            }
            finally
            {
                window.Close();
            }

            return true;
        });
    }

    [Fact]
    public async Task A_choice_that_cannot_be_saved_still_works_and_says_it_will_not_last()
    {
        var store = new Store(new SettingsRead(AppSettings.Default, Readable: true), new IOException("the disk is full"));
        await OnWindowAsync(async () =>
        {
            var model = Model(store);

            model.KeepsHistory = false;
            await Until(() => model.HasProblem);

            Assert.False(model.KeepsHistory);
            Assert.Contains("the disk is full", model.Problem, StringComparison.Ordinal);
            return true;
        });
    }

    /// <summary>Each choice is written on its own, so a later one that got through used to take the failure off
    /// the screen with the earlier one still in this window only.</summary>
    [Fact]
    public async Task A_choice_that_could_not_be_saved_is_saved_with_the_next_one()
    {
        var store = new Store(new SettingsRead(AppSettings.Default, Readable: true), new FileBusyException("settings.json"));
        await OnWindowAsync(async () =>
        {
            var model = Model(store);
            model.KeepsHistory = false;
            await Until(() => model.HasProblem);
            Assert.Contains(TranslationKeyConverter.Resolve("settings.busy"), model.Problem, StringComparison.Ordinal);

            store.Refuses = null;
            model.SelectedZone = model.Zones.Single(z => z.BiasMinutes == 300);
            await Until(() => !model.HasProblem);
            return true;
        });

        Assert.Equal(new AppSettings { KeepHistory = false, StartZoneBiasMin = 300 }, store.Saved);
    }

    /// <summary>Closed and opened again, the settings window knows what became of the choices made in the one
    /// before it.</summary>
    [Fact]
    public async Task What_happened_to_the_file_is_still_said_in_the_next_settings_window()
    {
        var store = Unreadable(@"C:\settings.json.unreadable-1");
        store.Refuses = new IOException("the disk is full");
        await OnWindowAsync(async () =>
        {
            var keeper = new SettingsKeeper(store);
            var first = Model(keeper);
            var unreadable = first.FileNote;
            first.SelectedZone = first.Zones.Single(z => z.BiasMinutes == 300);
            await Until(() => first.HasProblem);
            Assert.Equal(unreadable, first.FileNote); // nothing was saved, so nothing has got better
            first.Abandon();

            var second = Model(keeper);
            Assert.Equal(unreadable, second.FileNote);
            Assert.Contains("the disk is full", second.Problem, StringComparison.Ordinal);

            store.Refuses = null;
            second.SelectedCalendar = second.Calendars.Single(c => c.Id == "us-federal");
            await Until(() => second.FileNote.Contains("unreadable-1", StringComparison.Ordinal));
            Assert.Equal(string.Empty, second.Problem);

            await keeper.ChangeAsync(s => s with { Language = "pl" });
            Assert.Contains("unreadable-1", second.FileNote, StringComparison.Ordinal);
            Assert.Contains("unreadable-1", Model(keeper).FileNote, StringComparison.Ordinal);
            return true;
        });
    }

    [Fact]
    public async Task Sessions_are_said_not_to_be_saved_only_while_they_are_not()
    {
        var store = Unreadable(@"C:\settings.json.unreadable-1");
        await OnWindowAsync(async () =>
        {
            var notSaved = TranslationKeyConverter.Resolve("settings.unreadable_history");
            var model = Model(store);
            Assert.Contains(notSaved, model.FileNote, StringComparison.Ordinal);

            model.KeepsHistory = true;
            Assert.DoesNotContain(notSaved, model.FileNote, StringComparison.Ordinal);
            await Until(() => model.FileNote.Contains("unreadable-1", StringComparison.Ordinal));

            model.KeepsHistory = false; // chosen, so there is nothing to explain
            Assert.DoesNotContain(notSaved, model.FileNote, StringComparison.Ordinal);
            return true;
        });
    }

    [Fact]
    public async Task Settings_that_cannot_be_read_say_so_until_the_first_choice_moves_them_aside()
    {
        var store = Unreadable(@"C:\settings.json.unreadable-1");
        await OnWindowAsync(async () =>
        {
            var model = Model(store);
            var before = model.FileNote;
            Assert.False(model.KeepsHistory);

            model.SelectedZone = model.Zones.Single(z => z.BiasMinutes == 300);
            await Until(() => model.FileNote.Contains("unreadable-1", StringComparison.Ordinal));

            Assert.NotEqual(string.Empty, before);
            Assert.False(model.KeepsHistory);
            return true;
        });

        Assert.False(store.Saved.KeepHistory);
    }

    [Fact]
    public async Task A_calendar_that_is_gone_is_named_and_stays_chosen_in_the_file()
    {
        var store = Holding(new AppSettings { StartCalendar = "company" });
        await OnWindowAsync(async () =>
        {
            var model = Model(store, new FakeCalendarSource(TestCatalogues.ShippedCalendars()));
            Assert.Equal("company", model.SelectedCalendar.Id); // until the engine has answered
            Assert.False(model.HasCalendarProblem);
            var (window, _) = Shown(model);
            try
            {
                await model.LoadCalendarsAsync();
                OffScreenWindow.Settle();

                Assert.Equal(CalendarOption.None, model.SelectedCalendar);
                Assert.Contains("company", model.CalendarProblem, StringComparison.Ordinal);
            }
            finally
            {
                window.Close();
            }

            return true;
        });

        // The list lost its selection when its rows were replaced, and that is not somebody choosing "none".
        Assert.Equal("company", store.Saved.StartCalendar);
    }

    [Fact]
    public async Task Choices_are_written_in_the_order_they_were_made_and_a_closing_window_waits_for_them()
    {
        var store = Holding(AppSettings.Default);
        await OnWindowAsync(async () =>
        {
            var keeper = new SettingsKeeper(store);
            for (var i = 1; i <= 50; i++)
            {
                var bias = i;
                _ = keeper.ChangeAsync(s => s with { StartZoneBiasMin = bias });
            }

            await keeper.RememberAsync(new WindowPlacement { Width = 900, Height = 600 });
            return true;
        });

        Assert.Equal(50, store.Saved.StartZoneBiasMin);
        Assert.Equal(900, store.Saved.Window?.Width);
    }

    [Fact]
    public async Task The_history_is_off_when_it_was_turned_off_or_when_nobody_can_tell()
    {
        Assert.Empty(new SettingsKeeper(Holding(AppSettings.Default)).HistoryOffKey);
        Assert.Equal("history.off", new SettingsKeeper(Holding(new AppSettings { KeepHistory = false })).HistoryOffKey);

        var unknown = new SettingsKeeper(Unreadable());
        Assert.Equal("history.off_unreadable", unknown.HistoryOffKey);
        await unknown.ChangeAsync(s => s with { Language = "pl" });
        Assert.Equal("history.off_unreadable", unknown.HistoryOffKey);
        await unknown.ChangeAsync(s => s with { KeepHistory = null });
        Assert.Empty(unknown.HistoryOffKey);
        await unknown.ChangeAsync(s => s with { KeepHistory = false });
        Assert.Equal("history.off", unknown.HistoryOffKey);
    }

    [Theory]
    [InlineData("en")]
    [InlineData("pl")]
    public void The_window_renders_in_each_language(string language)
    {
        var elements = WpfTestHost.InvokeSettled(() =>
        {
            LocalizationService.Apply(Application.Current, language);
            try
            {
                var quiet = new SettingsDialog(Model(Holding(new AppSettings { StartZoneBiasMin = -120, StartCalendar = "pl" })));
                var count = StateSheet.Write($"settings-{language}", (FrameworkElement)quiet.Content, Width, NaturalHeight(quiet)).Count;

                var broken = new SettingsDialog(Model(Unreadable(), speak: _ => @"strings file 'C:\Chrono Mock\Localization\Strings.pl.json' is not valid JSON"));
                ((SettingsViewModel)broken.DataContext).SelectedLanguage = ((SettingsViewModel)broken.DataContext).Languages[1];
                return count + StateSheet.Write($"settings-{language}-problems", (FrameworkElement)broken.Content, Width, NaturalHeight(broken)).Count;
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
            }
        });

        Assert.True(elements > 0);
    }

    /// <summary>
    /// Every row of every list, chosen, reads whole. The box is a fixed width and the rows are words, so a
    /// longer name or a translation is cut in silence - "Coordinated Universal Tim" stood in the English
    /// window (seen on the real one, 2026-12-22, with the render test green beside it).
    /// </summary>
    [Fact]
    public void Every_choice_reads_whole_in_its_list_in_every_language()
    {
        var (complaints, choices) = WpfTestHost.InvokeSettled(() =>
        {
            var found = new List<string>();
            var measured = 0;
            try
            {
                foreach (var culture in LocalizationService.AvailableCultures())
                {
                    LocalizationService.Apply(Application.Current, culture);
                    // A file of the user's own that names itself nothing is listed under its id.
                    var shipped = TestCatalogues.ShippedCalendars();
                    var unnamed = shipped.Calendars[0] with { Id = "a-calendar-id-of-24-char", Name = null };
                    var model = Model(
                        Holding(AppSettings.Default),
                        new FakeCalendarSource(shipped with { Calendars = [.. shipped.Calendars, unnamed] }));
                    Assert.True(model.LoadCalendarsAsync().IsCompletedSuccessfully);
                    var dialog = new SettingsDialog(model);
                    var root = (FrameworkElement)dialog.Content;
                    LayoutProbe.Settle(root, Width, NaturalHeight(dialog));
                    foreach (var list in OffScreenWindow.All<ComboBox>(root).ToList())
                    {
                        for (var row = 0; row < list.Items.Count; row++)
                        {
                            list.SelectedIndex = row;
                            LayoutProbe.Settle(root, Width, NaturalHeight(dialog));
                            found.AddRange(FilledScreenSweepTests.Cut(root).Select(c => $"{culture} {list.Name}, row {row}: {c}"));
                            measured++;
                        }
                    }
                }
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
            }

            return (found, measured);
        });

        Assert.True(choices >= 70, $"only {choices} choices were laid out"); // 3 languages, 8 zones, 27 calendars, twice
        Assert.True(complaints.Count == 0, string.Join("\n", complaints));
    }

    /// <summary>The window is as tall as what it holds, so nothing but the layout itself keeps the last thing
    /// it says clear of the footer - and on a screen too short for all of it, what went wrong still shows.</summary>
    [Theory]
    [InlineData(false, 0)]
    [InlineData(true, 0)]
    [InlineData(true, 480)]
    public void What_the_window_says_stands_clear_of_its_footer(bool problems, int height)
    {
        var (last, footer, note) = WpfTestHost.InvokeSettled(() =>
        {
            var dialog = new SettingsDialog(problems ? Model(Unreadable()) : Model(Holding(AppSettings.Default)));
            var root = (FrameworkElement)dialog.Content;
            LayoutProbe.Settle(root, Width, height > 0 ? height : NaturalHeight(dialog));
            var edge = OffScreenWindow.All<Border>(root).Single(b => b.Style == dialog.FindResource("PartFooter"));
            var said = OffScreenWindow.All<TextBlock>(root).Single(t => t.Name == "SettingsFileNote");
            var cards = OffScreenWindow.All<Border>(root).Where(b => b.Style == dialog.FindResource("PartCard"));
            FrameworkElement lowest = problems ? said : cards.Last();
            return (BottomOf(lowest, root), edge.TranslatePoint(default, root).Y, said.IsVisible || said.ActualHeight > 0);
        });

        Assert.Equal(problems, note);
        Assert.InRange(footer - last, 16, 40);

        static double BottomOf(FrameworkElement element, FrameworkElement root)
            => element.TranslatePoint(new Point(0, element.ActualHeight), root).Y;
    }

    /// <summary>The height the window gives itself on a screen with room for it (SizeToContent).</summary>
    private static int NaturalHeight(Window window)
    {
        var root = (FrameworkElement)window.Content;
        LayoutProbe.Settle(root, Width, Height);
        OffScreenWindow.Settle(); // the bindings that hide an empty message answer after the first layout
        root.InvalidateMeasure();
        root.Measure(new Size(Width, double.PositiveInfinity));
        return (int)Math.Ceiling(root.DesiredSize.Height);
    }

    /// <summary>SettingsWidth from Themes/Values.xaml, with room to show the whole window.</summary>
    private const int Width = 600;

    private const int Height = 760;

    private static (Window Window, ComboBox Languages) Shown(SettingsViewModel model)
    {
        var dialog = new SettingsDialog(model);
        var content = (FrameworkElement)dialog.Content;
        dialog.Content = null;
        content.DataContext = model;
        var window = OffScreenWindow.Show(content, Width, Height);
        return (window, OffScreenWindow.All<ComboBox>(content).Single(c => c.Name == "LanguageBox"));
    }
}
