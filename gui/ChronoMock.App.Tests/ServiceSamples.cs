using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>A window over a computer with services (ADR-40), and the plan the engine answers it with.</summary>
internal static class ServiceSamples
{
    internal const string Application = @"C:\tools\client.exe";

    internal static readonly ChosenService Server = new("app-server", "Application server");
    internal static readonly ChosenService Database = new("app-db", "Application database");

    internal static JoinedProgram Running(PeReader.Machine machine = PeReader.Machine.X64)
        => new(new RunningTarget { Pid = 4321, Created = 133801632000000001 }, machine, Application);

    /// <summary>A plan that restarts the database with the server that needs it, on the core of this bitness.</summary>
    internal static RunPlan Restarting(string core = "x64") => FakePlanner.Application with
    {
        CoreBitness = core,
        Services = new PlannedServices(
            ["app-db"], Agreed: false,
            [
                new RestartedService("app-db", "Application database", null, null, WasRunning: true, RunsAfter: true),
                new RestartedService("app-server", "Application server", "app-db", null, WasRunning: true, RunsAfter: true),
                new RestartedService("app-web", "Web part", null, "app-server", WasRunning: false, RunsAfter: false),
            ],
            [new LeftOutService("license", "Licence keeper", "app-server")],
            Refusal: null),
    };

    internal static SessionViewModel Window(
        FakeShell? shell = null, RunPlan? plan = null, FakeCoreConnection? core = null, ISessionHistoryStore? store = null, bool administrator = true)
    {
        var window = new SessionViewModel(store ?? new InMemorySessionHistoryStore(), canReachElevated: administrator, connect: core?.Connector)
        {
            Planner = FakePlanner.Answering(plan ?? Restarting()),
            Machine = ChoiceListTests.Machine,
        };
        window.Commands.AttachShell(shell ?? new FakeShell { ConfirmResult = true });
        return window;
    }
}
