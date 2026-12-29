namespace ChronoMock.Protocol;

/// <summary>
/// How long a core that was asked to end is waited for before it is stopped. An ordinary session ends within
/// the two seconds the core plans its own end by (ADR-20). One that took in Windows services stops and starts
/// them first, which takes as long as they need - so it is waited for as long as it goes on saying so, and
/// given up on only when it falls silent for as long as a running session would be (ADR-40).
/// </summary>
internal sealed class EndPatience(TimeProvider clock)
{
    /// <summary>What an ordinary session gets from the moment it is asked.</summary>
    internal static readonly TimeSpan Ordinary = TimeSpan.FromSeconds(2);

    private readonly Lock _gate = new();
    private long _since;
    private bool _hasServices;

    /// <summary>The core said something. Called for every event, from the thread that reads them.</summary>
    internal void Heard(ChronoEvent evt)
    {
        lock (_gate)
        {
            _hasServices |= evt is ServiceEvent;
            if (_hasServices)
            {
                _since = clock.GetTimestamp();
            }
        }
    }

    /// <summary>The core is asked to end now.</summary>
    internal void Asked()
    {
        lock (_gate)
        {
            _since = clock.GetTimestamp();
        }
    }

    /// <summary>How much longer to wait, zero or less when the core has had its time.</summary>
    internal TimeSpan Left()
    {
        lock (_gate)
        {
            return (_hasServices ? CoreClient.QuietLimit : Ordinary) - clock.GetElapsedTime(_since);
        }
    }
}
