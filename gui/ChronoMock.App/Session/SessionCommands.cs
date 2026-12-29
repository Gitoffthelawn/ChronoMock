using System.Windows.Input;

namespace ChronoMock.App;

/// <summary>
/// The substitution panel's actions, lifted off <see cref="SessionViewModel"/> so the view model stays a
/// holder of state and these stay a holder of behaviour (GUI rule 15), and so the rebuilt phase views can
/// bind <c>Command</c> instead of carrying a Click handler each - the released panel wrote 29 handlers into
/// one screen, which is what made it impossible to rearrange.
/// <para>
/// Two kinds live here. The view-model-only actions need nothing but the view model. The window-dependent
/// ones (the pickers, the clipboard, the confirm dialog) reach the window through an
/// <see cref="IShellInteraction"/> attached by the window with <see cref="AttachShell"/> - deliberately NOT
/// passed through the view model's constructor, which would couple every caller of that constructor (the
/// tests among them, one of which sits on the class-coupling ceiling) to a UI type the view model must not
/// know (rule 16). When no shell is attached - a phase rendered for the state sheet, or a view model built in
/// a test - the window commands' CanExecute still follows the data gate so the drawing matches the shipped
/// panel, and their work is a quiet no-op. Support and About are NOT here: they live on the window's title
/// bar, which is shell chrome the phases never show.
/// </para>
/// <para>
/// Every command's gate is read again whenever a view model it reads raises PropertyChanged, and the command is
/// told only when its gate gave a different answer (R5-WY4). This said "cheap and rare" and re-raised all
/// nineteen on every change, which was neither: a heartbeat raises fifteen properties, and the 256 coverage
/// reports of a large family raised 59 356 CanExecuteChanged, every one a re-query by the button bound to it.
/// Reading a gate is a few field reads, so reading all of them on every change keeps the one thing the old
/// way was right about - no second list of which property feeds which gate, to go stale without a sound.
/// </para>
/// </summary>
public sealed class SessionCommands
{
    private readonly RelayCommand _stop;
    private readonly RelayCommand<long> _speed;
    private readonly RelayCommand<string> _jump;
    private readonly RelayCommand<string> _setCustomSpeed;
    private readonly RelayCommand _today;
    private readonly RelayCommand _now;
    private readonly RelayCommand _repeat;
    private readonly AsyncRelayCommand _forget;
    private readonly RelayCommand _newSession;
    private readonly AsyncRelayCommand _chooseTarget;
    private readonly RelayCommand _browseFolder;
    private readonly RelayCommand _copySummary;
    private readonly RelayCommand _copyDiagnostics;
    private readonly AsyncRelayCommand _clearHistory;
    private readonly RelayCommand _chooseFirstScenario;
    private readonly RelayCommand _jumpToEntered;
    private readonly AsyncRelayCommand _start;
    private readonly AsyncRelayCommand _relativeApply;
    private readonly AsyncRelayCommand _refreshRecentTargets;
    private readonly AsyncRelayCommand _makeShortcut;
    private readonly List<Gate> _gates = [];
    private readonly ServiceConsent _consent;
    private IShellInteraction? _shell;

