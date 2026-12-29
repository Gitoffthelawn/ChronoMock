using ChronoMock.Protocol;
using static ChronoMock.App.Tests.ServiceSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// The phases of the window in the states a session with Windows services puts them in, and one that joins a
/// program which runs already (ADR-40). Beside <see cref="PhaseStates"/>, and swept by the same checks.
/// </summary>
internal static class ServiceStates
{
    /// <summary>An application and three services, the most the target card says at once.</summary>
    internal static SessionViewModel SetupWithServices()
    {
        var window = Setup();
        window.Setup.SetTarget(@"C:\apps\client.exe");
        window.Setup.Services.Take([Server, Database, new ChosenService("app-web", "The web part of the application, with a name its installer made long")]);
        return window;
    }

    /// <summary>A program that runs and is to join, with a service beside it, in a window that is no
    /// administrator's: every note of the card and the refusal in the footer.</summary>
    internal static SessionViewModel SetupJoining()
    {
        var window = Setup(administrator: false);
        window.Setup.Join(Running());
        window.Setup.Services.Take([Server]);
        return window;
    }

    /// <summary>Services and no application, so the options of a start are of no use.</summary>
    internal static SessionViewModel SetupServicesAlone()
    {
        var window = Setup();
        window.Setup.Services.Take([Server, Database]);
        return window;
    }

    /// <summary>The start of a session while a service takes its time to stop, before the clocks move.</summary>
    internal static SessionViewModel SessionRestartingServices()
    {
        var window = SetupWithServices();
        window.SetStatus("status.running", SessionStatusKind.Running);
        Assert.True(window.ShowsSessionPhase);
        window.Apply(News("on_clock", Database, pid: 4100));
        window.Apply(News("stopping", Server, waited: 9100));
        return window;
    }

    /// <summary>The end of a session while a service is given back, under clocks that have stopped.</summary>
    internal static SessionViewModel SessionGivingServicesBack()
    {
        var window = SessionStates.Running();
        window.Setup.Services.Take([Server, Database]);
        window.Apply(News("starting_again", Server, waited: 3000));
        return window;
    }

    /// <summary>A session over, with each thing a service can have done in it.</summary>
    internal static SessionViewModel ResultWithServices()
    {
        var window = PhaseStates.ResultWorks();
        window.Setup.Services.Take([Server, Database]);
        window.Apply(News("on_clock", Database, pid: 4100));
        window.Apply(News("on_clock", Server, pid: 4212, late: 35));
        window.Apply(News("off_clock", Server));
        window.Apply(News("not_started", Database, reason: "service.took_too_long"));
        return window;
    }

    internal static ServiceEvent News(string news, ChosenService service, uint? pid = null, long? late = null, long? waited = null, string? reason = null)
        => new()
        {
            V = ProtocolJson.ProtocolVersion,
            Name = service.Name,
            Title = service.Title,
            News = news,
            Pid = pid,
            LateMs = late,
            WaitedMs = waited,
            ReasonKey = reason,
        };

    private static SessionViewModel Setup(bool administrator = true)
        => TestCatalogues.WithShippedScenarios(scenarios => new(new InMemorySessionHistoryStore(), scenarios: scenarios, canReachElevated: administrator));
}
