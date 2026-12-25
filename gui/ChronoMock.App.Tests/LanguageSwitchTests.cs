using System.Globalization;
using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Documents;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;
using ChronoMock.App.Settings;
using ChronoMock.App.Views;

namespace ChronoMock.App.Tests;

/// <summary>
/// Changing the language of an open window. The rule is one sentence: a window that was switched says what a
/// window opened in that language says. Anything a switch forgets shows as a line in the old language beside
/// the same line in the new one.
/// </summary>
public class LanguageSwitchTests
{
    private const string Other = "pl";

    [Fact]
    public void A_switched_panel_says_what_one_opened_in_the_language_says_in_every_state()
    {
        var (left, states) = WpfTestHost.InvokeSettled(() =>
        {
            var found = new List<string>();
            var compared = 0;
            foreach (var (name, make, open) in FilledScreenSweepTests.PanelStates())
            {
                var switched = Said(() => Panel(make(), open), PanelReword);
                var opened = InLanguage(Other, () => TextsThenClosed(Panel(make(), open)));
                found.AddRange(Differences(name, switched, opened));
                compared++;
            }

            return (found, compared);
        });

        Assert.True(states >= 10, $"only {states} states of the panel were compared");
        Assert.True(left.Count == 0, string.Join("\n", left.Take(40)));
    }

    [Fact]
    public async Task A_switched_calculator_says_what_one_opened_in_the_language_says_for_every_scenario()
    {
        var left = await WpfTestHost.RunAsync(async () =>
        {
            var found = new List<string>();
            var ids = new List<string?> { null };
            ids.AddRange((await Calculator(null)).Presets.Select(p => p.Info.Id));
            Assert.True(ids.Count > 10, $"only {ids.Count} scenarios were compared");
            foreach (var id in ids)
            {
                var model = await Calculator(id);
                var switched = Said(() => new CalculatorView { DataContext = model }, _ => model.Reword());
                List<string> opened;
                LocalizationService.Apply(Application.Current, Other);
                try
                {
                    var fresh = await Calculator(id);
                    opened = Texts(Laid(new CalculatorView { DataContext = fresh }));
                }
                finally
                {
                    LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
                }

                found.AddRange(Differences(id ?? "no scenario", switched, opened));
            }

            return found;
        });

        Assert.True(left.Count == 0, string.Join("\n", left.Take(40)));
    }

    /// <summary>The window the language is changed FROM is open during the change.</summary>
    [Fact]
    public void The_settings_window_itself_says_the_new_words()
    {
        var left = WpfTestHost.InvokeSettled(() =>
        {
            var switched = Said(() => (FrameworkElement)Settings(null).Content, Choose);
            var opened = InLanguage(Other, () => TextsThenClosed(Laid((FrameworkElement)Settings(Other).Content)));
            return Differences("settings", switched, opened);
        });

        Assert.True(left.Count == 0, string.Join("\n", left));

        // Picked from the window's own list, because what it keeps as text it says again on that road.
        static void Choose(FrameworkElement content)
        {
            var model = (SettingsViewModel)content.DataContext;
            model.SelectedLanguage = model.Languages.Single(l => l.Tag == Other);
        }

        // A calendar, a zone and a language: a row of every list.
        static SettingsDialog Settings(string? language)
        {
            var keeper = new SettingsKeeper(new InMemorySettingsStore(
                new AppSettings { Language = language, StartZoneBiasMin = -120, StartCalendar = "pl" }));
            return new SettingsDialog(new SettingsViewModel(keeper, TestCatalogues.OfferedCalendars("pl"), _ => null));
        }
    }

    /// <summary>The canary: a window whose dictionary was replaced and nothing else keeps old words, and the
    /// comparison above has to see them.</summary>
    [Fact]
    public void Replacing_the_dictionary_alone_leaves_words_the_comparison_sees()
    {
        var left = WpfTestHost.InvokeSettled(() =>
        {
            var state = FilledScreenSweepTests.PanelStates().First(s => s.Name.StartsWith("result", StringComparison.Ordinal));
            var root = Panel(state.Make(), state.Open);
            _ = Texts(root);
            var switched = InLanguage(Other, () => Texts(root));
            var opened = InLanguage(Other, () => TextsThenClosed(Panel(state.Make(), state.Open)));
            Window.GetWindow(root)?.Close();
            return Differences(state.Name, switched, opened);
        });

        Assert.NotEmpty(left);
    }

