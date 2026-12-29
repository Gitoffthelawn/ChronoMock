using ChronoMock.App.Calc;
using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// The two lists of this computer a session can take something from (ADR-40), as rows to choose. What cannot be
/// taken stays on the list with its reason, because a service or a program that is simply missing from it reads
/// as one that Chrono Mock did not find.
/// </summary>
internal static class MachineChoices
{
    private static readonly ChoiceWords ServiceWords = new(
        "services.choose_title", "services.choose_intro", "services.search", "services.no_matches", "services.take",
        new CatalogueWords("services.list_reading", "services.list_failed", "services.list_empty"));

    private static readonly ChoiceWords RunningWords = new(
        "running.choose_title", "running.choose_intro", "running.search", "running.no_matches", "running.take",
        new CatalogueWords("running.list_reading", "running.list_failed", "running.list_empty"));

    /// <summary>The Windows services, with the ones in <paramref name="chosen"/> ticked.</summary>
    internal static ChoiceListViewModel Services(
        IMachineCatalogue machine, IReadOnlyList<ChosenService> chosen, Func<string, string>? translate = null)
    {
        var say = translate ?? TranslationKeyConverter.Resolve;
        return new ChoiceListViewModel(ServiceWords, takesMany: true, async ct =>
        {
            var catalogue = await machine.ServicesAsync(ct).ConfigureAwait(true);
            var rows = catalogue.Services.Select(service => ServiceRow(service, chosen, say));

            // One from a past session that is not installed any more. It is on the form, so it is on the list.
            var gone = chosen.Where(service => !catalogue.Services.Any(listed => ChosenService.SameName(listed.Name, service.Name)));
            return [.. rows, .. gone.Select(service => new ChoiceRow<ChosenService>(
                service, service.FullName, string.Empty, say("service.not_found"), isChosen: true))];
        });
    }

    /// <summary>The programs that run now.</summary>
    internal static ChoiceListViewModel Running(IMachineCatalogue machine, Func<string, string>? translate = null)
    {
        var say = translate ?? TranslationKeyConverter.Resolve;
        return new ChoiceListViewModel(RunningWords, takesMany: false, async ct =>
        {
            var catalogue = await machine.RunningAsync(ct).ConfigureAwait(true);
            return [.. catalogue.Programs.Select(program => ProgramRow(program, say))];
        });
    }

    private static ChoiceRow ServiceRow(CatalogueService service, IReadOnlyList<ChosenService> chosen, Func<string, string> say)
    {
        var state = say("services.state_" + service.State);
        return new ChoiceRow<ChosenService>(
            new ChosenService(service.Name, service.Title),
            ChosenService.Named(service.Title, service.Name),
            string.IsNullOrEmpty(service.Program) ? state : $"{state} - {service.Program}",
            Refusal(service.RefusalKey, say),
            chosen.Any(one => ChosenService.SameName(one.Name, service.Name)));
    }

    /// <summary>The window's title leads when there is one, because that is what is seen of a program. The rest
    /// tells two copies of one program apart.</summary>
    private static ChoiceRow ProgramRow(RunningProgram program, Func<string, string> say)
    {
        var file = string.IsNullOrEmpty(program.Path) ? program.Name : program.Path;
        var detail = program.Started is { } started
            ? TextFormat.Translate(say, "running.detail_started", program.Pid, started.Replace('T', ' '), file)
            : TextFormat.Translate(say, "running.detail", program.Pid, file);
        return new ChoiceRow<JoinedProgram>(
            JoinedProgram.Of(program),
            string.IsNullOrEmpty(program.Window) ? program.Name : program.Window,
            detail,
            Refusal(program.RefusalKey, say));
    }

    private static string Refusal(string? key, Func<string, string> say) => string.IsNullOrEmpty(key) ? string.Empty : say(key);
}
