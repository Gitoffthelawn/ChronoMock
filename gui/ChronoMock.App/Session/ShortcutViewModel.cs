using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Windows.Input;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>Which date a shortcut starts its session with.</summary>
public enum ShortcutDate
{
    /// <summary>The one in the form, at every start.</summary>
    Fixed,

    /// <summary>Counted from the moment of each start.</summary>
    FromNow,

    /// <summary>The chosen scenario, worked out anew at each start.</summary>
    Scenario,
}

/// <summary>One of the dates on offer: what it is called and what it means for a shortcut started later.</summary>
public sealed class ShortcutDateChoice : ObservableObject
{
    private bool _isChosen;

    internal ShortcutDateChoice(ShortcutDate date, string label, string note)
    {
        Date = date;
        Label = label;
        Note = note;
    }

    internal ShortcutDate Date { get; }

    public string Label { get; }

    public string Note { get; }

    public bool IsChosen { get => _isChosen; set => Set(ref _isChosen, value); }
}

/// <summary>
/// Making a shortcut that starts a session (ADR-35): the setup form as it stands, the date it starts with, a name
/// and a folder. Everything on the screen comes from the same words the shortcut will hold - the engine is asked
/// what they come to, so the dialog shows the date a start would have and refuses what a start would refuse.
/// </summary>
public sealed class ShortcutViewModel : ObservableObject
{
    private readonly SessionSetup _setup;
    private readonly ScenarioItem? _scenario;
    private readonly IRunPlanner _planner;
    private readonly ShortcutPlace _place;
    private readonly Func<string, string> _translate;
    private readonly LatestAnswer _answer = new();
    private readonly AsyncRelayCommand _create;
    private readonly RelayCommand _chooseFolder;
    private IShellInteraction? _shell;
    private string _name;
    private bool _nameIsSuggested = true;
    private string _folder;
    private bool _inBackground = true;
    private bool _isAccepted;
    private string _preview = string.Empty;
    private string _refusal = string.Empty;
    private string _problem = string.Empty;
    private string _made = string.Empty;
    private bool _isSaving;
    private bool _isAbandoned;

    internal ShortcutViewModel(
        SetupViewModel setup, IRunPlanner planner, ShortcutPlace? place = null, Func<string, string>? translate = null)
    {
        ArgumentNullException.ThrowIfNull(setup);
        StartsAnew = setup.IsJoining;
        _setup = setup.Current with { Joined = null };
        _scenario = setup.SelectedScenario;
        _planner = planner;
        _place = place ?? ShortcutPlace.Here();
        _translate = translate ?? TranslationKeyConverter.Resolve;
        _folder = _place.Desktop;
        _create = new AsyncRelayCommand(CreateAsync, () => CanCreate);
        _chooseFolder = new RelayCommand(PickFolder);

        Dates = [.. Offered()];
        Dates[0].IsChosen = true;
        foreach (var date in Dates)
        {
            date.PropertyChanged += (_, _) => OnChosen(date);
        }

        Shift.PropertyChanged += (_, _) => DateChanged();
        _name = SuggestedName();
    }

    /// <summary>What the shortcut's session is about: the application by its file name, and the Windows services
    /// beside it.</summary>
    public string TargetName => _setup.Subject;

    /// <summary>Whether the form would join a program that runs. A shortcut has no way to find that one again, so
    /// it starts the program anew and the dialog says so.</summary>
    public bool StartsAnew { get; }

    /// <summary>The speed the session runs at, by its translation key.</summary>
    public string SpeedKey => _setup.Mode.LabelKey;

    /// <summary>The dates on offer - the scenario only when one is chosen in the form.</summary>
    public IReadOnlyList<ShortcutDateChoice> Dates { get; }

    /// <summary>The shift of a date counted from now.</summary>
    public ShiftInput Shift { get; } = new();

    public bool CountsFromNow => Chosen == ShortcutDate.FromNow;