    [Fact]
    public async Task What_the_user_typed_opened_and_chose_stays()
    {
        await WpfTestHost.RunAsync(async () =>
        {
            var asksForValues = (await Calculator(null)).Presets.First(p => p.IsParametric).Info.Id;
            var model = await Calculator(asksForValues);
            var chosen = model.SelectedPreset!.Info;
            var typed = model.ParamInputs.Select(i => (i.DateText, i.Amount)).ToList();
            var answer = model.ResultDate;
            var window = new Window { Content = new CalculatorView { DataContext = model } };
            Laid((FrameworkElement)window.Content);
            try
            {
                Assert.Null(LanguageSwitch.To(Application.Current, Other, model.Reword));

                Assert.Same(chosen, model.SelectedPreset?.Info);
                Assert.True(model.HasActivePreset);
                Assert.Equal(chosen.LocalizedName(Other), model.ActivePresetName);
                Assert.Equal(typed, model.ParamInputs.Select(i => (i.DateText, i.Amount)));
                Assert.Equal(answer, model.ResultDate);
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
                window.Close();
            }

            return true;
        });
    }

    /// <summary>The rows of a drop-down that was opened once stay built behind it, so they need the switch too.</summary>
    [Fact]
    public void A_drop_down_opened_before_the_switch_lists_the_new_words()
    {
        var (before, after, expected) = WpfTestHost.InvokeSettled(() =>
        {
            var view = PhaseViews.SetupView(PhaseStates.SetupStartup(), "SpeedSection");
            var window = OffScreenWindow.Show(view);
            try
            {
                var modes = OffScreenWindow.All<ComboBox>(view).Single(c => c.Items.OfType<ModeOption>().Any());
                modes.IsDropDownOpen = true;
                OffScreenWindow.Settle();
                modes.IsDropDownOpen = false;
                OffScreenWindow.Settle();
                var was = Rows(modes);
                Assert.Null(LanguageSwitch.To(Application.Current, Other, () => { }));
                OffScreenWindow.Settle();
                return (was, Rows(modes), modes.Items.OfType<ModeOption>().Select(m => m.DisplayText).ToList());
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
                window.Close();
            }
        });

        Assert.NotEmpty(before);
        Assert.NotEqual(before, after);
        Assert.Equal(expected, after);

        static List<string> Rows(ComboBox list) => [.. Enumerable.Range(0, list.Items.Count)
            .Select(i => list.ItemContainerGenerator.ContainerFromIndex(i))
            .OfType<ComboBoxItem>()
            .Select(AutomationProperties.GetName)];
    }

    /// <summary>The calendar behind the date field speaks the window's language, and starts its weeks where
    /// Windows says weeks start here: the first is text, the second is a regional setting, and a reader of
    /// an English window in Poland still has Monday first.</summary>
    [Theory]
    [InlineData("en", "en-US")]
    [InlineData("pl", "pl-PL")]
    public void The_calendar_of_a_date_field_speaks_the_window_language(string language, string names)
    {
        var (header, shown, first) = WpfTestHost.InvokeSettled(() => InLanguage(language, () =>
        {
            var field = new Controls.DateInput();
            var window = OffScreenWindow.Show(field);
            try
            {
                var calendar = (System.Windows.Controls.Calendar)field.FindName("PickCalendar");
                ((System.Windows.Controls.Primitives.ToggleButton)field.FindName("CalendarToggle")).IsChecked = true;
                OffScreenWindow.Settle();
                var title = OffScreenWindow.All<Button>(calendar).Single(b => b.Name == "PART_HeaderButton");
                return ((string)title.Content, calendar.DisplayDate, calendar.FirstDayOfWeek);
            }
            finally
            {
                window.Close();
            }
        }));

        Assert.Equal(shown.ToString("Y", CultureInfo.GetCultureInfo(names)), header, ignoreCase: true);
        Assert.Equal(CultureInfo.CurrentCulture.DateTimeFormat.FirstDayOfWeek, first);
    }

    [Fact]
    public void A_language_that_cannot_be_read_leaves_the_window_as_it_was_and_says_why()
    {
        WpfTestHost.InvokeSettled(() =>
        {
            var before = TranslationKeyConverter.Resolve("nav.calculator");
            var reworded = false;

            var why = LanguageSwitch.To(Application.Current, "xx", () => reworded = true);

            Assert.Contains("xx", why, StringComparison.Ordinal);
            Assert.False(reworded);
            Assert.Equal(LocalizationService.DefaultCulture, LocalizationService.CurrentCulture);
            Assert.Equal(before, TranslationKeyConverter.Resolve("nav.calculator"));
            return true;
        });
    }

