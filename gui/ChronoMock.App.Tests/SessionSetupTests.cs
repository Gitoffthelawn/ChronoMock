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
        Assert.False(time.ScaleDuration); // off by default
        Assert.False(time.ScaleQpc); // off by default (ADR-2)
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
        var vm = new SessionViewModel { Setup = { ScaleQpc = true } };
        Assert.True(vm.Setup.Current.Time().ScaleQpc);
        Assert.False(vm.Setup.Current.Time().ScaleDuration); // independent of scale_duration

        vm.Setup.ScaleQpc = false;
        Assert.False(vm.Setup.Current.Time().ScaleQpc);
    }
}