    /// <summary>The date a session started now would begin with, or empty while there is none.</summary>
    public string Preview { get => _preview; private set => Set(ref _preview, value); }

    /// <summary>Why these words start no session, in the engine's own finding. Empty when they do.</summary>
    public string DateProblem
    {
        get => _refusal;
        private set { if (Set(ref _refusal, value)) { RaisePropertyChanged(nameof(HasDateProblem)); } }
    }

    public bool HasDateProblem => _refusal.Length > 0;

    public string Name
    {
        get => _name;
        set
        {
            if (Set(ref _name, value))
            {
                _nameIsSuggested = false;
                PlaceChanged();
            }
        }
    }

    public string Folder { get => _folder; set { if (Set(ref _folder, value)) { PlaceChanged(); } } }

    /// <summary>Translation key for what is wrong with the name or the folder, empty when nothing is.</summary>
    public string PlaceProblemKey => _name.Trim() switch
    {
        "" => "shortcut.name_missing",
        var name when name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 => "shortcut.name_characters",
        _ when !IsWholePath(_folder) => "shortcut.folder_needed",
        _ when FullPath.Length > ShortcutFile.LongestPath => "shortcut.path_long",
        _ => string.Empty,
    };

    public bool HasPlaceProblem => PlaceProblemKey.Length > 0;

    /// <summary>Start with the window minimized, and close it when the application ends.</summary>
    public bool InBackground { get => _inBackground; set { if (Set(ref _inBackground, value)) { Forget(); } } }

    /// <summary>Whether the application gets arguments, which the shortcut then holds for anybody to read.</summary>
    public bool HoldsArguments => TargetArguments.Split(_setup.TargetArgs).Count > 0;

    public bool StartsAsAdministrator => _place.AsAdministrator;

    /// <summary>Which copy of Chrono Mock the shortcut starts, said because moving it breaks the shortcut.</summary>
    public string ProgramNote => TextFormat.Translate(_translate, "shortcut.program_note", _place.Program);

    /// <summary>Why the shortcut was not made, empty when nothing went wrong.</summary>
    public string Problem
    {
        get => _problem;
        private set { if (Set(ref _problem, value)) { RaisePropertyChanged(nameof(HasProblem)); } }
    }

    public bool HasProblem => _problem.Length > 0;

    /// <summary>The shortcut that was made last, until something here changes.</summary>
    public string Made
    {
        get => _made;
        private set { if (Set(ref _made, value)) { RaisePropertyChanged(nameof(HasMade)); } }
    }

    public bool HasMade => _made.Length > 0;

    public bool CanCreate => _isAccepted && !HasPlaceProblem;

    /// <summary>Whether the dialog may close. Not while the shortcut is being written: whether it was made is said
    /// here and nowhere else.</summary>
    public bool CanClose => !_isSaving;

    public ICommand Create => _create;

    public ICommand ChooseFolder => _chooseFolder;

    internal void AttachShell(IShellInteraction shell) => _shell = shell;

    /// <summary>Ask the engine what the words come to. Once the dialog is shown, and again whenever the date
    /// changes.</summary>
    internal Task CheckAsync()
    {
        _answer.Ask();
        Settle(accepted: false, preview: _translate("shortcut.checking"), problem: string.Empty);
        if (Words() is not { } words)
        {
            _answer.Settle();
            Settle(accepted: false, preview: string.Empty, problem: _translate("moment.relative_bad_amount"));
            return Task.CompletedTask;
        }

        return _answer.RunAsync(ct => _planner.PlanAsync(words, ct), Accept, Decline);
    }

    /// <summary>The dialog has closed: stop asking, and do not write a shortcut that is still being looked
    /// into.</summary>
    internal void Abandon()
    {
        _isAbandoned = true;
        _answer.Abandon();
    }

    /// <summary>What the shortcut starts this window with, or null while the date is not one.</summary>
    internal LaunchRequest? Request()
        => Words() is { } words ? new LaunchRequest(_inBackground, _setup.Script.KeepWindow, words) : null;

