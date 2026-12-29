using System.Windows.Input;
using ChronoMock.App.Calc;

namespace ChronoMock.App;

/// <summary>What one choosing dialog says, as translation keys. The two lists differ in nothing else that is
/// seen.</summary>
internal sealed record ChoiceWords(
    string Title, string Intro, string Search, string NoMatches, string Take, CatalogueWords List);

/// <summary>One row of a list to choose from. What it stands for is in <see cref="ChoiceRow{T}"/>.</summary>
/// <remarks>
/// THE ROW OWNS ITS TICK, and the list control only shows it: the control forgets what is chosen as soon as a
/// search takes the row out of it, so what the dialog hands back is read from the rows and never from the
/// control. That the control does not write its forgetting back here was measured on the real list (2026-12-29)
/// and is held by ChoiceListTests.
/// </remarks>
public class ChoiceRow : ObservableObject
{
    private bool _isChosen;

    internal ChoiceRow(string name, string detail, string refusal, bool isChosen)
    {
        Name = name;
        Detail = detail;
        Refusal = refusal;
        _isChosen = isChosen;
    }

    public string Name { get; }

    public string Detail { get; }

    /// <summary>Why it cannot be chosen, or empty when it can.</summary>
    public string Refusal { get; }

    public bool HasDetail => Detail.Length > 0;

    public bool HasRefusal => Refusal.Length > 0;

    /// <summary>Whether the row answers a click. One that was chosen before and cannot be any more still does, or
    /// there would be no way to take it off.</summary>
    public bool CanBeChosen => !HasRefusal || _isChosen;

    /// <summary>Whether the list takes more than one row, which is when a row wears a box to tick.</summary>
    public bool IsOneOfMany { get; internal set; }

    public bool IsChosen
    {
        get => _isChosen;
        set
        {
            if ((!value || CanBeChosen) && Set(ref _isChosen, value))
            {
                RaisePropertyChanged(nameof(CanBeChosen));
                Changed?.Invoke(this, EventArgs.Empty);
            }
        }
    }

    /// <summary>Raised when the row was chosen or taken off.</summary>
    internal event EventHandler? Changed;
}

/// <summary>A row and what it stands for.</summary>
internal sealed class ChoiceRow<T>(T item, string name, string detail, string refusal = "", bool isChosen = false)
    : ChoiceRow(name, detail, refusal, isChosen)
{
    internal T Item { get; } = item;
}

/// <summary>
/// A list the engine reads, to choose one row from or several: the Windows services of this computer, and the
/// programs that run on it (ADR-40). The dialog shows it, and whoever opened the dialog takes what was chosen
/// (<see cref="Taken{T}"/>).
/// </summary>
public sealed class ChoiceListViewModel : ObservableObject
{
    private readonly ChoiceWords _words;
    private readonly Func<CancellationToken, Task<IReadOnlyList<ChoiceRow>>> _read;
    private readonly LatestAnswer _reading = new();
    private readonly RelayCommand _chooseFirst;
    private IReadOnlyList<ChoiceRow> _rows = [];
    private IReadOnlyList<ChoiceRow> _visible = [];
    private string _filter = string.Empty;
    private bool _hadAny;

    internal ChoiceListViewModel(
        ChoiceWords words, bool takesMany, Func<CancellationToken, Task<IReadOnlyList<ChoiceRow>>> read)
    {
        _words = words;
        _read = read;
        TakesMany = takesMany;
        Status = new CatalogueStatus(words.List);
        _chooseFirst = new RelayCommand(
            () => FirstToChoose?.IsChosen = true, () => _filter.Trim().Length > 0 && FirstToChoose is not null);
    }

    public string TitleKey => _words.Title;

    public string IntroKey => _words.Intro;

    public string SearchKey => _words.Search;

    public string NoMatchesKey => _words.NoMatches;

    public string TakeKey => _words.Take;

    public bool TakesMany { get; }