    internal SessionCommands(SessionViewModel session)
    {
        DiagnosticsCopy = SummaryCopy.Sibling();
        Targets = new TargetIntake(session.Setup, session.BeginNewSession);
        Requests = new SessionRequests(session.Setup, () => session.Planner, session.BeginNewSession);
        Subject = new SubjectCommands(session.Setup, Targets, () => session.Machine, () => session.IsIdle);
        _consent = session.Consent;

        // One reading of each gate, shared by the command that asks it and the watch that tells the command
        // when its answer changed - so the two can never disagree about what the gate is.
        Func<bool> canStart = () => session.Setup.CanStart;
        Func<bool> running = () => session.IsRunning;
        Func<bool> canEditTime = () => session.CanEditTime;
        Func<bool> idle = () => session.IsIdle;
        Func<bool> hasRecord = () => session.History.HasSelected;
        Func<bool> canJumpToEntered = () => session.IsRunning && session.JumpMoment.IsValid;
        Func<bool> canBeginNewSession = () => session.CanBeginNewSession;
        Func<bool> canCopySummary = () => session.CanCopySummary;
        Func<bool> hasDiagnostics = () => session.Result.HasDiagnostics;
        Func<bool> hasHistory = () => session.History.HasRecords;

        _start = new AsyncRelayCommand(session.StartAsync, canStart);
        _stop = new RelayCommand(session.RequestStop, running);
        _speed = new RelayCommand<long>(session.SendMultiplier, _ => running());
        _jump = new RelayCommand<string>(session.SendJump, _ => running());
        _setCustomSpeed = new RelayCommand<string>(session.SetCustomSpeed, _ => running());
        _relativeApply = new AsyncRelayCommand(session.Setup.Relative.ApplyAsync, canEditTime);

        // Re-check which recent targets still exist on disk as the list opens, so a wiped build output is
        // marked rather than silently offered (rule 6). Runs off the UI thread inside the view model - a dead
        // network path would otherwise freeze the window for as long as the share takes to fail. Idle only:
        // the list is start-only, and the box is disabled once a session is under way.
        _refreshRecentTargets = new AsyncRelayCommand(session.Setup.RefreshRecentTargetsAsync, idle);

        // Today and Now fill the At field in the SESSION zone (rule 2), never the OS clock - the selected
        // zone's bias is passed so the moment control stays zone-agnostic. Editable idle or while running.
        _today = new RelayCommand(
            () => session.Setup.Moment.SetToday(session.Setup.SelectedZone.BiasMinutes), canEditTime);
        _now = new RelayCommand(
            () => session.Setup.Moment.SetNow(session.Setup.SelectedZone.BiasMinutes), canEditTime);

        // Enter in the scenario filter picks the first hit - the keyboard's version of clicking the top row.
        // Editable-only like the moment fillers above, since choosing a scenario is what fills the At field.
        _chooseFirstScenario = new RelayCommand(session.Setup.ChooseFirstScenario, canEditTime);

        // Jump the running clock to the moment typed in the session's own field. Live only, and only once
        // that field holds a valid moment - a jump to a malformed date is a no-op the button refuses rather
        // than a silent failure. JumpMoment raises its OWN PropertyChanged as it is typed, which does not
        // travel through the view model's, so the gates are read from the field's changes too (below).
        _jumpToEntered = new RelayCommand(session.JumpToEnteredMoment, canJumpToEntered);

        // Repeat and Forget act on the row chosen in the history well (the list sets HistoryViewModel.Selected), so both
        // are enabled only with a chosen row. Repeat fills the setup form and starts nothing (rule 7).
        _repeat = new RelayCommand(
            () =>
            {
                if (session.History.Selected is { } record)
                {
                    session.LoadFromHistory(record);
                }
            },
            hasRecord);
        _forget = new AsyncRelayCommand(
            () => session.History.Selected is { } record ? session.History.RemoveAsync(record) : Task.CompletedTask,
            hasRecord);

        // New session returns a finished result to a fresh setup form (the result phase's one step forward),
        // so it only makes sense once the session has ended.
        _newSession = new RelayCommand(session.BeginNewSession, canBeginNewSession);

        // Window-dependent actions. CanExecute follows the data gate alone - the shell is checked in Execute,
        // so a shell-less render draws them exactly as the shipped panel would and a shell-less Execute is a
        // no-op rather than a crash. They read _shell late, so AttachShell before the first click is enough.
        _chooseTarget = new AsyncRelayCommand(ChooseTargetAsync, idle);
        _browseFolder = new RelayCommand(
            () =>
            {
                if (_shell?.PickFolder(session.Setup.WorkingFolder) is { } folder)
                {
                    session.Setup.WorkingFolder = folder;
                }
            },
            idle);
        _copySummary = new RelayCommand(
            () =>
            {
                if (_shell is not null)
                {
                    SummaryCopy.Report(_shell.CopyToClipboard(session.BuildSummary(_shell.Text)));
                }
            },
            canCopySummary);
        _copyDiagnostics = new RelayCommand(
            () =>
            {
                if (_shell is not null)
                {
                    DiagnosticsCopy.Report(_shell.CopyToClipboard(session.Result.DiagnosticsText));
                }
            },
            hasDiagnostics);
        _clearHistory = new AsyncRelayCommand(
            () =>
            {
                // Destructive, so it confirms first with the effect spelled out and the affirmative named
                // after what it does (zasady/13 section 11).
                return _shell is not null
                       && _shell.Confirm("history.clear_confirm", "history.clear_undone", "history.clear_title")
                    ? session.History.ClearAsync()
                    : Task.CompletedTask;
            },
            hasHistory);

        // The same gate as Start: a shortcut holds the session Start would run.
        _makeShortcut = new AsyncRelayCommand(() => MakeShortcutAsync(session), canStart);

        Watch(canStart, _start.RaiseCanExecuteChanged);
        Watch(canStart, _makeShortcut.RaiseCanExecuteChanged);
        Watch(running, _stop.RaiseCanExecuteChanged);
        Watch(running, _speed.RaiseCanExecuteChanged);
        Watch(running, _jump.RaiseCanExecuteChanged);
        Watch(running, _setCustomSpeed.RaiseCanExecuteChanged);
        Watch(canEditTime, _relativeApply.RaiseCanExecuteChanged);
        Watch(idle, _refreshRecentTargets.RaiseCanExecuteChanged);
        Watch(canEditTime, _today.RaiseCanExecuteChanged);
        Watch(canEditTime, _now.RaiseCanExecuteChanged);
        Watch(canEditTime, _chooseFirstScenario.RaiseCanExecuteChanged);
        Watch(canJumpToEntered, _jumpToEntered.RaiseCanExecuteChanged);
        Watch(hasRecord, _repeat.RaiseCanExecuteChanged);
        Watch(hasRecord, _forget.RaiseCanExecuteChanged);
        Watch(canBeginNewSession, _newSession.RaiseCanExecuteChanged);
        Watch(idle, _chooseTarget.RaiseCanExecuteChanged);
        Watch(idle, _browseFolder.RaiseCanExecuteChanged);
        Watch(canCopySummary, _copySummary.RaiseCanExecuteChanged);
        Watch(hasDiagnostics, _copyDiagnostics.RaiseCanExecuteChanged);
        Watch(hasHistory, _clearHistory.RaiseCanExecuteChanged);

        Watch(idle, Subject.RaiseCanExecuteChanged);

        // Every part whose state a gate reads. The audit has no action, so it is not one of them.
        foreach (var part in (ObservableObject[])[session, session.Setup, session.Result, session.History, session.JumpMoment])
        {
            part.PropertyChanged += (_, _) => CheckGates();
        }
    }

