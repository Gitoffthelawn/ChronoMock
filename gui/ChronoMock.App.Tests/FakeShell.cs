using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>The shell of a window that is not there: every answer is the test's, everything said is kept.</summary>
internal sealed class FakeShell : IShellInteraction
{
    public string? Executable;
    public string? Folder;
    public bool ClipboardOk = true;
    public bool ConfirmResult;
    public string? Copied;
    public bool WasAsked;
    public string? Told;
    public string? Detail;
    public ShortcutViewModel? Shortcut;

    /// <summary>What the question was about, under its message.</summary>
    public string? Question;

    /// <summary>What the tester does in a list that was opened: choose in it and say whether to take that.</summary>
    public Func<ChoiceListViewModel, bool> Choosing = _ => false;

    public string? PickExecutable() => Executable;
    public string? PickFolder(string? initialDirectory) => Folder;
    public bool CopyToClipboard(string text) { Copied = text; return ClipboardOk; }
    public bool Confirm(string headingKey, string messageKey, string affirmativeKey, string detail = "")
    {
        WasAsked = true;
        Question = detail;
        return ConfirmResult;
    }
    public void Tell(string headingKey, string messageKey, string detail = "") => (Told, Detail) = (messageKey, detail);
    public bool Choose(ChoiceListViewModel model) => Choosing(model);
    public void MakeShortcut(ShortcutViewModel model) => Shortcut = model;
    public string Text(string key) => key;
}

/// <summary>A computer with the services and the running programs the test puts on it.</summary>
internal sealed class FakeMachine : IMachineCatalogue
{
    public IReadOnlyList<CatalogueService> Services { get; init; } = [];

    public IReadOnlyList<RunningProgram> Programs { get; init; } = [];

    public CalcException? Failure { get; init; }

    public Task<ServiceCatalogue> ServicesAsync(CancellationToken ct = default) => Failure is { } why
        ? Task.FromException<ServiceCatalogue>(why)
        : Task.FromResult(new ServiceCatalogue(ServiceCatalogue.SupportedSchema, Services));

    public Task<RunningCatalogue> RunningAsync(CancellationToken ct = default) => Failure is { } why
        ? Task.FromException<RunningCatalogue>(why)
        : Task.FromResult(new RunningCatalogue(RunningCatalogue.SupportedSchema, Programs));
}

/// <summary>An engine that plans whatever the test answers, and keeps the words it was asked about.</summary>
internal sealed class FakePlanner(Func<IReadOnlyList<string>, RunPlan> answer) : IRunPlanner
{
    /// <summary>The plan of an application, as the engine gives it (<c>dry_run.rs</c> holds the file to the
    /// engine): ×60 with durations, from 2038 in UTC+02:00, two arguments, a folder, forced, no embedded
    /// pages.</summary>
    internal static RunPlan Application => Recorded(0);

    /// <summary>The plan of a PowerShell script with the other half of the options, and a limit no window has.</summary>
    internal static RunPlan Script => Recorded(1);

    /// <summary>The plan of Windows services alone, of which one is not installed.</summary>
    internal static RunPlan Services => Recorded(2);

    /// <summary>The words of every question so far.</summary>
    internal List<IReadOnlyList<string>> Asked { get; } = [];

    internal static FakePlanner Answering(RunPlan plan) => new(_ => plan);

    /// <summary>An engine that refuses with <paramref name="sentence"/> and its page of usage, as it does.</summary>
    internal static FakePlanner Refusing(string sentence)
        => new(_ => throw new CalcException($"chrono: {sentence}\r\n\r\nusage:\r\n  chrono run <target>", 1));

    public Task<RunPlan> PlanAsync(IReadOnlyList<string> words, CancellationToken ct = default)
    {
        Asked.Add(words);
        try
        {
            return Task.FromResult(answer(words));
        }
        catch (CalcException e)
        {
            return Task.FromException<RunPlan>(e);
        }
    }

    /// <summary>The recorded plans as the engine wrote them.</summary>
    internal static IReadOnlyList<string> Written()
    {
        var path = Path.Combine(TestPaths.RepoRoot(), "crates", "cli", "tests", "data", "run-plans.json");
        using var plans = System.Text.Json.JsonDocument.Parse(File.ReadAllText(path));
        return [.. plans.RootElement.EnumerateArray().Select(plan => plan.GetRawText())];
    }

    private static RunPlan Recorded(int at) => RunPlanClient.Parse(Written()[at]);
}
