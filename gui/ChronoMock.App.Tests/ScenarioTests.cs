using ChronoMock.App;
using ChronoMock.App.Calc;

namespace ChronoMock.App.Tests;

/// <summary>
/// The substitution panel's scenario list (chrono-mock 7.1 pt 2): which presets it offers, which it says
/// it cannot offer, and how a chosen scenario relates to the date field. Evaluating one spawns the engine,
/// so that path is proven live rather than here - everything around it is pure and asserted. The list is
/// the engine's answer for the shipped catalogue (<see cref="TestCatalogues.Shipped"/>), as it is in the app.
/// </summary>
public class ScenarioTests
{
    private static ScenarioCatalogue Shipped()
        => ScenarioCatalog.From(TestCatalogues.Shipped().Presets.Select(PresetInfo.From));

    /// <summary>A panel over the shipped catalogue, read as the window reads it once it is shown.</summary>
    private static async Task<SessionViewModel> Panel()
    {
        var vm = new SessionViewModel(
            new InMemorySessionHistoryStore(), scenarios: TestCatalogues.Picker(TestCatalogues.Shipped()));
        await vm.Setup.EnsureScenariosAsync();
        return vm;
    }

    [Fact]
    public void The_list_offers_substitution_presets_and_never_calculator_only_ones()
    {
        var catalogue = Shipped();

        // year-rollover is substitution-only: the panel MUST still offer it, which is the whole reason a
        // scenario is evaluated through unpacked steps rather than through `calc --preset` (that path
        // refuses it). age-of-majority is calculator-only and must not appear.
        Assert.Contains(catalogue.Ready, s => s.Id == "year-rollover");
        Assert.Contains(catalogue.Ready, s => s.Id == "month-end"); // applies_to: both
        Assert.DoesNotContain(catalogue.Ready, s => s.Id == "age-of-majority");
        Assert.DoesNotContain(catalogue.Ready, s => s.Id == "payment-due-business-days");
    }

    [Fact]
    public void A_parametric_preset_is_counted_rather_than_silently_dropped()
    {
        var catalogue = Shipped();

        // trial-first-day-after applies to substitution but takes parameters, so it cannot be one click.
        Assert.DoesNotContain(catalogue.Ready, s => s.Id == "trial-first-day-after");
        Assert.True(catalogue.NeedingParameters > 0, "the panel must be able to say these exist (rule 6)");
        Assert.All(catalogue.Ready, s => Assert.False(s.Info.IsParametric));
    }

    [Fact]
    public void Scenarios_are_ordered_invariantly_so_the_list_is_the_same_on_every_machine()
    {
        var names = Shipped().Ready.Select(s => s.DisplayName).ToList();
        Assert.Equal(names.OrderBy(n => n, StringComparer.InvariantCulture), names);
    }

    [Fact]
    public async Task A_view_model_with_no_catalogue_offers_nothing_and_says_the_list_is_empty()
    {
        var vm = new SessionViewModel();

        // Nothing is read until the window asks - a view model built in a test starts nothing.
        Assert.True(vm.Setup.ScenarioPicker.Status.IsReading);
        await vm.Setup.EnsureScenariosAsync();

        Assert.Empty(vm.Setup.ScenarioPicker.Visible);
        Assert.False(vm.Setup.ScenarioPicker.HasScenarios);
        Assert.False(vm.Setup.ScenarioPicker.HasNeedingParameters);
        Assert.True(vm.Setup.ScenarioPicker.Status.IsEmpty, "no scenarios is said, not hidden (R4/18)");
    }

    [Fact]
    public async Task Editing_the_date_by_hand_drops_the_scenario_selection()
    {
        // Otherwise the panel would keep naming a scenario whose moment is no longer in the field.
        var vm = await Panel();
        var scenario = vm.Setup.ScenarioPicker.Visible.First(s => s.Id == "year-rollover");

        vm.Setup.SelectedScenario = scenario;
        Assert.NotNull(vm.Setup.SelectedScenario);
        Assert.Equal(scenario.DisplayExplains, vm.Setup.ScenarioExplains);

        vm.Setup.Moment.LoadCanonical("2030-01-01T00:00:00");

        Assert.Null(vm.Setup.SelectedScenario);
        Assert.Equal(string.Empty, vm.Setup.ScenarioExplains);
    }