    /// <summary>Give the commands a window to open pickers and dialogs against. Called once by the window that
    /// hosts the phases, before it is shown - the view model never sees this (rule 16).</summary>
    public void AttachShell(IShellInteraction shell)
    {
        _shell = shell;
        _consent.AttachShell(shell);
        Subject.AttachShell(shell);
    }

    /// <summary>What the session is about beside a program to start: one that runs already, and Windows
    /// services.</summary>
    public SubjectCommands Subject { get; }

    /// <summary>Start the session (Start), or do nothing while one is already starting (async, no double run).</summary>
    public ICommand Start => _start;

    /// <summary>Make a shortcut that starts the session the form describes. It starts nothing itself.</summary>
    public ICommand MakeShortcut => _makeShortcut;

    /// <summary>End the running session cleanly - the target reverts to real time and is never killed (M-10).</summary>
    public ICommand Stop => _stop;

    /// <summary>Set the in-flight multiplier - 0 freezes. Parameter is the multiplier.</summary>
    public ICommand Speed => _speed;

    /// <summary>Jump the fake wall by a relative delta in flight (e.g. "+1d", "-1h"). Parameter is the delta.</summary>
    public ICommand Jump => _jump;

    /// <summary>Apply an arbitrary in-flight speed typed as "N" or "xN". Parameter is the raw text.</summary>
    public ICommand SetCustomSpeed => _setCustomSpeed;

    /// <summary>"Now, shifted" - fill the At field with a moment relative to now (the calculator's shift step).</summary>
    public ICommand RelativeApply => _relativeApply;

    /// <summary>Re-check which recent targets still exist, bound to the recent list opening (setup only).</summary>
    public ICommand RefreshRecentTargets => _refreshRecentTargets;

    /// <summary>Fill the At field with today at midnight, in the session zone.</summary>
    public ICommand Today => _today;

    /// <summary>Fill the At field with the current instant, in the session zone.</summary>
    public ICommand Now => _now;

    /// <summary>Pick the first scenario the filter left standing - the SearchBox binds this to Enter.</summary>
    public ICommand ChooseFirstScenario => _chooseFirstScenario;

