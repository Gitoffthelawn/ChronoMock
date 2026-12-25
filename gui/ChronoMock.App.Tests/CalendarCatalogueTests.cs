using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;
using ChronoMock.App.Views;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// R5-P12: the calculator offers the calendars the engine lists (<c>chrono calendars</c>), and a scenario that
/// counts in a calendar the engine does not list is not computed. The window used to hold three calendars in
/// its own code and, for any other, kept the calendar picked before - a market with no calendar here counted
/// its business days in another country's, with no word anywhere.
/// </summary>
public class CalendarCatalogueTests
{
    private const string PaymentDue = "payment-due-business-days"; // market us, so it counts in us-banking

    private static CalendarCatalogue With(params CatalogueCalendar[] calendars)
        => new(CalendarCatalogue.SupportedSchema, calendars, []);

    private static CatalogueCalendar Shipped(string id) => TestCatalogues.ShippedCalendars().Calendars.Single(c => c.Id == id);

    private static CatalogueCalendar Listed(string id, CalendarName? name)
        => new(id, "XX", name, 2000, new DateOnly(2026, 12, 24), new DateOnly(2027, 12, 24));

    [Fact]
    public void The_recorded_engine_answer_reads_as_the_shipped_calendars()
    {
        var catalogue = TestCatalogues.ShippedCalendars();

        var polish = catalogue.Calendars.Single(c => c.Id == "pl");
        Assert.Equal(new CalendarName("Poland", "Polska", "Polska"), polish.Name);
        Assert.Equal((2002, polish.LawAsOf.AddDays(365)), (polish.ValidFrom, polish.FreshUntil));
        var german = catalogue.Calendars.Single(c => c.Id == "de");
        Assert.Contains("ogólnokrajowe", german.Name!.In("pl"), StringComparison.Ordinal);
        Assert.Contains("landów", german.Note!.In("pl"), StringComparison.Ordinal);
        Assert.Contains("nationwide", german.Name.In("en"), StringComparison.Ordinal);
        Assert.Empty(catalogue.Refused);
    }

    [Fact]
    public void An_answer_in_another_schema_is_refused_as_that()
    {
        var e = Assert.Throws<CalcException>(
            () => CalendarCatalogueClient.Parse("""{ "schema": "chronomock.calendars/2", "calendars": [], "refused": [] }"""));

        Assert.Contains("chronomock.calendars/2", e.Message, StringComparison.Ordinal);
    }

    /// <summary>An answer missing a list or holding an entry without an id is refused as unreadable, not read
    /// into nulls that fail later where nothing catches them (review of #132).</summary>
    [Theory]
    [InlineData("""{ "schema": "chronomock.calendars/1" }""")]
    [InlineData("""{ "schema": "chronomock.calendars/1", "calendars": null, "refused": [] }""")]
    [InlineData("""{ "schema": "chronomock.calendars/1", "calendars": [], "refused": null }""")]
    [InlineData("""{ "schema": "chronomock.calendars/1", "calendars": [ null ], "refused": [] }""")]
    public void An_incomplete_answer_is_refused_as_unreadable(string json)
    {
        var e = Assert.Throws<CalcException>(() => CalendarCatalogueClient.Parse(json));

        Assert.Contains("incomplete", e.Message, StringComparison.Ordinal);
    }

    /// <summary>One fault in an entry that is whole otherwise, so the refusal is about that fault and not
    /// about another part missing beside it.</summary>
    [Theory]
    [InlineData("\"id\":\"pl\",", "\"id\":null,", "id")]
    [InlineData("\"id\":\"pl\",", "\"id\":\"\",", "a calendar has no id")]
    [InlineData("\"country\":\"PL\",", "", "'country'")]
    [InlineData("\"valid_from\":2002,", "", "'valid_from'")]
    [InlineData("\"law_as_of\":\"2026-12-24\",", "", "'law_as_of'")]
    [InlineData("\"fresh_until\":\"2027-12-24\",", "", "'fresh_until'")]
    public void An_entry_with_one_part_missing_is_refused_by_that_part(string part, string instead, string said)
    {
        const string Whole = """
            {"schema":"chronomock.calendars/1","calendars":[{"id":"pl","country":"PL","valid_from":2002,"law_as_of":"2026-12-24","fresh_until":"2027-12-24","name":null}],"refused":[]}
            """;
        Assert.Equal("pl", Assert.Single(CalendarCatalogueClient.Parse(Whole).Calendars).Id);
        Assert.Contains(part, Whole, StringComparison.Ordinal);

        var e = Assert.Throws<CalcException>(
            () => CalendarCatalogueClient.Parse(Whole.Replace(part, instead, StringComparison.Ordinal)));

        Assert.Contains("incomplete", e.Message, StringComparison.Ordinal);
        Assert.Contains(said, e.Message, StringComparison.Ordinal);
    }

