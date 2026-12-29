using System.Globalization;
using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// What happens to the Windows services of a session (ADR-40): the step the core is at, which can take minutes
/// and would otherwise look like a window that hangs, and what came of each service, for the result and the
/// copied summary. The words are the command line's (<c>run/services.rs</c>), in the window's language.
/// </summary>
public sealed class ServiceNewsViewModel : ObservableObject
{
    private readonly SessionResult _result;
    private readonly Func<string, string> _translate;
    private ServiceEvent? _step;

    internal ServiceNewsViewModel(SessionResult result, Func<string, string>? translate = null)
    {
        _result = result;
        _translate = translate ?? TranslationKeyConverter.Resolve;
    }

    /// <summary>The step under way, or empty between two of them.</summary>
    public string Progress => _step is { } step ? StepLine(step, _translate) : string.Empty;

    public bool HasProgress => _step is not null;

    /// <summary>What came of the services, one line for each thing that happened to one.</summary>
    public IReadOnlyList<string> Rows { get; private set; } = [];

    public bool HasRows => Rows.Count > 0;

    /// <summary>The news that a service runs on the session's clock, the only one that is as it should be.</summary>
    internal const string OnClock = "on_clock";

    /// <summary>Whether an event is a step on the way and not what came of it.</summary>
    internal static bool IsStep(ServiceEvent news) => news.News is "stopping" or "starting" or "starting_again";

    internal void Fold(ServiceEvent news)
    {
        if (IsStep(news))
        {
            _step = news;
        }
        else
        {
            _result.ServiceNews = [.. _result.ServiceNews, news];
            _step = null;
        }

        Raise();
    }

    /// <summary>The session goes on without a step under way: its clocks run, or it is over.</summary>
    internal void Settle()
    {
        if (_step is not null)
        {
            _step = null;
            Raise();
        }
    }

    internal void Clear()
    {
        _result.ServiceNews = [];
        _step = null;
        Raise();
    }

    /// <summary>The same in the window's new language.</summary>
    internal void Reword() => Raise();

    private void Raise()
    {
        Rows = [.. _result.ServiceNews.Select(news => NewsLine(news, _translate))];
        RaisePropertyChanged(nameof(Progress));
        RaisePropertyChanged(nameof(HasProgress));
        RaisePropertyChanged(nameof(Rows));
        RaisePropertyChanged(nameof(HasRows));
    }

    private static string StepLine(ServiceEvent step, Func<string, string> translate)
    {
        var line = TextFormat.Translate(translate, "services.step_" + step.News, ChosenService.Named(step.Title, step.Name));
        return step.WaitedMs is { } waited
            ? TextFormat.Translate(translate, "services.step_waited", line, (waited / 1000).ToString(CultureInfo.InvariantCulture))
            : line;
    }

    /// <summary>What came of a service, with the reason when there is one. News of a newer core that this window
    /// has no words for is shown by its key, not left out.</summary>
    internal static string NewsLine(ServiceEvent news, Func<string, string> translate)
    {
        var service = ChosenService.Named(news.Title, news.Name);
        var line = news switch
        {
            { News: OnClock, Pid: { } pid, LateMs: { } late } => TextFormat.Translate(translate, "services.news_on_clock_late", service, pid, late),
            { News: OnClock, Pid: { } pid } => TextFormat.Translate(translate, "services.news_on_clock_as", service, pid),
            _ => TextFormat.Translate(translate, "services.news_" + news.News, service),
        };
        if (string.IsNullOrEmpty(news.ReasonKey))
        {
            return line;
        }

        var reason = translate(news.ReasonKey);
        return string.IsNullOrEmpty(news.Detail) ? $"{line}. {reason}" : $"{line}. {reason} ({news.Detail})";
    }
}