    /// <summary>Where the list stands: being read, failed, empty or there.</summary>
    public CatalogueStatus Status { get; }

    public string Filter
    {
        get => _filter;
        set
        {
            if (Set(ref _filter, value))
            {
                Narrow();
            }
        }
    }

    /// <summary>The rows the search left.</summary>
    public IReadOnlyList<ChoiceRow> Visible => _visible;

    /// <summary>True when there are rows and the search hid all of them.</summary>
    public bool HasNoMatches => _rows.Count > 0 && _visible.Count == 0;

    /// <summary>What is chosen, by name: a row the search hides is still chosen, and this line is where that
    /// shows. It says so when nothing is, so the line does not come and go.</summary>
    public string Chosen => HasChosen
        ? string.Join(", ", _rows.Where(row => row.IsChosen).Select(row => row.Name))
        : TranslationKeyConverter.Resolve("choice.none");

    public bool HasChosen => _rows.Any(row => row.IsChosen);

    /// <summary>Whether there is an answer to give. A list several are taken from can also be left with none, when
    /// it was opened with some.</summary>
    public bool CanTake => Status.IsReady && (HasChosen || _hadAny);

    /// <summary>Enter in the search field: choose the first row it left that can be.</summary>
    public ICommand ChooseFirst => _chooseFirst;

    private ChoiceRow? FirstToChoose => _visible.FirstOrDefault(row => row is { HasRefusal: false, IsChosen: false });

    /// <summary>What was chosen, in the order of the list.</summary>
    internal IReadOnlyList<T> Taken<T>()
        => [.. _rows.OfType<ChoiceRow<T>>().Where(row => row.IsChosen).Select(row => row.Item)];

    /// <summary>Read the list. Asked for by the dialog once it is shown, because it runs the engine.</summary>
    internal async Task LoadAsync()
    {
        Status.Reading();
        _reading.Ask();
        await _reading.RunAsync(
            _read, Fill, e => Status.Failed(e.Message, TranslationKeyConverter.Resolve)).ConfigureAwait(true);
        RaisePropertyChanged(nameof(CanTake));
    }

    /// <summary>The dialog is closing: an engine still reading for it is stopped.</summary>
    internal void Abandon() => _reading.Abandon();

    private void Fill(IReadOnlyList<ChoiceRow> rows)
    {
        _rows = [.. rows.OrderBy(Place)];
        _hadAny = HasChosen;
        foreach (var row in _rows)
        {
            row.IsOneOfMany = TakesMany;
            row.Changed += OnRowChanged;
        }

        Status.Ready(_rows.Count, []);
        Narrow();
        RaiseChosen();
    }

    /// <summary>What was chosen before comes first and what cannot be chosen last, each in the engine's own
    /// order.</summary>
    private static int Place(ChoiceRow row) => row switch
    {
        { IsChosen: true } => 0,
        { HasRefusal: false } => 1,
        _ => 2,
    };

    private void OnRowChanged(object? sender, EventArgs e)
    {
        if (!TakesMany && sender is ChoiceRow { IsChosen: true } chosen)
        {
            foreach (var other in _rows.Where(row => row.IsChosen && !ReferenceEquals(row, chosen)))
            {
                other.IsChosen = false;
            }
        }

        RaiseChosen();
    }

    private void RaiseChosen()
    {
        RaisePropertyChanged(nameof(Chosen));
        RaisePropertyChanged(nameof(HasChosen));
        RaisePropertyChanged(nameof(CanTake));
        _chooseFirst.RaiseCanExecuteChanged();
    }

    private void Narrow()
    {
        _visible = [.. _rows.Where(row => ScenarioFilter.Matches(row.Name, row.Detail, _filter))];
        RaisePropertyChanged(nameof(Visible));
        RaisePropertyChanged(nameof(HasNoMatches));
        _chooseFirst.RaiseCanExecuteChanged();
    }
}