    [Theory]
    [InlineData(null, "pl-PL", "pl")]
    [InlineData(null, "pl", "pl")]
    [InlineData(null, "en-GB", "en")]
    [InlineData(null, "de-DE", "en")] // no such file here
    [InlineData(null, "", "en")] // the invariant culture
    [InlineData("en", "pl-PL", "en")]
    [InlineData("PL", "en-US", "pl")] // the file's own spelling
    [InlineData("de", "pl-PL", "pl")] // chosen once, and its file is gone
    [InlineData("..\\evil", "de-DE", "en")]
    public void The_language_is_the_chosen_one_then_the_one_Windows_speaks_then_English(string? chosen, string windows, string expected)
        => Assert.Equal(expected, LanguageChoice.Resolve(chosen, CultureInfo.GetCultureInfo(windows), ["en", "pl"]));

    [Fact]
    public void A_language_with_a_region_is_found_before_the_one_without()
        => Assert.Equal("pt-BR", LanguageChoice.Resolve(null, CultureInfo.GetCultureInfo("pt-BR"), ["en", "pt", "pt-BR"]));

    [Theory]
    [InlineData("en", "English")]
    [InlineData("pl", "Polski")]
    [InlineData("not a tag", "not a tag")]
    public void A_language_is_named_as_its_speakers_write_it(string tag, string expected)
        => Assert.Equal(expected, LanguageChoice.NativeName(tag));

    private static void PanelReword(FrameworkElement root)
    {
        if (root.DataContext is SessionViewModel model)
        {
            model.Setup.Reword();
        }
    }

    private static FrameworkElement Panel(SessionViewModel model, string? open)
    {
        var root = (FrameworkElement)new MainWindow().Content;
        root.DataContext = model;
        LayoutProbe.Settle(root);
        FilledScreenSweepTests.Open(root, open);
        return Laid(root);
    }

    private static async Task<CalculatorViewModel> Calculator(string? preset)
    {
        var model = new CalculatorViewModel(
            new FakeCalcEngine(CalculatorSheetEngine.Answer),
            TestCatalogues.Library(TestCatalogues.Shipped()),
            TestCatalogues.OfferedCalendars());
        await model.EnsureComputedAsync();
        if (preset is not null)
        {
            model.SelectedPreset = model.Presets.Single(p => p.Info.Id == preset);
            FilledScreenSweepTests.FillEmptyParameters(model);
            Assert.True(await FilledScreenSweepTests.AnsweredAsync(model), $"{preset} was not answered");
        }

        return model;
    }

    /// <summary>What a view built in English says after the switch, on the road the window takes.</summary>
    private static List<string> Said(Func<FrameworkElement> build, Action<FrameworkElement> reword)
    {
        var view = build();
        // A view of its own needs a window to be found through, as an open one is. The panel has one already.
        var window = Window.GetWindow(view) ?? new Window { Content = view };
        Laid(view);
        _ = Texts(view);
        try
        {
            Assert.Null(LanguageSwitch.To(Application.Current, Other, () => reword(view)));
            return Texts(Laid(view));
        }
        finally
        {
            LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
            window.Close();
        }
    }

    private static T InLanguage<T>(string culture, Func<T> work)
    {
        LocalizationService.Apply(Application.Current, culture);
        try
        {
            return work();
        }
        finally
        {
            LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
        }
    }

    /// <summary>A window left open is one more for every later switch to go through.</summary>
    private static List<string> TextsThenClosed(FrameworkElement root)
    {
        var texts = Texts(root);
        Window.GetWindow(root)?.Close();
        return texts;
    }

    /// <summary>Laid out the way a window on screen is: what a row says once another took its place is read
    /// when the queue gets to it, and laid out after that.</summary>
    private static FrameworkElement Laid(FrameworkElement view)
    {
        LayoutProbe.Settle(view);
        OffScreenWindow.Settle();
        LayoutProbe.Settle(view);
        return view;
    }

    private static List<string> Texts(FrameworkElement root)
    {
        var texts = new List<string>();
        foreach (var element in OffScreenWindow.All<FrameworkElement>(root))
        {
            if (element is TextBlock block)
            {
                texts.Add(new TextRange(block.ContentStart, block.ContentEnd).Text);
            }

            if (AutomationProperties.GetName(element) is { Length: > 0 } name)
            {
                texts.Add("name: " + name);
            }

            if (element.ToolTip is string tip)
            {
                texts.Add("tip: " + tip);
            }
        }

        return texts;
    }

    private static List<string> Differences(string state, List<string> switched, List<string> opened)
    {
        var found = new List<string>();
        for (var i = 0; i < Math.Max(switched.Count, opened.Count); i++)
        {
            var was = i < switched.Count ? switched[i] : "(nothing)";
            var is_ = i < opened.Count ? opened[i] : "(nothing)";
            if (was != is_)
            {
                found.Add($"{state}: switched says \"{was}\", opened says \"{is_}\"");
            }
        }

        return found;
    }
}
