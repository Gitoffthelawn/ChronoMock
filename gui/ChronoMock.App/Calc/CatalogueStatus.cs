using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>What the screen says in the place of a list that is not there, as translation keys: while it is
/// read, when it could not be, and when it was read and is empty.</summary>
internal sealed record CatalogueWords(string Reading, string Failed, string Empty)
{
    internal static CatalogueWords Scenarios { get; } = new("scenario.list_reading", "scenario.list_failed", "scenario.list_empty");
}

/// <summary>
/// Where a list the engine reads stands, for the lines the screen shows in its place and under it: still being
/// read, could not be read (and why), read but empty, or read - with how many preset files the engine left out.
/// <para>
/// One type for every such list (GUI rules 2 and 5): the calculator's and the substitution panel's scenarios,
/// and the services and programs of this computer. They differ in their words (<see cref="CatalogueWords"/>)
/// and in nothing else. Its views are <c>Controls/CatalogueStatusView</c> (in the list's place) and
/// <c>Controls/CatalogueLeftOutNote</c> (under the list).
/// </para>
/// <para>
/// 🔴 THE LEFT-OUT COUNT IS SAID, NOT HIDDEN (rule 6, owner's decision D2 of R4/18). A preset file the engine
/// refuses does not appear in the list - showing it would offer a scenario that cannot be computed - but a
/// tester who wrote one and does not see it needs to know it was read and refused, and where to ask why.
/// </para>
/// </summary>
public sealed class CatalogueStatus : ObservableObject
{
    private readonly CatalogueWords _words;
    private Stage _stage = Stage.Reading;
    private string _engineMessage = string.Empty;
    private string _failure = string.Empty;
    private string _failureReason = string.Empty;
    private string _failureDetail = string.Empty;
    private int _shown;
    private int _leftOut;
    private string _leftOutFiles = string.Empty;

    private enum Stage
    {
        Reading,
        Failed,
        Ready,
    }

    /// <summary>The state of a list of scenarios.</summary>
    public CatalogueStatus() : this(CatalogueWords.Scenarios)
    {
    }

    internal CatalogueStatus(CatalogueWords words) => _words = words;

    public string ReadingKey => _words.Reading;

    public string EmptyKey => _words.Empty;

    /// <summary>True until the catalogue has been read or has failed - a list starts here, because a screen
    /// shown before the read asks for it is a screen waiting for it.</summary>
    public bool IsReading => _stage == Stage.Reading;

    /// <summary>True when the catalogue could not be read.</summary>
    public bool HasFailed => _stage == Stage.Failed;

    /// <summary>True when the catalogue was read - what the list shows is then what is installed.</summary>
    public bool IsReady => _stage == Stage.Ready;

    /// <summary>True when there is a list to show: read, and not empty. Until then its place says why not.</summary>
    public bool ShowsList => _stage == Stage.Ready && _shown > 0;

    /// <summary>What went wrong, in one line the reader can act on: the list could not be read.</summary>
    public string Failure => _failure;

    /// <summary>Why, in the interface's language when the engine named its failure with a key - the same
    /// sentence the calculator gives for it - else the engine's own sentence.</summary>
    public string FailureReason => _failureReason;

    /// <summary>The engine's own sentence under the reason, or empty when the reason already is that
    /// sentence. It carries what a key cannot, such as the path of an engine that is not there.</summary>
    public string FailureDetail => _failureDetail;

    public bool HasFailureDetail => HasFailed && _failureDetail.Length > 0;

    /// <summary>True when the catalogue was read and this list has nothing to show from it.</summary>
    public bool IsEmpty => _stage == Stage.Ready && _shown == 0;

    /// <summary>How many preset files the engine left out of the catalogue.</summary>
    public int LeftOut => _leftOut;

    public bool HasLeftOut => _stage == Stage.Ready && _leftOut > 0;

    /// <summary>The files left out, one per line with the engine's reason - for the tooltip of the count.</summary>
    public string LeftOutFiles => _leftOutFiles;

    /// <summary>A read has started (again).</summary>
    public void Reading() => Move(Stage.Reading);

    /// <summary>The read failed with the engine's <paramref name="engineMessage"/>, as
    /// <c>CalcException.Message</c> carries it.</summary>
    public void Failed(string engineMessage, Func<string, string> translate)
    {
        ArgumentNullException.ThrowIfNull(translate);
        _engineMessage = engineMessage;
        var said = CalcErrorText.Describe(engineMessage, translate);
        var sentence = CalcErrorText.Detail(engineMessage);
        _failure = translate(_words.Failed);
        _failureReason = said;
        _failureDetail = string.Equals(said, sentence, StringComparison.Ordinal) ? string.Empty : sentence;
        Move(Stage.Failed);
    }

    /// <summary>The read succeeded: this list shows <paramref name="shown"/> scenarios, and the catalogue
    /// refused the files in <paramref name="refused"/>.</summary>
    public void Ready(int shown, IReadOnlyList<RefusedPresetFile> refused)
    {
        ArgumentNullException.ThrowIfNull(refused);
        _shown = shown;
        _leftOut = refused.Count;
        _leftOutFiles = string.Join(Environment.NewLine, refused.Select(r => $"{r.File} - {r.Reason}"));
        Move(Stage.Ready);
    }

    /// <summary>Say a failed read again in the window's new language. The other stages keep no text.</summary>
    internal void Reword(Func<string, string> translate)
    {
        if (HasFailed)
        {
            Failed(_engineMessage, translate);
        }
    }

    private void Move(Stage stage)
    {
        _stage = stage;
        RaisePropertyChanged(nameof(IsReading));
        RaisePropertyChanged(nameof(HasFailed));
        RaisePropertyChanged(nameof(IsReady));
        RaisePropertyChanged(nameof(ShowsList));
        RaisePropertyChanged(nameof(Failure));
        RaisePropertyChanged(nameof(FailureReason));
        RaisePropertyChanged(nameof(FailureDetail));
        RaisePropertyChanged(nameof(HasFailureDetail));
        RaisePropertyChanged(nameof(IsEmpty));
        RaisePropertyChanged(nameof(LeftOut));
        RaisePropertyChanged(nameof(HasLeftOut));
        RaisePropertyChanged(nameof(LeftOutFiles));
    }
}