    /// <summary>R5-D66: a calendar is labelled by the name its file gives it in the window's language, by the
    /// English one when the file has no other, and by its id when it names none. The list goes by that name,
    /// in the alphabet of the language, and the ids go another way on purpose here.</summary>
    [Theory]
    [InlineData("en", new[] { "Germany", "Slovakia", "Switzerland", "xx" }, new[] { "pl", "aa", "bb", "xx" })]
    [InlineData("pl", new[] { "Niemcy", "Słowacja", "Switzerland", "xx" }, new[] { "pl", "aa", "bb", "xx" })]
    public void The_calculator_offers_what_the_engine_lists_by_the_name_in_the_windows_language(
        string language, string[] names, string[] ids)
    {
        var engine = With(
            Listed("aa", new CalendarName("Slovakia", "Slovensko", "Słowacja")),
            Listed("bb", new CalendarName("Switzerland", "Schweiz")),
            Listed("pl", new CalendarName("Germany", "Deutschland", "Niemcy")),
            Listed("xx", name: null));

        var (offered, error) = InLanguage(language, () =>
        {
            var vm = new CalculatorViewModel(new FakeCalcEngine(), presets: null, new CalendarChoices(new FakeCalendarSource(engine)));
            _ = vm.EnsureComputedAsync();
            return (vm.Calendars, vm.HasCalendarError);
        });

        Assert.Equal([null, .. ids], offered.Select(c => c.Id));
        Assert.Equal(["calc.cal.none", .. names], offered.Select(c => c.LabelKey));
        Assert.False(error);
    }

    /// <summary>
    /// Somebody opens a copy years old: how old its holidays are is said as soon as the calendar is chosen,
    /// before anything is counted in it. On the last day the check counts as fresh nothing is said yet, and
    /// "no calendar" has nothing to say at all.
    /// </summary>
    [Theory]
    [InlineData(0, false)]
    [InlineData(1, true)]
    [InlineData(1200, true)]
    public void How_old_a_calendar_is_stands_under_it_before_anything_is_counted(int daysAfterFresh, bool warned)
    {
        var german = Shipped("de");
        var today = german.FreshUntil.AddDays(daysAfterFresh).ToDateTime(new TimeOnly(12, 0), DateTimeKind.Utc);

        var (about, none, warning) = InLanguage("en", () =>
        {
            var choices = TestCatalogues.OfferedCalendars(time: new ManualClock(today));
            return (choices.Find("de").About!, choices.Find(null).About, TranslationKeyConverter.Resolve("calc.cal.outdated"));
        });

        Assert.Contains("2000", about.Checked, StringComparison.Ordinal);
        Assert.Contains(german.LawAsOf.ToString("O"), about.Checked, StringComparison.Ordinal);
        Assert.Equal(german.Note!.En, about.Note);
        Assert.Equal((warned, warned ? warning : string.Empty), (about.HasWarning, about.Warning));
        Assert.Null(none);
    }

    /// <summary>
    /// The picker drops its selection whenever the rows behind it are replaced, and writes that back. The
    /// calendar chosen has to outlive both times it happens: the engine's answer, and a change of language.
    /// </summary>
    [Fact]
    public void The_calendar_chosen_stays_chosen_on_screen_when_the_list_is_replaced()
    {
        var (early, listed, polish, chosen) = WpfTestHost.InvokeSettled(() =>
        {
            var source = new FakeCalendarSource();
            var vm = new CalculatorViewModel(new FakeCalcEngine(), presets: null, new CalendarChoices(source, "de"));
            var view = new CalculatorView { DataContext = vm };
            OffScreenWindow.Show(view);
            var box = (ComboBox)view.FindName("CalendarBox");
            string Shown()
            {
                OffScreenWindow.Settle();
                return string.Join("|", OffScreenWindow.All<TextBlock>(box).Select(t => t.Text));
            }

            _ = vm.EnsureComputedAsync();
            var before = Shown();
            source.Answer(TestCatalogues.ShippedCalendars());
            var after = Shown();
            try
            {
                Assert.Null(LanguageSwitch.To(Application.Current, "pl", vm.Reword));
                return (before, after, Shown(), vm.SelectedCalendar.Id);
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
            }
        });

        Assert.Equal("de", early); // the engine has not said its name yet
        Assert.Equal(Shipped("de").Name!.En, listed);
        Assert.Equal(Shipped("de").Name!.Pl, polish);
        Assert.Equal("de", chosen);
    }

