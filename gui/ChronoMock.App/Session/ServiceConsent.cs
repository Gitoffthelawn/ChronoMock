using System.Globalization;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>What was agreed to before a session with Windows services: every service it may restart, by name,
/// and the core that can lead it.</summary>
internal sealed record AgreedRestart(IReadOnlyList<string> Names, PeReader.Machine Core)
{
    /// <summary>Nobody was asked, so the core restarts nothing and says so.</summary>
    internal static AgreedRestart Nothing { get; } = new([], PeReader.Machine.X64);
}

/// <summary>
/// The question before a session with Windows services (ADR-40). Restarting a service cuts off whoever is
/// connected to it, and more of them may have to go than were chosen, because services lean on each other. So
/// the engine works the whole list out first, and nothing is stopped before somebody has seen it and said yes
/// (untouchable rule 7). The core works the list out once more and refuses when it has come to anything else.
/// </summary>
internal sealed class ServiceConsent(Func<IRunPlanner> planner, Func<string, string>? translate = null)
{
    private const string Heading = "services.question_title";
    private const string RefusedHeading = "launch.title";

    private readonly Func<string, string> _translate = translate ?? TranslationKeyConverter.Resolve;
    private IShellInteraction? _shell;

    /// <summary>The window that asks. Without one nobody can say yes, so nothing is restarted.</summary>
    internal void AttachShell(IShellInteraction shell) => _shell = shell;

    /// <summary>Ask about the services of <paramref name="setup"/>. Null when the answer was no, or when there is
    /// no such session, which the window has then said.</summary>
    internal async Task<AgreedRestart?> AskAsync(SessionSetup setup)
    {
        if (_shell is null)
        {
            return null;
        }

        RunPlan plan;
        try
        {
            plan = await planner().PlanAsync(SessionWords.For(setup, StartMoment.Fixed(setup.Moment))).ConfigureAwait(true);
        }
        catch (CalcException e)
        {
            _shell.Tell(RefusedHeading, "services.refused", CalcErrorText.DescribeRefusedWords(e.Message, _translate));
            return null;
        }

        if (plan.Services is not { Refusal: null, Restarted.Count: > 0 } services)
        {
            _shell.Tell(RefusedHeading, "services.refused", plan.Services?.Refusal is { } why ? Why(why) : string.Empty);
            return null;
        }

        return _shell.Confirm(Heading, "services.question", "services.question_yes", Restart(services))
            ? new AgreedRestart([.. services.Restarted.Select(service => service.Name)], Core(plan))
            : null;
    }

    private static PeReader.Machine Core(RunPlan plan)
        => plan.CoreBitness == "x86" ? PeReader.Machine.X86 : PeReader.Machine.X64;

    /// <summary>Everything the restart does, in the order it does it.</summary>
    private string Restart(PlannedServices services)
    {
        var inOrder = services.Restarted.Select((service, at) => (at + 1).ToString(CultureInfo.InvariantCulture) + ". " + Line(service));
        var stayOut = services.LeftOut.Select(
            left => Fill("services.question_left_out", ChosenService.Named(left.Title, left.Name), left.NeededBy));
        return string.Join(
            Paragraph, [string.Join(Environment.NewLine, inOrder), _translate("services.question_after"), .. stayOut]);
    }

    private static readonly string Paragraph = Environment.NewLine + Environment.NewLine;

    /// <summary>One service of the list: why it is there when nobody chose it, and what becomes of one that is
    /// stopped now.</summary>
    private string Line(RestartedService service)
    {
        var line = ChosenService.Named(service.Title, service.Name);
        if (service.Needs is { } needs)
        {
            line = Fill("services.question_needs", line, needs);
        }
        else if (service.NeededBy is { } neededBy)
        {
            line = Fill("services.question_needed_by", line, neededBy);
        }

        return (service.WasRunning, service.RunsAfter) switch
        {
            (true, _) => line,
            (false, true) => Fill("services.question_runs_after", line),
            (false, false) => Fill("services.question_stops_after", line),
        };
    }

    /// <summary>Why the services make no session, with the service it is about.</summary>
    private string Why(ServicesRefusal refusal)
    {
        var why = string.IsNullOrEmpty(refusal.Detail)
            ? _translate(refusal.Key)
            : Fill("services.refused_one", refusal.Detail, _translate(refusal.Key));
        return refusal.GoesInWith is { } other
            ? why + Paragraph + Fill("services.refused_goes_in_with", other)
            : why;
    }

    private string Fill(string key, params object?[] args) => TextFormat.Translate(_translate, key, args);
}