    private ShortcutDate Chosen => (Dates.FirstOrDefault(d => d.IsChosen) ?? Dates[0]).Date;

    /// <summary>One date at a time, kept here and not left to the buttons: they say the new one is chosen before
    /// they say the old one is not, and in between both are.</summary>
    private void OnChosen(ShortcutDateChoice date)
    {
        if (!date.IsChosen)
        {
            return;
        }

        foreach (var other in Dates.Where(d => d != date))
        {
            other.IsChosen = false;
        }

        DateChanged();
    }

    private string FullPath => Path.Combine(_folder, _name.Trim() + ShortcutFile.Extension);

    private IEnumerable<ShortcutDateChoice> Offered()
    {
        yield return new(
            ShortcutDate.Fixed,
            TextFormat.Translate(_translate, "shortcut.date_fixed", ClockView.FormatMoment(_setup.Moment, _setup.Zone.Label)),
            _translate("shortcut.date_fixed_note"));
        if (_scenario is not null)
        {
            yield return new(
                ShortcutDate.Scenario,
                TextFormat.Translate(_translate, "shortcut.date_scenario", _scenario.DisplayName),
                _translate("shortcut.date_scenario_note"));
        }

        yield return new(ShortcutDate.FromNow, _translate("shortcut.date_now"), _translate("shortcut.date_now_note"));
    }

    private StartMoment? Moment() => Chosen switch
    {
        ShortcutDate.FromNow => Shift.Token is { } shift ? StartMoment.FromNow(shift) : null,
        ShortcutDate.Scenario => StartMoment.Scenario(_scenario!.Id),
        _ => StartMoment.Fixed(_setup.Moment),
    };

    private IReadOnlyList<string>? Words() => Moment() is { } moment ? SessionWords.For(_setup, moment) : null;

    private void DateChanged()
    {
        RaisePropertyChanged(nameof(CountsFromNow));
        if (_nameIsSuggested)
        {
            _name = SuggestedName();
            RaisePropertyChanged(nameof(Name));
            PlaceChanged();
        }

        Forget();
        _ = CheckAsync();
    }

    private void PlaceChanged()
    {
        Forget();
        RaisePropertyChanged(nameof(PlaceProblemKey));
        RaisePropertyChanged(nameof(HasPlaceProblem));
        GateChanged();
    }

    /// <summary>What was said about the last attempt is about words that are no longer these.</summary>
    private void Forget()
    {
        Problem = string.Empty;
        Made = string.Empty;
    }

    private void Accept(RunPlan plan) => Settle(
        accepted: true,
        preview: ClockView.FormatMoment(plan.Time.Moment ?? _setup.Moment, _setup.Zone.Label),
        problem: string.Empty);

    private void Decline(Exception fault) => Settle(
        accepted: false,
        preview: string.Empty,
        problem: fault is CalcException ? CalcErrorText.DescribeRefusedWords(fault.Message, _translate) : fault.Message);

    private void Settle(bool accepted, string preview, string problem)
    {
        _isAccepted = accepted;
        Preview = preview;
        DateProblem = problem;
        GateChanged();
    }

    private void GateChanged()
    {
        RaisePropertyChanged(nameof(CanCreate));
        _create.RaiseCanExecuteChanged();
    }

    private void PickFolder()
    {
        if (_shell?.PickFolder(_folder) is { } folder)
        {
            Folder = folder;
        }
    }

    private async Task CreateAsync()
    {
        Forget();
        if (Request() is not { } request)
        {
            return;
        }

        var line = WindowsCommandLine.Join(request.ToWords());
        if (line.Length > ShortcutFile.LongestArguments)
        {
            Problem = _translate("shortcut.arguments_long");
            return;
        }

        var path = FullPath;
        try
        {
            if (await WriteAsync(_folder, path, new(_place.Program, line, _place.StartIn), new(Description(), IconFile(), _place.AsAdministrator)))
            {
                Made = TextFormat.Translate(_translate, "shortcut.made", path);
            }
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Problem = TextFormat.Translate(_translate, "shortcut.not_made", e.Message);
        }
    }