    /// <summary>
    /// The folded catalogue's header shows the chosen scenario, the number on offer, or why there is no list
    /// yet - one at a time, in one cell - so the state has to say each half out loud. A header that went
    /// blank, or showed two of them over each other, would be the one thing a folded section may not do.
    /// </summary>
    [Fact]
    public async Task The_scenario_header_shows_the_choice_or_the_count_and_announces_both()
    {
        var vm = new SessionViewModel(
            new InMemorySessionHistoryStore(), scenarios: TestCatalogues.Picker(TestCatalogues.Shipped()));
        var announced = new List<string>();
        vm.Setup.ScenarioPicker.PropertyChanged += (_, e) => announced.Add(e.PropertyName ?? string.Empty);

        // Not read yet: neither the choice nor a count - the "reading" line has the cell.
        Assert.False(vm.Setup.HasSelectedScenario);
        Assert.False(vm.Setup.ScenarioPicker.ShowsCount);

        await vm.Setup.EnsureScenariosAsync();
        Assert.True(vm.Setup.ScenarioPicker.ShowsCount);
        Assert.Contains(nameof(ScenarioPicker.ShowsCount), announced);

        announced.Clear();
        vm.Setup.SelectedScenario = vm.Setup.ScenarioPicker.Visible.First(s => s.Id == "year-rollover");

        Assert.True(vm.Setup.HasSelectedScenario);
        Assert.False(vm.Setup.ScenarioPicker.ShowsCount);
        Assert.Contains(nameof(ScenarioPicker.ShowsCount), announced);

        // And back, through the path that clears it rather than the setter.
        announced.Clear();
        vm.Setup.Moment.LoadCanonical("2030-01-01T00:00:00");

        Assert.True(vm.Setup.ScenarioPicker.ShowsCount);
        Assert.Contains(nameof(ScenarioPicker.ShowsCount), announced);
    }

    [Fact]
    public async Task A_scenario_says_so_when_the_engine_is_not_available()
    {
        // No CalcClient injected: the panel reports it instead of leaving the old date and going quiet.
        var vm = await Panel();

        vm.Setup.SelectedScenario = vm.Setup.ScenarioPicker.Visible.First();

        Assert.True(vm.Setup.HasScenarioError);
        Assert.Equal("scenario.engine_missing", vm.Setup.ScenarioErrorKey);
    }

    [Fact]
    public async Task Choosing_a_scenario_never_starts_a_session_nor_changes_the_time_mode()
    {
        var vm = await Panel();
        var mode = vm.Setup.SelectedMode;

        vm.Setup.SelectedScenario = vm.Setup.ScenarioPicker.Visible.First();

        Assert.Equal(SessionStatusKind.Idle, vm.StatusKind); // rule 7: fills the form, never starts
        Assert.Same(mode, vm.Setup.SelectedMode); // "when" and "how fast" are separate axes
    }

    [Fact]
    public async Task Pressing_enter_in_the_filter_chooses_the_first_scenario_it_left_standing()
    {
        var vm = await Panel();
        var wholeCatalogueFirst = vm.Setup.ScenarioPicker.Visible[0];

        // Narrow so the first STANDING hit is not the first of the whole list, or the test could not tell
        // the behaviour from "always pick index 0 of the catalogue". The guard makes a bad narrowing loud
        // rather than a false pass.
        var narrowed = vm.Setup.ScenarioPicker.Visible[^1];
        vm.Setup.ScenarioPicker.Filter = narrowed.DisplayName;
        Assert.NotSame(wholeCatalogueFirst, vm.Setup.ScenarioPicker.Visible[0]);

        vm.Setup.ChooseFirstScenario();

        Assert.Same(vm.Setup.ScenarioPicker.Visible[0], vm.Setup.SelectedScenario);
    }

    [Fact]
    public async Task Choosing_the_first_hit_takes_the_same_path_a_click_does()
    {
        // It goes through SelectedScenario, so it fills the explanation line and starts nothing (rule 7) -
        // the keyboard and the mouse must not be two different ways of choosing.
        var vm = await Panel();
        var first = vm.Setup.ScenarioPicker.Visible[0];

        vm.Setup.ChooseFirstScenario();

        Assert.Same(first, vm.Setup.SelectedScenario);
        Assert.Equal(first.DisplayExplains, vm.Setup.ScenarioExplains);
        Assert.Equal(SessionStatusKind.Idle, vm.StatusKind);
    }

