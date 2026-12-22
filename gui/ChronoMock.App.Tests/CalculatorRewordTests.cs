using System.Windows;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;

namespace ChronoMock.App.Tests;

/// <summary>
/// The calculator's answers when the language of the window changes under them: the same answers in other
/// words, whatever has been typed or pressed since they were asked for.
/// </summary>
public class CalculatorRewordTests
{
    /// <summary>An answer is shown again, not computed again, so it goes by what it was asked with. The format
    /// typed and the zone picked since have no answer yet.</summary>
    [Fact]
    public async Task An_answer_shown_again_keeps_the_format_and_the_zone_it_was_asked_with()
    {
        await WpfTestHost.RunAsync(async () =>
        {
            var model = new CalculatorViewModel(new FakeCalcEngine(args => args.Contains("--analyze")
                ? CalcResults.Instant("2023-11-14T22:13:20", "22:13:20", 0)
                : CalcResults.Moment("2026-01-01T00:00:00", custom: new FakeCalcEngine.Question(args).ValueOf("--format"))));
            await model.EnsureComputedAsync();
            model.CustomFormatMask = "yyyy";
            await CalculatorAnswerTests.Until(
                () => model.CustomFormatRow.Value == "yyyy" && !model.IsResultStale && !model.Analysis.IsAnalysisStale, "the first answers");
            var zoneLine = model.Analysis.AnalysisZoneLine;
            Assert.Contains(TranslationKeyConverter.Resolve("zone.host"), zoneLine, StringComparison.Ordinal);

            model.CustomFormatMask = "yyyy-MM";
            model.SelectedBaseZone = model.BaseZones.First(z => !z.IsHost && z.BiasMinutes != 0);
            model.Reword();

            Assert.True(model.IsResultStale && model.Analysis.IsAnalysisStale); // not answered yet - not vacuous
            Assert.Equal(("yyyy", "yyyy"), (model.CustomFormatRow.Label, model.CustomFormatRow.Value));
            Assert.Equal(zoneLine, model.Analysis.AnalysisZoneLine);

            await CalculatorAnswerTests.Until(() => !model.IsResultStale && !model.Analysis.IsAnalysisStale, "the answers to the new input");
            Assert.Equal("yyyy-MM", model.CustomFormatRow.Label);
            Assert.NotEqual(zoneLine, model.Analysis.AnalysisZoneLine);
            return true;
        });
    }

    /// <summary>A press that waits for a fresh result holds its row. Rows made anew by the switch left it with
    /// one that is gone, and it copied nothing.</summary>
    [Fact]
    public async Task A_copy_waiting_for_a_fresh_result_outlives_the_switch()
    {
        await WpfTestHost.RunAsync(async () =>
        {
            var model = new CalculatorViewModel(new FakeCalcEngine(CalculatorSheetEngine.Answer));
            await model.EnsureComputedAsync();
            Assert.False(model.IsResultStale);
            var rows = model.Formats.ToList();
            var english = rows.Select(r => r.Label).ToList();
            model.CustomFormatMask = "yyyy"; // the same moment again, not answered yet
            var copying = model.CopyValueAsync(rows[0]);
            Assert.False(copying.IsCompleted);
            try
            {
                Assert.Null(LanguageSwitch.To(Application.Current, "pl", model.Reword));

                Assert.Equal(rows, model.Formats);
                Assert.Equal(rows.Select(r => TranslationKeyConverter.Resolve(r.LabelKey)), rows.Select(r => r.Label));
                Assert.NotEqual(english, rows.Select(r => r.Label));
                Assert.Equal(rows[0].Value, await copying);
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
            }

            return true;
        });
    }
}
