using ChronoMock.App;

namespace ChronoMock.App.Tests;

/// <summary>
/// What the setup form asks of the core: the moment, the zone, the rate and the scaling options mapped to
/// the wire time. The session plan is built from the record the form gives, so the record is what these hold.
/// </summary>
public class SessionSetupTests
{
    [Fact]
    public void The_form_maps_the_inputs_to_the_wire()
    {
        var vm = new SessionViewModel();
        vm.Setup.Moment.DateText = "2040-06-15";
        vm.Setup.Moment.TimeText = "08:30";
        vm.Setup.SelectedZone = vm.Setup.Zones.First(z => z.BiasMinutes == 300); // UTC-05:00
        vm.Setup.SelectedMode = vm.Setup.Modes.First(m => m.Mode == "frozen");

        var time = vm.Setup.Current.Time();

        Assert.Equal("absolute", time.Moment.Kind);
        Assert.Equal("2040-06-15T08:30:00", time.Moment.Local); // canonicalised to the 'T' form
        Assert.Equal(300, time.Moment.TzBiasMin);
        Assert.Equal("frozen", time.Mode);
        Assert.Null(time.Multiplier);
        Assert.True(time.ScaleDuration); // on by default in the window, opt-in on the command line
        Assert.False(time.ScaleQpc); // off by default (ADR-2)
        Assert.False(time.ScaleWaits); // off by default (ADR-37)
    }

    [Fact]
    public void The_form_carries_the_scale_duration_toggle()
    {
        // The toggle (chrono-mock 11.1 pt 4) flows to the wire so a duration-based target - a countdown,
        // an animation - can be sped up with the multiplier, not just the wall clock.
        var vm = new SessionViewModel { Setup = { ScaleDuration = true } };
        Assert.True(vm.Setup.Current.Time().ScaleDuration);

        vm.Setup.ScaleDuration = false;
        Assert.False(vm.Setup.Current.Time().ScaleDuration);
    }

    [Fact]
    public void The_form_carries_the_scale_qpc_toggle()
    {
        // The QPC toggle (A3, ADR-2 reversal) flows to the wire so a QPC-based timer (Python monotonic,
        // .NET Stopwatch, Java nanoTime) accelerates with the multiplier too. Separate from scale_duration.
        var vm = new SessionViewModel { Setup = { ScaleQpc = true, ScaleDuration = false } };
        Assert.True(vm.Setup.Current.Time().ScaleQpc);
        Assert.False(vm.Setup.Current.Time().ScaleDuration); // independent of scale_duration

        vm.Setup.ScaleQpc = false;
        Assert.False(vm.Setup.Current.Time().ScaleQpc);
    }

    /// <summary>The time limits run on the clock the timers option speeds up, and the core refuses a start that
    /// asks for them alone. So the form cannot hold that: the box greys out and clears with the one it rides on,
    /// and a record edited to say it is read without it.</summary>
    [Fact]
    public void Time_limits_go_only_with_the_timers()
    {
        var vm = new SessionViewModel { Setup = { ScaleWaits = true } };
        Assert.True(vm.Setup.Current.Time().ScaleWaits);
        Assert.True(vm.Setup.ScaleWaitsEnabled);
        Assert.False(vm.Setup.LeavesTimers);

        var told = new List<string?>();
        vm.Setup.PropertyChanged += (_, change) => told.Add(change.PropertyName);
        vm.Setup.ScaleDuration = false;

        Assert.False(vm.Setup.ScaleWaits);
        Assert.False(vm.Setup.ScaleWaitsEnabled);
        Assert.True(vm.Setup.LeavesTimers);
        string[] shown = [nameof(SetupViewModel.ScaleWaits), nameof(SetupViewModel.ScaleWaitsEnabled), nameof(SetupViewModel.LeavesTimers)];
        Assert.Empty(shown.Except(told));

        vm.Setup.ScaleDuration = true;
        Assert.False(vm.Setup.ScaleWaits); // ticking the timers again asks for nothing more

        vm.Setup.Load(new SessionRecord
        {
            TargetPath = @"C:\apps\ledger.exe",
            MomentLocal = "2038-01-19T03:14:07",
            TzBiasMin = 0,
            Mode = "flow",
            Verdict = "works",
            EndedAtUtc = "2031-05-06T12:00:00Z",
            ScaleDuration = false,
            ScaleWaits = true,
        });
        Assert.False(vm.Setup.Current.Time().ScaleWaits);
    }
}