    /// <summary>With this many calendars, typing is how somebody finds a country without scrolling: letters
    /// typed on the closed picker choose the calendar whose name begins with them.</summary>
    [Fact]
    public void Typing_the_beginning_of_a_country_chooses_its_calendar()
    {
        var chosen = WpfTestHost.InvokeSettled(() =>
        {
            var source = new FakeCalendarSource();
            var vm = new CalculatorViewModel(new FakeCalcEngine(), presets: null, new CalendarChoices(source, null));
            var view = new CalculatorView { DataContext = vm };
            OffScreenWindow.Show(view);
            var box = (ComboBox)view.FindName("CalendarBox");
            _ = vm.EnsureComputedAsync();
            source.Answer(TestCatalogues.ShippedCalendars());
            OffScreenWindow.Settle();

            var picked = new List<string?>();
            foreach (var letter in "ger")
            {
                var typed = new TextComposition(InputManager.Current, box, letter.ToString());
                box.RaiseEvent(new TextCompositionEventArgs(InputManager.Current.PrimaryKeyboardDevice, typed)
                {
                    RoutedEvent = UIElement.TextInputEvent,
                });
                OffScreenWindow.Settle();
                picked.Add(vm.SelectedCalendar.Id);
            }

            return picked;
        });

        Assert.Equal(["de", "de", "de"], chosen);
    }

    /// <summary>An answer that came before the list names its calendar by the id, and by the name once the
    /// list is there, without being asked again.</summary>
    [Fact]
    public async Task An_answer_older_than_the_list_gets_the_name_when_the_list_comes()
    {
        var (before, after, name) = await WpfTestHost.RunAsync(async () =>
        {
            var source = new FakeCalendarSource();
            var vm = new CalculatorViewModel(
                new FakeCalcEngine(CalculatorSheetEngine.Answer), presets: null, new CalendarChoices(source, "us-banking"));
            _ = vm.EnsureComputedAsync();
            await CalculatorAnswerTests.Until(() => vm.HasSignificanceCalendar, "the note naming the calendar");
            var early = vm.SignificanceCalendar;

            source.Answer(TestCatalogues.ShippedCalendars());
            return (early, vm.SignificanceCalendar, Shipped("us-banking").Name!.En);
        });

        Assert.Contains("us-banking", before, StringComparison.Ordinal);
        Assert.Contains(name, after, StringComparison.Ordinal);
    }

    /// <summary>A window left open past the last fresh day of the calendar chosen in it warns the next day,
    /// when the calculator is shown again and before the next count - the choice itself does not move.</summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_window_open_past_midnight_warns_when_the_check_becomes_a_year_old(bool shownAgain)
    {
        var seen = await WpfTestHost.RunAsync(async () =>
        {
            var clock = new ManualClock(new DateTimeOffset(2027, 12, 24, 23, 59, 0, TimeSpan.Zero));
            var source = new FakeCalendarSource(With(Listed("de", new CalendarName("Germany", "Deutschland"))));
            var vm = new CalculatorViewModel(
                new FakeCalcEngine(CalculatorSheetEngine.Answer), presets: null, new CalendarChoices(source, "de", clock));
            await vm.EnsureComputedAsync();
            var before = vm.SelectedCalendar.About!.HasWarning;
            var list = vm.Calendars;
            await vm.EnsureComputedAsync();
            var sameDay = ReferenceEquals(list, vm.Calendars);

            clock.Now = clock.Now.AddMinutes(1);
            if (shownAgain)
            {
                await vm.EnsureComputedAsync();
            }
            else
            {
                vm.AddStep();
                await CalculatorAnswerTests.Until(() => !ReferenceEquals(list, vm.Calendars), "the list of the new day");
            }

            return (before, sameDay, vm.SelectedCalendar.Id, vm.SelectedCalendar.About!.HasWarning, Listed: vm.Calendars.Contains(vm.SelectedCalendar));
        });

        Assert.Equal((false, true, "de", true, true), seen);
    }

    private static T InLanguage<T>(string language, Func<T> read) => WpfTestHost.Invoke(() =>
    {
        LocalizationService.Apply(Application.Current, language);
        try
        {
            return read();
        }
        finally
        {
            LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
        }
    });

    /// <summary>The calendar the settings begin with, chosen before the engine has answered, stays chosen when
    /// the engine lists it, and gives way to "no calendar" when it does not.</summary>
    [Fact]
    public void A_calendar_chosen_before_the_list_arrives_stays_chosen_only_if_listed()
    {
        var listed = new FakeCalendarSource();
        var kept = new CalculatorViewModel(new FakeCalcEngine(), presets: null, new CalendarChoices(listed, "pl"));
        _ = kept.EnsureComputedAsync();
        Assert.Equal("pl", kept.SelectedCalendar.Id);

        listed.Answer(TestCatalogues.ShippedCalendars());

        Assert.Equal("pl", kept.SelectedCalendar.Id);
        Assert.Contains(kept.SelectedCalendar, kept.Calendars);

        var unlisted = new FakeCalendarSource();
        var dropped = new CalculatorViewModel(new FakeCalcEngine(), presets: null, new CalendarChoices(unlisted, "pl"));
        _ = dropped.EnsureComputedAsync();
        Assert.Equal("pl", dropped.SelectedCalendar.Id);

        unlisted.Answer(With(Shipped("us-banking")));

        Assert.Null(dropped.SelectedCalendar.Id);
    }