    /// <summary>Jump the running clock to the moment typed in the session's jump field. Live only.</summary>
    public ICommand JumpToEntered => _jumpToEntered;

    /// <summary>Fill the setup form from the chosen history row. Never starts a session (rule 7).</summary>
    public ICommand Repeat => _repeat;

    /// <summary>Delete the chosen history row.</summary>
    public ICommand Forget => _forget;

    /// <summary>Return a finished result to a fresh setup form. Enabled only once the session has ended.</summary>
    public ICommand NewSession => _newSession;

    /// <summary>Pick an executable to run (a file picker), then fill the target. Never starts a session (rule 7).</summary>
    public ICommand ChooseTarget => _chooseTarget;

    /// <summary>Pick the working folder the target starts in (a folder picker).</summary>
    public ICommand BrowseFolder => _browseFolder;

    /// <summary>Copy the paste-into-ticket session summary to the clipboard.</summary>
    public ICommand CopySummary => _copySummary;

    /// <summary>Copy the diagnostics block (the core's stderr and parse errors) to the clipboard.</summary>
    public ICommand CopyDiagnostics => _copyDiagnostics;

    // A program the dialog has already found is taken as it was. A shortcut is read off the window's thread
    // for the program, arguments and folder it starts (R5-D80), and one that leads to no program says so, as
    // a dropped one does. Out of the constructor, whose every lambda counts against its complexity ceiling.
    private async Task ChooseTargetAsync()
    {
        if (_shell?.PickExecutable() is not { } path)
        {
            return;
        }

        if (!TargetIntake.IsShortcut(path))
        {
            Targets.Take(path);
            return;
        }

        if (await OfferAsync(path) is { } refusal)
        {
            _shell?.Tell(DroppedTarget.TitleFor(refusal.Key), refusal.Key, refusal.Detail);
        }
    }

    /// <summary>
    /// Offer a file as what to run: a program or a shortcut to one fills the target, and a shortcut made by this
    /// program fills the whole form (ADR-35). Nothing starts (rule 7). Null when it was taken.
    /// </summary>
    internal async Task<Refusal?> OfferAsync(string path)
    {
        Refusal? refusal = null;
        var taken = await Targets.TakeAsync(
            path, async (request, isNewest) => refusal = await Requests.FillAsync(request, isNewest));
        return refusal ?? (TargetIntake.RefusalKey(taken) is { Length: > 0 } key ? new Refusal(key) : null);
    }

    /// <summary>A date still being computed is waited for, as Start waits for it: the shortcut would otherwise
    /// keep the one from before.</summary>
    private async Task MakeShortcutAsync(SessionViewModel session)
    {
        if (await session.Setup.WhenMomentCurrentAsync() && session.Setup.CanStart)
        {
            _shell?.MakeShortcut(new ShortcutViewModel(session.Setup, session.Planner));
        }
    }

    /// <summary>Where a session asked for in words fills the form.</summary>
    internal SessionRequests Requests { get; }

    /// <summary>Where a dropped file or a picked shortcut becomes the target.</summary>
    internal TargetIntake Targets { get; }

    /// <summary>What the last summary copy did, said on its button for a moment (R5-D81).</summary>
    public CopyOutcome SummaryCopy { get; } = new();

    /// <summary>The same for the diagnostics - on the same screen, so one copy silences the other's.</summary>
    public CopyOutcome DiagnosticsCopy { get; }

    /// <summary>Clear the whole history, after confirming - a re-run re-creates one.</summary>
    public ICommand ClearHistory => _clearHistory;

    private void Watch(Func<bool> gate, Action tell) => _gates.Add(new Gate(gate, tell));

    /// <summary>Read every gate again and tell each command whose gate now answers differently. A change of
    /// state may flip any of them, and which one is not told by the property's name - that would be a second
    /// copy of each gate's inputs.</summary>
    private void CheckGates()
    {
        foreach (var gate in _gates)
        {
            gate.Check();
        }
    }

    /// <summary>One command's gate and the answer it last gave, read when the command was built.</summary>
    private sealed class Gate(Func<bool> read, Action tell)
    {
        private bool _last = read();

        /// <summary>Tell the command when the gate answers differently from the last time it was read.</summary>
        public void Check()
        {
            var now = read();
            if (now != _last)
            {
                _last = now;
                tell();
            }
        }
    }
}
