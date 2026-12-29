using ChronoMock.Protocol;

namespace ChronoMock.Protocol.Tests;

/// <summary>
/// How long a core that was asked to end is waited for (ADR-40). Killing one that still puts services back
/// leaves that to the guard behind it, and waiting for one that hangs keeps the window from closing, so both
/// sides of the limit are held here on a clock the test moves by hand.
/// </summary>
public class EndPatienceTests
{
    private static readonly ServiceEvent Stopping = new()
    {
        V = ProtocolJson.ProtocolVersion,
        Name = "ExampleServer",
        Title = "Example server",
        News = "stopping",
    };

    private static readonly EndedEvent Ended = new() { V = ProtocolJson.ProtocolVersion, Clean = true };

    [Fact]
    public void An_ordinary_session_gets_two_seconds_from_the_moment_it_is_asked()
    {
        var clock = new HandClock();
        var patience = new EndPatience(clock);
        clock.Pass(TimeSpan.FromMinutes(5)); // the session itself, which is not part of the wait
        patience.Asked();
        Assert.Equal(TimeSpan.FromSeconds(2), patience.Left());

        // Its last events do not lengthen the wait: such a core has nothing left to do but leave.
        clock.Pass(TimeSpan.FromSeconds(1.5));
        patience.Heard(Ended);
        Assert.Equal(TimeSpan.FromSeconds(0.5), patience.Left());

        clock.Pass(TimeSpan.FromSeconds(1));
        Assert.True(patience.Left() <= TimeSpan.Zero, "a core past its time is waited for");
    }

    [Fact]
    public void A_core_that_puts_services_back_is_waited_for_as_long_as_it_says_so()
    {
        var clock = new HandClock();
        var patience = new EndPatience(clock);
        patience.Heard(Stopping); // on the way into the session
        clock.Pass(TimeSpan.FromMinutes(5));
        patience.Asked();
        Assert.Equal(CoreClient.QuietLimit, patience.Left());

        // Ten steps of ten seconds each: far past any fixed limit, and never silent for as long as the limit.
        for (var step = 0; step < 10; step++)
        {
            clock.Pass(TimeSpan.FromSeconds(10));
            Assert.True(patience.Left() > TimeSpan.Zero, $"given up on during step {step}");
            patience.Heard(Stopping);
        }

        clock.Pass(CoreClient.QuietLimit);
        Assert.True(patience.Left() <= TimeSpan.Zero, "a core that fell silent is waited for");
    }

    /// <summary>A clock that moves only when the test says so.</summary>
    private sealed class HandClock : TimeProvider
    {
        private long _ticks;

        public override long TimestampFrequency => TimeSpan.TicksPerSecond;

        public override long GetTimestamp() => _ticks;

        internal void Pass(TimeSpan time) => _ticks += time.Ticks;
    }
}
