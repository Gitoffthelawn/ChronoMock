using System.IO;
using ChronoMock.App;
using static ChronoMock.App.Tests.SessionSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// The setup form: what it starts with, when it lets a session start and why it does not, and the
/// applications it remembers. Choosing or filling anything here never starts one (rule 7).
/// </summary>
public class SetupViewModelTests
{
    [Fact]
    public void State_syncs_the_mode_dropdown_to_the_live_multiplier()
    {
        var vm = new SessionViewModel(); // default mode is flow

        vm.Apply(State("2038-01-19T03:14:07", "2026-08-24T20:30:00", bias: 0, multiplier: 1440));

        // The dropdown reflects the live speed when it matches a preset, so it never drifts from reality.
        Assert.Equal(1440, vm.Setup.SelectedMode.Multiplier);
    }

    [Fact]
    public void Choosing_a_target_enables_start_and_shows_its_file_name()
    {
        var vm = new SessionViewModel();
        Assert.False(vm.Setup.CanStart);

        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");

        Assert.True(vm.Setup.HasTarget);
        Assert.Equal("Ledger.exe", vm.Setup.TargetName);
        Assert.True(vm.Setup.CanStart);
    }

    [Fact]
    public void Defaults_the_zone_and_mode_to_the_shipped_values()
    {
        var vm = new SessionViewModel();

        // 🔴 UTC since 2026-09-12, and UTC+02:00 before it. The old default was one market's summer time,
        // read on a first run as somebody's local clock without saying whose, out of a list that covers
        // Poland and the United States only. It also makes the shipped MOMENT true: 2038-01-19T03:14:07 is
        // the 32-bit boundary in UTC and was two hours past it at +02:00.
        Assert.Equal(0, vm.Setup.SelectedZone.BiasMinutes);

        // 🔴 Real speed since 2026-09-12, and x60 before that. The tool's promise is that an application sees
        // a different DATE - running it sixty times faster as well is the second feature, and a first run
        // used to get it without asking. The null multiplier is asserted as well as the mode, because
        // "flow" with a number attached would send a rate the panel is not showing.
        Assert.Equal("flow", vm.Setup.SelectedMode.Mode);
        Assert.Null(vm.Setup.SelectedMode.Multiplier);
        Assert.True(vm.Setup.Moment.IsValid);
    }

    [Theory]
    [InlineData("2038-01-19", "03:14:07", true)]
    [InlineData("2038-01-19", "", true)]        // date only - the time defaults to midnight
    [InlineData("2038-02-29", "00:00", false)]  // 2038 is not a leap year
    [InlineData("not a date", "", false)]
    [InlineData("", "", false)]
    public void Moment_validity_follows_the_fields(string date, string time, bool valid)
    {
        var vm = new SessionViewModel();
        vm.Setup.Moment.DateText = date;
        vm.Setup.Moment.TimeText = time;
        Assert.Equal(valid, vm.Setup.Moment.IsValid);
    }

    [Fact]
    public void An_invalid_moment_disables_start_even_with_a_target()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        Assert.True(vm.Setup.CanStart);

        vm.Setup.Moment.DateText = "nonsense";

