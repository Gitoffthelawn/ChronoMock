using System.Windows;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;
using ChronoMock.App.Settings;
using ChronoMock.App.Views;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// The part of the contact sheet about holiday calendars: what the window says about the one chosen, in each
/// language, checked lately and years ago, and what it says when the one asked for is not there. Written by
/// the same tool as <see cref="StateSheetTests"/> and left out of the hermetic gate like it.
/// </summary>
[Trait("Category", "Integration")]
public class CalendarSheetTests
{
    private const string PaymentDue = "payment-due-business-days"; // counts in us-banking

    /// <summary>The calendar with the longest name and one with the longest note.</summary>
    private static readonly string[] Longest = ["gb-northern-ireland", "fr"];

    private static async Task<CalculatorView> Calculator(CalendarChoices calendars, string? preset = null)
    {
        var vm = new CalculatorViewModel(
            new FakeCalcEngine(CalculatorSheetEngine.Answer), TestCatalogues.Library(TestCatalogues.Shipped()), calendars);
        var view = new CalculatorView { DataContext = vm };
        await vm.EnsureComputedAsync();
        if (preset is not null)
        {
            vm.SelectedPreset = vm.Presets.Single(p => p.Info.Id == preset);
        }

        return view;
    }

    [Theory]
    [InlineData("en")]
    [InlineData("pl")]
    public async Task The_calendar_chosen_renders_fresh_and_outdated(string language)
    {
        var written = await WpfTestHost.RunAsync(async () =>
        {
            LocalizationService.Apply(Application.Current, language);
            try
            {
                var total = 0;
                foreach (var id in Longest)
                {
                    foreach (var (age, years) in new[] { ("fresh", 0), ("outdated", 4) })
                    {
                        var today = new ManualClock(new DateTimeOffset(2026 + years, 12, 28, 12, 0, 0, TimeSpan.Zero));
                        total += StateSheetTests.Rendered(
                            $"calculator-calendar-{id}-{age}-{language}", await Calculator(TestCatalogues.OfferedCalendars(id, today)));

                        var keeper = new SettingsKeeper(new InMemorySettingsStore(new AppSettings { StartCalendar = id }));
                        var dialog = new SettingsDialog(
                            new SettingsViewModel(keeper, TestCatalogues.OfferedCalendars(id, today), _ => null));
                        total += StateSheetTests.Rendered($"settings-calendar-{id}-{age}-{language}", (FrameworkElement)dialog.Content);
                    }
                }

                return total;
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
            }
        });

        Assert.True(written > 0);
    }

    /// <summary>R5-P12: a scenario that counts in a calendar the engine does not list, and the same scenario when
    /// the list could not be read at all - the field then says why.</summary>
    [Fact]
    public async Task A_scenario_without_its_calendar_renders_what_is_missing()
    {
        var written = await WpfTestHost.RunAsync(async () =>
        {
            var shipped = TestCatalogues.ShippedCalendars();
            var withoutBanking = shipped with { Calendars = [.. shipped.Calendars.Where(c => c.Id != "us-banking")] };
            var missing = await Calculator(new CalendarChoices(new FakeCalendarSource(withoutBanking)), PaymentDue);
            var unreadable = await Calculator(
                new CalendarChoices(FakeCalendarSource.Failing(
                    "chrono calendars: no calendar folder (looked in C:\\Chrono Mock\\calendars) (calendars.folder_missing)")),
                PaymentDue);
            return StateSheetTests.Rendered("calculator-preset-calendar-missing", missing)
                + StateSheetTests.Rendered("calculator-calendars-unreadable", unreadable);
        });

        Assert.True(written > 0);
    }
}