    /// <summary>Write the shortcut, over another one only on a yes. False when none was written: the folder is not
    /// there, which is said, or the answer was no, or the dialog has closed meanwhile.</summary>
    private async Task<bool> WriteAsync(string folder, string path, ShortcutTarget target, ShortcutLook look)
    {
        while (true)
        {
            // Off the window's thread, as the writing is: a folder on a share that has gone answers after seconds.
            var isThere = await Task.Run(() => Directory.Exists(folder) ? File.Exists(path) : (bool?)null);
            if (_isAbandoned)
            {
                return false;
            }

            if (isThere is null)
            {
                Problem = _translate("shortcut.folder_missing");
                return false;
            }

            if (isThere == true && _shell?.Confirm("shortcut.replace_title", "shortcut.replace", "shortcut.replace_yes") != true)
            {
                return false;
            }

            if (await SaveAsync(path, target, look, mayReplace: isThere == true))
            {
                return true;
            }

            // Somebody else has put one there since it was looked for, so it is asked about as any other is.
        }
    }

    /// <summary>The writing itself, during which the dialog stays. False when a file is there that nobody has said
    /// may be replaced.</summary>
    private async Task<bool> SaveAsync(string path, ShortcutTarget target, ShortcutLook look, bool mayReplace)
    {
        SetSaving(true);
        try
        {
            if (!mayReplace)
            {
                return await Task.Run(() => ShortcutFile.TryCreate(path, target, look));
            }

            await Task.Run(() => ShortcutFile.Save(path, target, look));
            return true;
        }
        finally
        {
            SetSaving(false);
        }
    }

    private void SetSaving(bool isSaving)
    {
        _isSaving = isSaving;
        RaisePropertyChanged(nameof(CanClose));
    }

    /// <summary>The application's own icon, so the shortcut is known by it. A script has none and neither has a
    /// session of services alone, so they get this program's.</summary>
    private string IconFile()
        => _setup.TargetPath.Length == 0 || ScriptTarget.IsScript(_setup.TargetPath) ? _place.Program : _setup.TargetPath;

    /// <summary>The line Explorer shows over the shortcut.</summary>
    private string Description() => TextFormat.Translate(_translate, "shortcut.description", InShort(TargetName), When());

    /// <summary>A name of a session with many services in it, cut where a reader has seen enough and a file name
    /// still has room.</summary>
    private static string InShort(string subject) => subject.Length > LongestSubject ? subject[..LongestSubject] : subject;

    private const int LongestSubject = 80;

    /// <summary>A name that says what starts and when, in characters a file name may hold.</summary>
    private string SuggestedName()
    {
        var starts = _setup.TargetPath.Length > 0 ? Path.GetFileNameWithoutExtension(_setup.TargetPath) : InShort(TargetName);
        var name = $"{starts} - {When().Replace(':', '-')}";
        return string.Join('-', name.Split(Path.GetInvalidFileNameChars()));
    }

    /// <summary>The date in a few words: the day, with the time unless it is midnight, the shift or the
    /// scenario's name.</summary>
    private string When() => Chosen switch
    {
        ShortcutDate.FromNow => TextFormat.Translate(
            _translate, "shortcut.now_shifted", Shift.Sign + Shift.Amount.Trim(), _translate(Shift.Unit.LabelKey)),
        ShortcutDate.Scenario => _scenario!.DisplayName,
        _ => _setup.Moment.Replace("T00:00:00", string.Empty, StringComparison.Ordinal).Replace('T', ' '),
    };

    private static bool IsWholePath(string folder)
        => folder.IndexOfAny(Path.GetInvalidPathChars()) < 0 && Path.IsPathFullyQualified(folder);
}