        Assert.False(vm.Setup.Moment.IsValid);
        Assert.False(vm.Setup.CanStart);
    }

    /// <summary>
    /// Every refusal has words, and they are exactly the refusals.
    /// </summary>
    /// <remarks>
    /// 🔴 The footer used to name one of the three: with an application chosen and a date that does not
    /// parse it printed nothing at all, because the contract line has no moment to show either. A disabled
    /// button and no account of itself. The pairing with CanStart is asserted at every step rather than
    /// once, because the two are read by one footer and a screen where they disagree either refuses
    /// silently or explains a refusal that is not happening.
    /// </remarks>
    [Fact]
    public void Start_has_a_reason_for_every_refusal_and_none_when_it_is_not_refusing()
    {
        var vm = new SessionViewModel();

        Assert.False(vm.Setup.CanStart);
        Assert.True(vm.Setup.HasStartRefusal);
        Assert.Equal("setup.needs_target", vm.Setup.StartRefusalKey);

        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");

        Assert.True(vm.Setup.CanStart);
        Assert.False(vm.Setup.HasStartRefusal);
        Assert.Equal(string.Empty, vm.Setup.StartRefusalKey);

        // The case the footer used to meet in silence.
        vm.Setup.Moment.DateText = "2038-02-31";

        Assert.False(vm.Setup.Moment.IsValid);
        Assert.False(vm.Setup.CanStart);
        Assert.True(vm.Setup.HasStartRefusal);
        Assert.Equal("setup.needs_moment", vm.Setup.StartRefusalKey);

        vm.Setup.Moment.DateText = "2038-01-19";

        Assert.True(vm.Setup.CanStart);
        Assert.False(vm.Setup.HasStartRefusal);
    }

    /// <summary>
    /// A reason that arrives after the button is already grey is a reason nobody reads.
    /// </summary>
    [Fact]
    public void The_refusal_reason_is_announced_wherever_the_button_state_is()
    {
        var vm = new SessionViewModel();
        var announced = new List<string>();
        vm.Setup.PropertyChanged += (_, e) => announced.Add(e.PropertyName ?? string.Empty);

        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");

        Assert.Contains(nameof(SetupViewModel.CanStart), announced);
        Assert.Contains(nameof(SetupViewModel.StartRefusalKey), announced);
        Assert.Contains(nameof(SetupViewModel.HasStartRefusal), announced);

        announced.Clear();
        vm.Setup.Moment.DateText = "2038-02-31";

        Assert.Contains(nameof(SetupViewModel.CanStart), announced);
        Assert.Contains(nameof(SetupViewModel.StartRefusalKey), announced);
        Assert.Contains(nameof(SetupViewModel.HasStartRefusal), announced);
    }

    /// <summary>
    /// The launch fields live inside the speed section now, so its folded header has to say they are set.
    /// A header that went on reading "×1" over a session carrying arguments would be folding turned into
    /// hiding, which is the one thing a summary may not do.
    /// </summary>
    [Fact]
    public void Setting_an_argument_or_a_folder_announces_it_for_the_folded_header()
    {
        var vm = new SessionViewModel();

        Assert.False(vm.Setup.HasTargetArgs);
        Assert.False(vm.Setup.HasWorkingFolder);

        var announced = new List<string>();
        vm.Setup.PropertyChanged += (_, e) => announced.Add(e.PropertyName ?? string.Empty);

        vm.Setup.TargetArgs = "--seed 7";
        vm.Setup.WorkingFolder = @"C:\apps\data";

        Assert.True(vm.Setup.HasTargetArgs);
        Assert.True(vm.Setup.HasWorkingFolder);
        Assert.Contains(nameof(SetupViewModel.HasTargetArgs), announced);
        Assert.Contains(nameof(SetupViewModel.HasWorkingFolder), announced);

        // And back, because a chip that appears and never leaves is worse than no chip.
        announced.Clear();
        vm.Setup.TargetArgs = string.Empty;
        vm.Setup.WorkingFolder = string.Empty;

        Assert.False(vm.Setup.HasTargetArgs);
        Assert.False(vm.Setup.HasWorkingFolder);
        Assert.Contains(nameof(SetupViewModel.HasTargetArgs), announced);
        Assert.Contains(nameof(SetupViewModel.HasWorkingFolder), announced);
    }

    /// <summary>Reaching the web pages inside the application is on for a fresh form, and the folded
    /// header's chip is the opt-out's, so it announces itself when the box is unticked (docs/09).</summary>
    [Fact]
    public void Reaching_the_embedded_pages_is_on_by_default_and_the_chip_shows_the_opt_out()
    {
        var vm = new SessionViewModel();
        var announced = new List<string>();
        vm.Setup.PropertyChanged += (_, e) => announced.Add(e.PropertyName ?? string.Empty);

        Assert.True(vm.Setup.ReachEmbedded);
        Assert.False(vm.Setup.LeavesEmbeddedPages);

        vm.Setup.ReachEmbedded = false;

        Assert.True(vm.Setup.LeavesEmbeddedPages);
        Assert.Contains(nameof(SetupViewModel.LeavesEmbeddedPages), announced);
        Assert.True(vm.BuildRecord().Embedded == false);
    }

    // Recent targets (chrono-mock 7.1 pt 1). The list is a view over the history, so these pin down what
    // it takes from there, what it does NOT take, and that picking one only fills the form (rule 7).

    [Fact]
    public void Recent_targets_seed_from_history_newest_first_without_repeats()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha")); // oldest
        store.Append(HistoryRecord("Beta"));
        store.Append(HistoryRecord("Alpha")); // Alpha run again - one entry, at its newest position

        var vm = new SessionViewModel(store);

        Assert.Equal([@"C:\apps\Alpha.exe", @"C:\apps\Beta.exe"], vm.Setup.RecentTargets.Select(t => t.FullPath));
        Assert.True(vm.Setup.HasRecentTargets);
    }

    [Fact]
    public void Recent_targets_seeded_from_history_stop_at_the_cap()
    {
        var store = new InMemorySessionHistoryStore();
        for (int i = 0; i < RecentTargetLimits.Max + 4; i++)
        {
            store.Append(HistoryRecord($"App{i}"));
        }

        var vm = new SessionViewModel(store);

        Assert.Equal(RecentTargetLimits.Max, vm.Setup.RecentTargets.Count);
        Assert.Equal($@"C:\apps\App{RecentTargetLimits.Max + 3}.exe", vm.Setup.RecentTargets[0].FullPath); // newest
    }

    [Fact]
    public void A_history_record_without_a_target_path_is_not_offered_as_a_recent_target()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha") with { TargetPath = string.Empty });

        var vm = new SessionViewModel(store);

        Assert.Empty(vm.Setup.RecentTargets); // an entry that could not be run is not a shortcut
        Assert.False(vm.Setup.HasRecentTargets);
    }

    [Fact]
    public void Choosing_a_target_moves_it_to_the_head_and_becomes_the_selection()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha"));
        store.Append(HistoryRecord("Beta")); // newest, so it seeds at the head
        var vm = new SessionViewModel(store);

        vm.Setup.SetTarget(@"C:\APPS\ALPHA.EXE"); // same file, different spelling - Windows paths ignore case

        Assert.Equal(2, vm.Setup.RecentTargets.Count); // no duplicate entry for the other spelling
        Assert.Equal(@"C:\apps\Alpha.exe", vm.Setup.RecentTargets[0].FullPath);
        Assert.Same(vm.Setup.RecentTargets[0], vm.Setup.SelectedTarget);
    }

    [Fact]
    public void Choosing_a_new_target_adds_it_and_drops_the_oldest_beyond_the_cap()
    {
        var store = new InMemorySessionHistoryStore();
        for (int i = 0; i < RecentTargetLimits.Max; i++)
        {
            store.Append(HistoryRecord($"App{i}"));
        }

        var vm = new SessionViewModel(store);
        vm.Setup.SetTarget(@"C:\apps\Fresh.exe");

        Assert.Equal(RecentTargetLimits.Max, vm.Setup.RecentTargets.Count);
        Assert.Equal(@"C:\apps\Fresh.exe", vm.Setup.RecentTargets[0].FullPath);
        Assert.DoesNotContain(vm.Setup.RecentTargets, t => t.FullPath == @"C:\apps\App0.exe"); // the oldest went
        Assert.Same(vm.Setup.RecentTargets[0], vm.Setup.SelectedTarget); // the head is never the entry dropped
    }

    [Fact]
    public void Selecting_a_recent_target_chooses_it_and_does_not_start_a_session()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha"));
        store.Append(HistoryRecord("Beta"));
        var vm = new SessionViewModel(store);

        vm.Setup.SelectedTarget = vm.Setup.RecentTargets.Single(t => t.FullPath == @"C:\apps\Alpha.exe");

        Assert.Equal(@"C:\apps\Alpha.exe", vm.Setup.TargetPath);
        Assert.Equal("Alpha.exe", vm.Setup.TargetName);
        Assert.Equal(SessionStatusKind.Idle, vm.StatusKind); // rule 7: fills the target, never starts
    }

    [Fact]
    public void A_cleared_selection_does_not_unchoose_the_target()
    {
        // WPF nulls SelectedItem while the list is re-ordered - that must not read as a user action.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");

        vm.Setup.SelectedTarget = null;

        Assert.Equal(@"C:\apps\Ledger.exe", vm.Setup.TargetPath);
        Assert.NotNull(vm.Setup.SelectedTarget);
    }

    [Fact]
    public async Task Clearing_the_history_leaves_the_recent_targets_alone()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha"));
        var vm = new SessionViewModel(store);
        vm.Setup.SetTarget(@"C:\apps\Alpha.exe");

        await vm.History.ClearAsync();

        // Dropping the entry would blank the box while TargetPath still holds that very target.
        Assert.Equal(@"C:\apps\Alpha.exe", Assert.Single(vm.Setup.RecentTargets).FullPath);
        Assert.Same(vm.Setup.RecentTargets[0], vm.Setup.SelectedTarget);
    }

    [Fact]
    public async Task Refreshing_the_recent_targets_marks_the_ones_whose_file_is_gone()
    {
        var present = Path.Combine(Path.GetTempPath(), $"chrono-recent-{Guid.NewGuid():N}.exe");
        await File.WriteAllTextAsync(present, string.Empty, TestContext.Current.CancellationToken);
        try
        {
            var vm = new SessionViewModel();
            vm.Setup.SetTarget(Path.Combine(Path.GetTempPath(), $"chrono-gone-{Guid.NewGuid():N}.exe"));
            vm.Setup.SetTarget(present);

            await vm.Setup.RefreshRecentTargetsAsync();

            Assert.False(vm.Setup.RecentTargets.Single(t => t.FullPath == present).IsMissing);
            Assert.True(vm.Setup.RecentTargets.Single(t => t.FullPath != present).IsMissing);
        }
        finally
        {
            File.Delete(present);
        }
    }
}