    /// <summary>
    /// The scenario is named with the calendar it needs and left uncomputed, and the calendar picked before is
    /// left alone - nothing is counted in it. Reversal probe: take the check out and the builder reaches for a
    /// calendar that is not on the list, which the old code answered by keeping the one picked before.
    /// </summary>
    [Fact]
    public void A_scenario_counting_in_a_calendar_that_is_not_listed_is_not_computed()
    {
        var seen = WpfTestHost.Invoke(() =>
        {
            var vm = new CalculatorViewModel(
                new FakeCalcEngine(),
                TestCatalogues.Library(TestCatalogues.Shipped()),
                new CalendarChoices(new FakeCalendarSource(With(Shipped("pl")))));
            _ = vm.EnsureComputedAsync();
            vm.SelectedCalendar = vm.Calendars.Single(c => c.Id == "pl");

            vm.SelectedPreset = vm.Presets.Single(p => p.Info.Id == PaymentDue);

            return new
            {
                vm.ActiveNoteKey,
                vm.ActiveNoteText,
                Calendar = vm.SelectedCalendar.Id,
                vm.HasResult,
                Steps = vm.Steps.Count,
                Expected = TextFormat.Translate("calc.preset_calendar_missing", "us-banking"),
            };
        });

        Assert.Equal("calc.preset_calendar_missing", seen.ActiveNoteKey);
        Assert.Equal(seen.Expected, seen.ActiveNoteText);
        Assert.Contains("us-banking", seen.ActiveNoteText, StringComparison.Ordinal);
        Assert.Equal("pl", seen.Calendar);
        Assert.False(seen.HasResult);
        Assert.Equal(0, seen.Steps);
    }

    /// <summary>A list the engine could not give leaves "no calendar" alone, says why under the field in the
    /// interface language, and a scenario that needs a calendar says the list could not be read - not that
    /// the calendar is missing, which nobody checked.</summary>
    [Fact]
    public void A_list_that_could_not_be_read_leaves_no_calendar_and_says_why()
    {
        const string EngineSaid = "chrono calendars: no calendar folder (looked in C:\\x\\calendars) (calendars.folder_missing)";

        var seen = WpfTestHost.Invoke(() =>
        {
            var vm = new CalculatorViewModel(
                new FakeCalcEngine(),
                TestCatalogues.Library(TestCatalogues.Shipped()),
                new CalendarChoices(FakeCalendarSource.Failing(EngineSaid)));
            _ = vm.EnsureComputedAsync();
            vm.SelectedPreset = vm.Presets.Single(p => p.Info.Id == PaymentDue);

            return new
            {
                Calendars = vm.Calendars.Select(c => c.Id).ToList(),
                vm.CalendarError,
                vm.ActiveNoteKey,
                Expected = TextFormat.Translate(
                    "calc.cal.unreadable", TranslationKeyConverter.Resolve("calendars.err.folder_missing")),
            };
        });

        Assert.Equal([null], seen.Calendars);
        Assert.Equal(seen.Expected, seen.CalendarError);
        Assert.DoesNotContain("calendars.", seen.CalendarError, StringComparison.Ordinal);
        Assert.Equal("calc.preset_calendar_unchecked", seen.ActiveNoteKey);
    }

    /// <summary>A scenario whose calendar IS listed fills the builder and picks that calendar, matched without
    /// case the way the engine finds the file.</summary>
    [Fact]
    public void A_scenario_whose_calendar_is_listed_picks_it()
    {
        var vm = new CalculatorViewModel(
            new FakeCalcEngine(),
            TestCatalogues.Library(TestCatalogues.Shipped()),
            new CalendarChoices(new FakeCalendarSource(With(Shipped("pl"), Shipped("us-banking") with { Id = "US-Banking" }))));
        _ = vm.EnsureComputedAsync();

        vm.SelectedPreset = vm.Presets.Single(p => p.Info.Id == PaymentDue);

        Assert.Equal("US-Banking", vm.SelectedCalendar.Id);
        Assert.NotEqual("calc.preset_calendar_missing", vm.ActiveNoteKey);
        Assert.NotEmpty(vm.Steps);
    }
}