    [Fact]
    public async Task Pressing_enter_on_an_empty_result_leaves_a_chosen_scenario_standing()
    {
        // The filter is deliberately allowed to leave a choice standing (ScenarioPicker), so Enter on a
        // list showing nothing must not undo it - a search box that silently changed what the target is
        // about to see would be the exact fault the picker's design avoids.
        var vm = await Panel();
        vm.Setup.SelectedScenario = vm.Setup.ScenarioPicker.Visible.First(s => s.Id == "year-rollover");
        var chosen = vm.Setup.SelectedScenario;

        vm.Setup.ScenarioPicker.Filter = "no scenario is called this";
        Assert.Empty(vm.Setup.ScenarioPicker.Visible);

        vm.Setup.ChooseFirstScenario();

        Assert.Same(chosen, vm.Setup.SelectedScenario);
    }

    [Fact]
    public void A_scenario_is_computed_in_the_session_zone_and_not_through_the_preset_flag()
    {
        var scenario = Shipped().Ready.First(s => s.Id == "year-rollover");

        var args = ScenarioMoment.BuildArgs(scenario, zoneBiasMinutes: 300); // UTC-05:00

        // The session zone travels with the request (rule 2) - without it the engine answers in the HOST's
        // zone, which is a different calendar day either side of midnight.
        Assert.Contains("--zone", args);
        Assert.Equal("-05:00", args[args.ToList().IndexOf("--zone") + 1]);

        // Exactly ONE, asserted since the calculator gained its own base-zone picker: both surfaces now go
        // through the same builder, and a second flag here would mean one of them appends its own. The
        // engine would take the last, so the wrong zone would win silently rather than fail.
        Assert.Single(args, a => a == "--zone");

        // Evaluated as explicit steps: `calc --preset` gates on applies_to and refuses this very preset.
        Assert.DoesNotContain("--preset", args);
        Assert.Contains("--base", args);
        Assert.Contains("--snap", args);

        // A preset without a zone step gets no step back into the session zone (R4-S12).
        Assert.DoesNotContain("--to-zone", args);
    }

    [Fact]
    public void A_zone_step_in_a_scenario_is_brought_back_into_the_session_zone()
    {
        // "The start of the month in +05:45": the zone step decides where the snap counts. The engine
        // answers in the last zone named, so without a step back the session got the +05:45 wall clock
        // read in its own zone - 5 h 45 min away from the preset's instant (R4-S12). No shipped preset has
        // a zone step, so this one is written as the engine writes it.
        var catalogue = TestCatalogues.With(
            """
            { "id": "zone-probe", "applies_to": "substitution", "market": null, "calendar": null,
              "name": { "en": "zone-probe" }, "explains": { "en": "zone-probe" }, "parameters": [],
              "moment": { "base": { "kind": "today" },
                          "steps": [ { "kind": "zone", "offset": "+05:45" }, { "kind": "snap", "target": "som" } ] } }
            """);
        var info = PresetInfo.From(catalogue.Presets[0]);
        var scenario = new ScenarioItem("zone-probe", "zone-probe", "zone-probe", info);

        var args = ScenarioMoment.BuildArgs(scenario, zoneBiasMinutes: 300).ToList(); // UTC-05:00

        var zones = args.Select((a, i) => (a, i)).Where(p => p.a == "--to-zone").Select(p => args[p.i + 1]).ToList();
        Assert.Equal(["+05:45", "-05:00"], zones);
        Assert.True(args.IndexOf("--snap") < args.LastIndexOf("--to-zone"), "the step back comes after every preset step");
    }

    [Theory]
    [InlineData(StepKind.Shift, "--shift", "+1d")]
    [InlineData(StepKind.Snap, "--snap", "eom")]
    [InlineData(StepKind.Nearest, "--nearest", "nbd")]
    [InlineData(StepKind.SetTime, "--set-time", "23:59:59")]
    [InlineData(StepKind.Zone, "--to-zone", "+00:00")]
    public void Each_step_kind_maps_to_its_calc_flag(StepKind kind, string flag, string value)
    {
        // The single mapping the builder and the scenario list share - two spellings of one grammar would
        // drift, and the drift would only ever show up as a wrong date.
        var args = UnpackedMoment.StepArgs(new UnpackedStep(kind));

        Assert.Equal([flag, value], args);
    }
}
