using System.Collections.ObjectModel;
using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// The setup form: which application to run, at what moment, in which zone, at what rate and with which
/// options. It fills itself from a file, a shortcut, a scenario, "now, shifted" or a past session, and says
/// why a session cannot start from it yet. It never starts one (untouchable rule 7).
/// <para>
/// The mode is the one field a running session reads too. The form does not know about sessions - it raises
/// <see cref="ModeChosen"/> and whoever holds a session decides what that means.
/// </para>
/// </summary>
public sealed class SetupViewModel : ObservableObject
{
    private readonly Func<bool> _isIdle;
    private readonly MomentRequests _moments;
    // Whether the WINDOW runs as administrator, told once by whoever builds the view model.
    private readonly bool _canReachElevated;
    private string? _targetPath;
    private JoinedProgram? _joined;
    private RecentTarget? _selectedTarget;
    private string _targetNoteKey = string.Empty;
    private string _targetArgs = string.Empty;
    private string _workingFolder = string.Empty;
    private bool _momentPending; // Start gave up waiting for the newest date - refused until it lands
    private bool _momentIsDefault = true;
    private ScenarioItem? _selectedScenario;
    private string _scenarioExplains = string.Empty;
    private string _scenarioErrorKey = string.Empty;
    private ZoneOption _selectedZone;
    private ModeOption _selectedMode;
    private bool _showingRate; // guard: following a running session's rate is not the user choosing a mode
    private bool _scaleDuration = true;
    private bool _scaleQpc;
    private bool _scaleWaits;
    private bool _forceStart;
    private bool _reachEmbedded = true;
    private bool _reachElevatedEmbedded;
    private bool _keepBackgroundTimers;
    private bool _geckoSandboxOff;

    /// <param name="calcClient">The engine a scenario and "now, shifted" are computed by, or null without one.</param>
    /// <param name="scenarios">The scenario list, an empty one when null.</param>
    /// <param name="canReachElevated">Whether this window runs as administrator.</param>
    /// <param name="momentWait">How long Start waits for a date still being computed, the default when null.</param>
    /// <param name="isIdle">Whether no session is running, read at the moment of use. The owner says when it
    /// changes (<see cref="IdleChanged"/>).</param>
    /// <param name="pastTargets">The applications run before, newest first, for the recent list.</param>
    internal SetupViewModel(
        ICalcEngine? calcClient,
        ScenarioPicker? scenarios,
        bool canReachElevated,
        TimeSpan? momentWait,
        Func<bool> isIdle,
        IEnumerable<string> pastTargets)
    {
        _isIdle = isIdle;
        _canReachElevated = canReachElevated;
        ScenarioPicker = scenarios ?? new ScenarioPicker();
        Services = new ServiceChoice(canReachElevated);
        Services.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(ServiceChoice.HasAny))
            {
                RaiseSubjectChanged();
            }
        };

        // 🔴 UTC, changed 2026-09-12, and UTC+02:00 before that. The old default was one market's summer
        // time and read on a first run as somebody's local clock without saying whose - while the list it
        // comes from covers Poland and the United States only, so for most of the world nothing in it is
        // right and an arbitrary default is worse than a neutral one. UTC is deterministic, universally
        // understood, and does not pretend to be anybody's.
        //
        // It also makes the default MOMENT true: 2038-01-19T03:14:07 is the 32-bit boundary in UTC, and at
        // +02:00 it was two hours past it. The two defaults now agree with each other.
        _selectedZone = TimeInputs.Zones.First(z => z.BiasMinutes == 0);

        // 🔴 FLOWING, not x60, changed 2026-09-12 on the owner's decision. This tool's promise is that an
        // application sees a different DATE - running it sixty times faster as well is the second feature,
        // and defaulting to it meant a first run got an effect it never asked for. It was never hidden:
        // the sentence above Start has always named the rate. It was simply a surprise, and a surprise on
        // a first run is a cost paid by everyone once.
        _selectedMode = TimeInputs.Modes.First(m => m.Mode == "flow");

        // The scenario list and the relative line fill the same field the At row edits, through ONE set of
        // requests, so a late answer from either can never overwrite whichever was asked later or a date
        // typed since (R4-S25). Both read the zone at the moment of use, so changing the zone changes what
        // "now plus one day" means without any wiring between the two.
        _moments = new MomentRequests(Moment, calcClient, () => SelectedZone.BiasMinutes, momentWait);
        Relative = new RelativeMomentViewModel(_moments);

        // A Start refused for a date still being computed comes back the moment that date lands, or the
        // moment the field is typed in - both make the field current again.
        _moments.CurrentChanged += (_, _) =>
        {
            if (_momentPending && _moments.IsCurrent)
            {
                SetMomentPending(false);
            }
        };

        // Ship with the same default moment the panel had before these inputs existed.
        Moment.LoadCanonical(DefaultMomentUtc);
        Moment.Changed += (_, _) => OnMomentChanged();

        RecentTargets.CollectionChanged += (_, _) => RaisePropertyChanged(nameof(HasRecentTargets));
        SeedRecentTargets(pastTargets);
    }

    /// <summary>The 32-bit time boundary, in UTC.</summary>
    private const string DefaultMomentUtc = "2038-01-19T03:14:07";

    /// <summary>
    /// Open the form in the zone from the settings, before anybody has touched it. The suggested moment moves
    /// with the zone, so it is still the same instant and what the screen says about it is still true. A zone
    /// this version does not offer leaves UTC standing.
    /// </summary>
    internal void OpenInZone(int? biasMinutes)
    {
        if (Zones.FirstOrDefault(z => z.BiasMinutes == biasMinutes) is not { } zone)
        {
            return;
        }

        SelectedZone = zone;
        Moment.LoadInZone(DefaultMomentUtc, fromBiasMinutes: 0, toBiasMinutes: zone.BiasMinutes);
        _momentIsDefault = true;
        RaisePropertyChanged(nameof(MomentIsDefault));
    }

    /// <summary>Raised when the USER picks a mode - not when the list follows a running session's rate
    /// (<see cref="ShowRate"/>), so a heartbeat never bounces back as a command.</summary>
    internal event EventHandler? ModeChosen;

    /// <summary>Whether no session is running - the target and the options may change only then.</summary>
    internal bool IsIdle => _isIdle();

    /// <summary>The setup the form holds right now - what Start takes as the session's setup. What says how a
    /// program is started is left out when none is (<see cref="StartsProgram"/>), so neither the record nor the
    /// report claims arguments nobody was given.</summary>
    internal SessionSetup Current => new(
        _targetPath ?? string.Empty,
        Moment.Canonical,
        SelectedZone,
        SelectedMode,
        StartsProgram ? _targetArgs : string.Empty,
        StartsProgram ? _workingFolder : string.Empty,
        _scaleDuration,
        _scaleQpc,
        _scaleWaits,
        _keepBackgroundTimers,
        _geckoSandboxOff,
        _forceStart,
        _reachEmbedded,
        WantsElevatedEmbedded,
        StartsProgram ? Script.Start : ScriptStart.None)
    {
        Joined = _joined,
        Services = Services.Chosen,
    };

    /// <summary>True when a session may be started: nothing is running, a target or a service is chosen and this
    /// window can restart the services, the moment is valid, and it is not standing in for a chosen scenario
    /// that gave no date (R4-Z2) - the field then still holds the date from before the choice, and starting with
    /// it would start a session the tester did not choose. Nor while a Start already gave up waiting for the
    /// newest date to be computed - it comes back the moment that date lands or the field is typed in.</summary>
    public bool CanStart => IsIdle && HasSubject && !Services.IsOutOfReach && Moment.IsValid
        && !HasScenarioError && !_momentPending;

    /// <summary>
    /// Why Start is refusing, as a translation key, or empty when it is not refusing.
    /// </summary>
    /// <remarks>
    /// 🔴 ONE REASON FOR EVERY REFUSAL, because the screen used to have one for exactly one of the three.
    /// The sentence above Start was bound to "no application chosen", so with an application picked and an
    /// unreadable date the footer lost the contract line as well (there is no moment to promise) and
    /// printed nothing at all: a disabled button with no account of itself, which is the one thing this
    /// phase is not allowed. At the window's floor the field's own red message is off-screen, so the
    /// footer was the only place left to say it and it was silent.
    ///
    /// Total by construction - every term of <see cref="CanStart"/> has a branch here, in the order the
    /// reader meets them. A gap would put the hole straight back.
    /// </remarks>
    public string StartRefusalKey => this switch
    {
        { IsIdle: false } => "setup.already_running",
        { HasSubject: false } => "setup.needs_target",
        { Services.IsOutOfReach: true } => "setup.services_need_admin",
        { Moment.IsValid: false } => "setup.needs_moment",
        { HasScenarioError: true } => "setup.scenario_failed",
        { _momentPending: true } => "setup.moment_pending",
        _ => string.Empty,
    };

    /// <summary>Whether <see cref="StartRefusalKey"/> has something to say. Exactly the negation of
    /// <see cref="CanStart"/>, and asserted to be so - the two are read by one footer and must never
    /// disagree about whether a session can begin.</summary>
    public bool HasStartRefusal => StartRefusalKey.Length > 0;

    /// <summary>Path to the target executable to run, chosen by the user (or a bundled default in dev).</summary>
    public string? TargetPath
    {
        get => _targetPath;
        private set
        {
            if (Set(ref _targetPath, value))
            {
                TargetNoteKey = string.Empty; // a note on how the target was filled is about the one before
                Script.Follow(value);
                PromoteRecentTarget(value);
                RaisePropertyChanged(nameof(TargetName));
                RaisePropertyChanged(nameof(HasTarget));
                RaisePropertyChanged(nameof(ShowsDropHint));
                RaiseSubjectChanged();
            }
        }
    }

    /// <summary>The Windows services that go on the session's clock beside the target, or without one
    /// (ADR-40).</summary>
    public ServiceChoice Services { get; }

    /// <summary>Whether there is anything a session could be about.</summary>
    private bool HasSubject => HasTarget || Services.HasAny;

    /// <summary>The program that runs already and would join the session, or null when the target is one the
    /// session starts. Choosing any other target, the same file included, ends it.</summary>
    public JoinedProgram? Joined
    {
        get => _joined;
        private set
        {
            if (Set(ref _joined, value))
            {
                RaisePropertyChanged(nameof(IsJoining));
                RaisePropertyChanged(nameof(JoinsLine));
                RaiseSubjectChanged();
            }
        }
    }

    public bool IsJoining => _joined is not null;

    /// <summary>What joining means, with the number of the process: two copies of one program look the same by
    /// everything else.</summary>
    public string JoinsLine => _joined is { } program
        ? TextFormat.Translate(TranslationKeyConverter.Resolve, "setup.joins", program.Pid)
        : string.Empty;

    /// <summary>Whether the session starts a program - what decides if there is anybody to hand arguments, a
    /// folder or a way of starting to. A form with nothing chosen yet still offers them.</summary>
    public bool StartsProgram => !IsJoining && (HasTarget || !Services.HasAny);

    /// <summary>The other side of <see cref="StartsProgram"/>, for the line that says why the options of a start
    /// are grey.</summary>
    public bool StartsNoProgram => !StartsProgram;

    /// <summary>Whether the options of a start can be changed now.</summary>
    public bool StartOptionsEnabled => IsIdle && StartsProgram;

    /// <summary>Whether the target can be taken off the form: only while services are chosen, because without
    /// them a form with no target can start nothing.</summary>
    public bool CanLeaveTarget => HasTarget && Services.HasAny;

    /// <summary>The chosen target's file name for display, empty when none is chosen.</summary>
    public string TargetName => _targetPath is null ? string.Empty : Path.GetFileName(_targetPath);

    /// <summary>True once a target has been chosen - Start stays disabled until then.</summary>
    public bool HasTarget => _targetPath is not null;

    /// <summary>Whether to show the "or drop an application here" hint: only until a target is set, after
    /// which the hint has done its job and would be noise on every later run (chrono-mock 7.1 pt 1). Drag
    /// and drop stays available either way.</summary>
    public bool ShowsDropHint => _targetPath is null;

    /// <summary>Translation key for how the target was filled in, when that filled more than the target -
    /// a shortcut brings its arguments and working folder, which stand in a folded section (R5-D80). Empty
    /// otherwise, and emptied when the target changes or a session starts.</summary>
    public string TargetNoteKey
    {
        get => _targetNoteKey;
        private set { if (Set(ref _targetNoteKey, value)) { RaisePropertyChanged(nameof(HasTargetNote)); } }
    }

    /// <summary>True while <see cref="TargetNoteKey"/> has something to say.</summary>
    public bool HasTargetNote => _targetNoteKey.Length > 0;

    /// <summary>Targets used before, newest first (chrono-mock 7.1 pt 1). Seeded from the session history
    /// on construction and re-ordered as targets are chosen, so the picker only has to be opened for a
    /// target this machine has never run.
    /// <para>
    /// It is a VIEW over the history, held in memory: deleting or clearing history does not empty it (that
    /// would blank the current selection mid-setup), and a target chosen but never launched lives for this
    /// run only - history records a session, and a session that never started is not one.
    /// </para></summary>
    public ObservableCollection<RecentTarget> RecentTargets { get; } = [];

    /// <summary>True when there is at least one recent target - the dropdown binds its visibility here, so
    /// a first run with no history shows the bare Choose… button instead of an empty control.</summary>
    public bool HasRecentTargets => RecentTargets.Count > 0;

    /// <summary>The dropdown's selection: the current target, always present in <see cref="RecentTargets"/>.
    /// Setting it CHOOSES that target and nothing else - it never starts a session (untouchable rule 7).
    /// A null write is ignored: WPF clears the selection while the list is re-ordered, and that must not
    /// read as "the user unchose the target".</summary>
    public RecentTarget? SelectedTarget
    {
        get => _selectedTarget;
        set
        {
            if (value is not null && !RecentTarget.SamePath(value.FullPath, _targetPath ?? string.Empty))
            {
                SetTarget(value.FullPath); // one path in: promotion and every dependent property follow
            }
        }
    }

    /// <summary>Command-line arguments for the target (chrono-mock 7.1 pt 1), as one line the tester types.
    /// Split into the wire's argument list by <see cref="TargetArguments"/>, which mirrors the CLI's own
    /// rule so <c>--args</c> and this field cannot launch the same application two different ways.
    /// Start-only: arguments are fixed once the process exists.</summary>
    public string TargetArgs
    {
        get => _targetArgs;
        set { if (Set(ref _targetArgs, value)) { RaisePropertyChanged(nameof(HasTargetArgs)); } }
    }

    /// <summary>Whether anything was typed in the arguments field.</summary>
    /// <remarks>
    /// 🔴 It exists because the launch fields now live INSIDE the speed section, and a folded section has
    /// to say what is set inside it or folding becomes hiding. The header shows a chip rather than the
    /// text: an argument list is as long as somebody makes it, and a summary that grew with it would push
    /// the rate and the option chips off the right-hand side.
    /// </remarks>
    public bool HasTargetArgs => StartsProgram && _targetArgs.Length > 0;

    /// <summary>Working folder for the target (chrono-mock 7.1 pt 1). Empty means "do not ask for one", and
    /// the target then inherits ours - the behaviour every session had before this field existed. The wire
    /// and the mechanism have carried <c>cwd</c> since the protocol was written - only the two surfaces
    /// never offered it. Start-only.</summary>
    public string WorkingFolder
    {
        get => _workingFolder;
        set { if (Set(ref _workingFolder, value)) { RaisePropertyChanged(nameof(HasWorkingFolder)); } }
    }

    /// <summary>Whether a working folder was named. See <see cref="HasTargetArgs"/> for why it is a chip
    /// in the folded header rather than the path itself - a path is even longer than an argument list.</summary>
    public bool HasWorkingFolder => StartsProgram && _workingFolder.Length > 0;

    /// <summary>The editable moment (a date and optional time in the session zone, rule 2). The shared
    /// MomentInput control binds to it, and MomentParse composes it culture-invariantly (locale-safe).</summary>
    public MomentField Moment { get; } = new();

    /// <summary>
    /// The moment about to be handed to the target, written out the way a person reads a date
    /// (chrono-mock 7.1 pt 3): "Tuesday, 31 December 2027, 23:59:50 (-05:00)".
    /// <para>
    /// The panel's own inputs are deliberately locale-invariant ISO, because a machine in one locale and a
    /// test VM in another must not read the same typed date differently. That safety costs readability -
    /// "2027-12-31" does not tell you it is a Tuesday, and the weekday is often the whole point of the
    /// test. This line pays it back WITHOUT weakening the input: it is output only, and it is where a
    /// mistyped year or an off-by-one month becomes visible before the application starts.
    /// </para>
    /// <para>
    /// Formatted in the interface language (the weekday name is interface text, not data), and always
    /// carries the session zone explicitly - a bare date would be the exact ambiguity rule 2 exists to
    /// prevent.
    /// </para>
    /// </summary>
    public string MomentPreview
        => Moment.IsValid ? ClockView.FormatMoment(Moment.Canonical, _selectedZone.Label) : string.Empty;

    /// <summary>Whether the preview line has something to say. False for a moment that does not parse -
    /// the validation message takes that line instead, so the two never appear together and the row
    /// never changes height.</summary>
    public bool HasMomentPreview => MomentPreview.Length > 0;

    /// <summary>
    /// True while the date field still holds the moment this build ships with, and nobody has touched it.
    /// </summary>
    /// <remarks>
    /// 🔴 It exists so the screen can SAY where that date came from. A field pre-filled with a date in
    /// 2038 looks arbitrary to somebody opening the tool for the first time, and an unexplained value is
    /// a value nobody trusts. It is the 32-bit time boundary and worth suggesting - it just has to admit
    /// as much, and only for as long as it is still true.
    /// </remarks>
    public bool MomentIsDefault => _momentIsDefault;

    /// <summary>
    /// Whether the footer promises the application this moment: the field holds one, and it is not standing
    /// in for a chosen scenario that gave no date (R4-Z2).
    /// </summary>
    /// <remarks>
    /// The promise and the field are two things here. The moment section's own summary goes on describing
    /// what the field holds, but the footer is the contract above Start, and beside a Start that refuses
    /// it promised the date from before the choice - one the tester did not choose and Start would not use.
    /// </remarks>
    public bool HasContract => HasMomentPreview && !HasScenarioError && !_momentPending;

    /// <summary>The "relative to now" line under the moment field - the panel's <c>--at +30d</c>.</summary>
    public RelativeMomentViewModel Relative { get; }

    /// <summary>The session-zone options (fixed offsets, MVP markets).</summary>
    public IReadOnlyList<ZoneOption> Zones => TimeInputs.Zones;

    /// <summary>The time-mode options (flowing, frozen, xN).</summary>
    public IReadOnlyList<ModeOption> Modes => TimeInputs.Modes;

    public ZoneOption SelectedZone
    {
        get => _selectedZone;
        // The preview names the zone, so changing the zone rewrites the line - the same moment in a
        // different zone is a different thing for the target to see (rule 2).
        set
        {
            if (Set(ref _selectedZone, value))
            {
                RaiseMomentPreviewChanged();
                AskAgainInZone();
            }
        }
    }

    public ModeOption SelectedMode
    {
        get => _selectedMode;
        set
        {
            if (Set(ref _selectedMode, value) && !_showingRate && value is not null)
            {
                ModeChosen?.Invoke(this, EventArgs.Empty);
            }
        }
    }

    /// <summary>Scale the duration axis too (chrono-mock 11.1 pt 4): with a multiplier, timers, sleeps and
    /// tick counts advance N times as well, so a countdown or animation runs N times faster - not just the
    /// wall clock. ON by default in the window: a tester who picks x60 and sees the date run while the
    /// countdown beside it stands reads it as a speed that does not work (owner, 2026-12-24). The command line
    /// keeps it opt-in. Maps to the wire <c>scale_duration</c>.</summary>
    public bool ScaleDuration
    {
        get => _scaleDuration;
        set
        {
            if (Set(ref _scaleDuration, value))
            {
                RaisePropertyChanged(nameof(LeavesTimers));
                RaisePropertyChanged(nameof(ScaleWaitsEnabled));
                // The time limits are kept on the clock this option speeds up, so without it they go too: a box
                // left ticked and greyed would claim a session the core refuses.
                if (!value)
                {
                    ScaleWaits = false;
                }
            }
        }
    }

    /// <summary>The opt-out, for the folded header's chip, as <see cref="LeavesEmbeddedPages"/> is.</summary>
    public bool LeavesTimers => !_scaleDuration;

    /// <summary>Whether the option below can be changed now: idle, and the one it rides on still on.</summary>
    public bool ScaleWaitsEnabled => IsIdle && _scaleDuration;

    /// <summary>Also run the time limits of object waits at the session's speed (ADR-37): many timers of .NET,
    /// Python, Java and Node.js are such a wait. Off by default, because a limit can be the timeout of a disk or
    /// a server, which then runs out on an answer that came in its normal time. Maps to the wire
    /// <c>scale_waits</c>.</summary>
    public bool ScaleWaits { get => _scaleWaits; set => Set(ref _scaleWaits, value); }

    /// <summary>Also scale QueryPerformanceCounter (ADR-2 reversal, opt-in). QPC backs the monotonic/elapsed
    /// clock of Python 3.13+ (monotonic/perf_counter), .NET (Stopwatch) and Java (nanoTime) - with this on,
    /// a timer built on those accelerates too. SEPARATE from ScaleDuration because scaling QPC can distort a
    /// target that times its rendering off QPC. Off by default (ADR-2). Maps to the wire <c>scale_qpc</c>.</summary>
    public bool ScaleQpc { get => _scaleQpc; set => Set(ref _scaleQpc, value); }

    /// <summary>Start the web engine with its slowdown of timers in hidden windows switched off (R4-N28): a
    /// minimized window then keeps the session speed, and the application works at full pace while hidden.
    /// For a Chromium or Electron application and the web pages inside an application. Off by default.
    /// Maps to the wire <c>target.keep_background_timers</c>. Start-only.</summary>
    public bool KeepBackgroundTimers { get => _keepBackgroundTimers; set => Set(ref _keepBackgroundTimers, value); }

    /// <summary>Start the application with the sandbox of the Gecko engine switched off (ADR-28), so the
    /// pages of an application on Mozilla's Gecko engine follow the session clock. The application
    /// then runs without that protection until it closes. Off by default. Maps to the wire
    /// <c>target.gecko_sandbox</c>, inverted. Start-only.</summary>
    public bool GeckoSandboxOff { get => _geckoSandboxOff; set => Set(ref _geckoSandboxOff, value); }

    /// <summary>Run even when the opening verdict says the substitution did not take effect. Off by
    /// default: the core stops the target in that case, because an application that looks time-shifted
    /// but is not produces evidence about a session that never happened. Start-only.</summary>
    public bool ForceStart { get => _forceStart; set => Set(ref _forceStart, value); }

    /// <summary>Reach the web pages inside the application through its embedded web engine's debugging
    /// port (docs/09). ON by default - covering those pages is the product's promise, and what the switch
    /// buys the tester who turns it off is that no debugging port opens in their application for the
    /// session. Maps to the wire <c>target.embedded</c>. Start-only.</summary>
    public bool ReachEmbedded
    {
        get => _reachEmbedded;
        set
        {
            if (Set(ref _reachEmbedded, value))
            {
                RaisePropertyChanged(nameof(LeavesEmbeddedPages));
                RaisePropertyChanged(nameof(ElevatedEmbeddedEnabled));
                // The option below rides on this one, so turning the channel off turns it off too: a box
                // left ticked and greyed would claim a session that Start then does not run.
                if (!value)
                {
                    ReachElevatedEmbedded = false;
                }
            }
        }
    }

    /// <summary>The opt-out, for the folded header's chip: reaching the pages is the default, so the chip
    /// shows only when the tester turned it off - a chip for every session would say nothing.</summary>
    public bool LeavesEmbeddedPages => !_reachEmbedded;

    /// <summary>Whether this window runs as administrator, which is what makes the option below usable:
    /// an application started from an elevated window is elevated too, and WebView2 then ignores the
    /// setting the session reaches its pages through (docs/09 section 12.19). Told once at construction -
    /// a process cannot change its token - and false for a view model built bare.</summary>
    public bool CanReachElevatedEmbedded => _canReachElevated;

    /// <summary>The other side of <see cref="CanReachElevatedEmbedded"/>, for the line that says what the
    /// option needs when it cannot be used - a view binds a visibility to a flag, not to its negation.</summary>
    public bool ElevatedEmbeddedUnavailable => !_canReachElevated;

    /// <summary>Whether the option can be changed now: idle, an elevated window, and the channel it rides
    /// on still on.</summary>
    public bool ElevatedEmbeddedEnabled => StartOptionsEnabled && _canReachElevated && _reachEmbedded;

    /// <summary>Reach the web pages of an application that runs as administrator: the session writes one
    /// WebView2 value to the machine registry for its duration and removes it at the end (docs/09 section
    /// 12.19). OFF by default, because it changes the machine and opens a debugging port in an application
    /// with administrator rights. Maps to the wire <c>target.elevated_embedded</c>. Start-only.</summary>
    public bool ReachElevatedEmbedded
    {
        get => _reachElevatedEmbedded;
        set => Set(ref _reachElevatedEmbedded, value);
    }

    /// <summary>What Start asks of the core: the tick, held to what can be done. A window that is not
    /// elevated cannot ask (the core would refuse it, and the box is greyed), and the option has nothing to
    /// ride on without the channel.</summary>
    private bool WantsElevatedEmbedded => _reachElevatedEmbedded && _canReachElevated && _reachEmbedded;

    /// <summary>The options of a script, offered only while the target is one (ADR-32). Start-only.</summary>
    public ScriptOptions Script { get; } = new();

    /// <summary>The scenario list this form offers, and the text that narrows it (chrono-mock 7.1 pt 2). See
    /// <see cref="ChronoMock.App.ScenarioPicker"/> for why the SELECTION is here and not there.</summary>
    public ScenarioPicker ScenarioPicker { get; }

    /// <summary>
    /// Read the scenario list, once the window is shown. Never from the constructor: reading the catalogue
    /// runs the engine now (R4/18), and a window built in a test must start nothing. Without a catalogue (a
    /// test that gives none) the list is read as empty.
    /// </summary>
    public Task EnsureScenariosAsync() => ScenarioPicker.LoadAsync();

    /// <summary>The chosen scenario. Setting it computes its moment and fills the date - and nothing else:
    /// it never starts a session (untouchable rule 7) and never touches the time mode, which is a separate
    /// axis the tester set deliberately.</summary>
    public ScenarioItem? SelectedScenario
    {
        get => _selectedScenario;
        set
        {
            if (Set(ref _selectedScenario, value))
            {
                RaisePropertyChanged(nameof(HasSelectedScenario));
                ScenarioPicker.SetChosen(value is not null);
                ScenarioExplains = value?.DisplayExplains ?? string.Empty;
                if (value is not null)
                {
                    _ = ApplyScenarioAsync(value);
                }
            }
        }
    }

    /// <summary>
    /// The scenarios in the window's new language, with the chosen one still chosen. The list drops its
    /// selection when its rows are replaced, so the same scenario is put back here - as the field and not
    /// through the property, which would compute its date again over what the form holds.
    /// </summary>
    internal void Reword()
    {
        var chosen = _selectedScenario;
        ScenarioPicker.Reword();
        if (chosen is null)
        {
            return;
        }

        _selectedScenario = ScenarioPicker.Find(chosen.Id);
        ScenarioExplains = _selectedScenario?.DisplayExplains ?? string.Empty;
        ScenarioPicker.SetChosen(HasSelectedScenario);
        RaisePropertyChanged(nameof(SelectedScenario));
        RaisePropertyChanged(nameof(HasSelectedScenario));
    }

    /// <summary>Whether a scenario is chosen. The other half - the number on offer, shown only while none is
    /// and the list is read - is <see cref="ScenarioPicker.ShowsCount"/>, told by
    /// <see cref="ScenarioPicker.SetChosen"/>.</summary>
    public bool HasSelectedScenario => _selectedScenario is not null;

    /// <summary>The chosen scenario's "what this date tests" line, straight from the catalogue (DATA
    /// locales, not interface keys - the author wrote it, we do not translate it).</summary>
    public string ScenarioExplains { get => _scenarioExplains; private set => Set(ref _scenarioExplains, value); }

    /// <summary>Translation key naming why a scenario could not be turned into a date, empty when fine. A
    /// scenario that will not compute says so instead of leaving the old date in place (rule 6).</summary>
    public string ScenarioErrorKey
    {
        get => _scenarioErrorKey;
        private set
        {
            if (Set(ref _scenarioErrorKey, value))
            {
                RaisePropertyChanged(nameof(HasScenarioError));
                RaisePropertyChanged(nameof(HasContract));
                RaiseStartChanged();
            }
        }
    }

    public bool HasScenarioError => _scenarioErrorKey.Length > 0;

    /// <summary>
    /// Choose the first scenario the filter left standing - the keyboard equivalent of clicking the top row,
    /// which <see cref="Controls.SearchBox"/> binds to Enter.
    /// </summary>
    /// <remarks>
    /// No-op when nothing matched, and deliberately so it never CLEARS a choice: Enter on an empty result
    /// must not undo the scenario already picked, which the filter is allowed to leave standing (see
    /// <see cref="ChronoMock.App.ScenarioPicker"/>). Setting <see cref="SelectedScenario"/> is the same path a click takes,
    /// so the moment is computed once, here as there.
    /// </remarks>
    public void ChooseFirstScenario()
    {
        if (ScenarioPicker.Visible.FirstOrDefault() is { } first)
        {
            SelectedScenario = first;
        }
    }

    /// <summary>
    /// Turn a scenario into a concrete moment and fill the date with it.
    /// <para>
    /// The preset is unpacked into explicit steps and evaluated through the ordinary calc grammar, NOT
    /// through <c>calc --preset</c>: that path gates on <c>applies_to</c> and refuses a substitution-only
    /// preset, which is exactly the half of the catalogue this panel exists to offer. The engine stays the
    /// single source of the date either way (rule 16) - nothing here computes a calendar.
    /// </para>
    /// <para>
    /// The answer fills the field only while this is still the newest request and nothing was typed since
    /// (R4-S25) - see <see cref="MomentRequests"/>.
    /// </para>
    /// </summary>
    internal async Task ApplyScenarioAsync(ScenarioItem scenario)
    {
        ArgumentNullException.ThrowIfNull(scenario);
        ScenarioErrorKey = string.Empty;

        if (await _moments.ChooseScenarioAsync(scenario) is { } errorKey)
        {
            ScenarioErrorKey = errorKey;
        }
    }

    /// <summary>Choose the target executable to run (from the picker, the recent list, or the dev default).
    /// A file that has to be checked or read first - a drop, a shortcut - comes through
    /// <see cref="TargetIntake"/>.</summary>
    public void SetTarget(string path)
    {
        TargetNoteKey = string.Empty; // what it says is about the choice before, also when the file is the same
        Joined = null;
        TargetPath = path;
    }

    /// <summary>Take a program that runs already: the session joins it instead of starting one (ADR-40).</summary>
    internal void Join(JoinedProgram program)
    {
        ArgumentNullException.ThrowIfNull(program);
        SetTarget(program.Path);
        Joined = program;
    }

    /// <summary>Start the program anew instead of joining the one that runs. <paramref name="noteKey"/> says why
    /// when nobody asked for it.</summary>
    internal void StartInstead(string noteKey = "")
    {
        Joined = null;
        TargetNoteKey = noteKey;
    }

    /// <summary>Take the target off the form, for a session of the chosen services alone.</summary>
    internal void LeaveTarget()
    {
        StartInstead();
        TargetPath = null;
    }

    /// <summary>Take the program a shortcut starts, with the arguments and working folder it starts it with
    /// (R5-D80), and say so - the two fields stand in a folded section, and filling them where nobody can see
    /// would hand a session arguments the tester never read. Nothing starts (rule 7).</summary>
    public void SetTargetFromShortcut(string program, string arguments, string workingFolder)
    {
        SetTarget(program);
        TargetArgs = arguments;
        WorkingFolder = workingFolder;
        TargetNoteKey = "setup.from_shortcut";
    }

    /// <summary>Say how the form is being filled, or was, under the target: a session read from a shortcut fills
    /// all of it, the folded sections included.</summary>
    internal void SayOfTarget(string noteKey) => TargetNoteKey = noteKey;

    /// <summary>Take a moment together with its zone (rule 2 - a moment never travels without one). A zone the
    /// closed catalogue does not offer leaves the current one standing.</summary>
    internal void TakeMoment(string momentLocal, int zoneBias)
    {
        Moment.LoadCanonical(momentLocal);
        SelectedZone = Zones.FirstOrDefault(z => z.BiasMinutes == zoneBias) ?? SelectedZone;
    }

    /// <summary>
    /// Fill the form with a past session's setup. Returns the translation key naming what could not be filled,
    /// or empty when everything was.
    /// </summary>
    /// <remarks>
    /// A zone or a mode the catalogues no longer offer cannot be filled in, and the old code left the
    /// CURRENT one standing without a word - so the form claimed to be the recorded session while one of
    /// its two decisive fields belonged to whatever was there before. Reachable when a record predates a
    /// change to either closed list. Say it instead (rule 6): the fields that DID load stay loaded, and
    /// the note names the one that did not, so the reader knows which one to set by hand.
    /// </remarks>
    internal string Load(SessionRecord record)
    {
        if (record.TargetPath.Length > 0)
        {
            SetTarget(record.TargetPath);
        }
        else
        {
            LeaveTarget();
        }

        Services.Take(record.Services);
        if (record.Joined)
        {
            StartInstead("setup.was_joined");
        }

        TakeMoment(record.MomentLocal, record.TzBiasMin);
        TargetArgs = record.TargetArgs;
        WorkingFolder = record.WorkingFolder;
        ScaleDuration = record.ScaleDuration;
        ScaleQpc = record.ScaleQpc;
        // A record edited by hand can ask for it alone, which the core refuses and the greyed box could not undo.
        ScaleWaits = record.ScaleWaits && record.ScaleDuration;
        KeepBackgroundTimers = record.KeepBackgroundTimers;
        GeckoSandboxOff = record.GeckoSandboxOff;
        Script.Load(record);
        ForceStart = record.Force;
        ReachEmbedded = record.Embedded;
        // What a window that is not elevated cannot do is not loaded as ticked: the box would claim it.
        ReachElevatedEmbedded = record.ElevatedEmbedded && _canReachElevated;

        var hasZone = Zones.Any(z => z.BiasMinutes == record.TzBiasMin);
        var mode = Modes.FirstOrDefault(m => m.Mode == record.Mode && m.Multiplier == record.Multiplier);
        SelectedMode = mode ?? SelectedMode;
        return (hasZone, mode is not null) switch
        {
            (false, false) => "history.load_zone_and_mode_missing",
            (false, true) => "history.load_zone_missing",
            (true, false) => "history.load_mode_missing",
            _ => string.Empty,
        };
    }

    /// <summary>Reflect a running session's rate in the mode list when it matches one of its entries, so the
    /// control does not drift from reality after a rate button or a custom speed. A custom rate with no
    /// matching entry leaves the list as it is.</summary>
    internal void ShowRate(long multiplier)
    {
        var match = Modes.FirstOrDefault(m => m.Rate == multiplier);
        if (match is not null && !ReferenceEquals(match, _selectedMode))
        {
            _showingRate = true;
            SelectedMode = match;
            _showingRate = false;
        }
    }

    /// <summary>
    /// 🔴 Wait for the date of a scenario chosen just before Start, rather than let Start go with the one the
    /// field held before the choice (R4-S25). It completes at once when nothing is being computed, and a date
    /// typed while it waits is an answer of its own. Read <see cref="CanStart"/> AFTER it: a scenario that
    /// gave no date refuses the start (R4-Z2).
    /// <para>
    /// False when the wait ran out, and the form then says so: going ahead would start with the date from
    /// before the request - the very fault the wait is for - and silently. The answer re-enables Start when it
    /// lands.
    /// </para>
    /// </summary>
    internal async Task<bool> WhenMomentCurrentAsync()
    {
        if (!await _moments.WhenCurrentAsync() && !_moments.IsCurrent)
        {
            SetMomentPending(true);
            return false;
        }

        return true;
    }

    /// <summary>The window is closing: stop computing a date nobody will see.</summary>
    internal void Abandon() => _moments.Abandon();

    /// <summary>A session started or ended - what the form allows follows it.</summary>
    internal void IdleChanged()
    {
        RaiseStartChanged();
        RaisePropertyChanged(nameof(StartOptionsEnabled));
        RaisePropertyChanged(nameof(ElevatedEmbeddedEnabled));
        RaisePropertyChanged(nameof(ScaleWaitsEnabled));
    }

    /// <summary>A new form or a new session: how the target was filled in is no longer worth saying.</summary>
    internal void ForgetTargetNote() => TargetNoteKey = string.Empty;

    /// <summary>
    /// Re-check which recent targets still exist, so a wiped build output is marked instead of silently
    /// offered (rule 6). Called when the dropdown opens.
    /// <para>
    /// The check runs OFF the UI thread on purpose: <see cref="File.Exists"/> on an unreachable network
    /// path blocks for as long as the share takes to fail, which on the UI thread is a frozen window. Only
    /// the flags are written back here, on the UI thread - the collection itself is never touched, so no
    /// selection is disturbed by opening the list.
    /// </para>
    /// </summary>
    public async Task RefreshRecentTargetsAsync()
    {
        var paths = RecentTargets.Select(t => t.FullPath).ToArray();
        if (paths.Length == 0)
        {
            return;
        }

        // File.Exists answers false for any failure (missing, denied, malformed) and never throws.
        var present = await Task.Run(() =>
        {
            var map = new Dictionary<string, bool>(StringComparer.OrdinalIgnoreCase);
            foreach (var path in paths)
            {
                map[path] = File.Exists(path);
            }

            return map;
        });

        foreach (var target in RecentTargets)
        {
            if (present.TryGetValue(target.FullPath, out var exists))
            {
                target.IsMissing = !exists;
            }
        }
    }

    private void OnMomentChanged()
    {
        RaiseStartChanged();
        RaiseMomentPreviewChanged();

        // 🔴 The shipped date stops explaining itself the moment it is no longer the shipped date.
        // Unconditional, unlike the scenario clearing below: a moment filled FROM a scenario is not
        // the default either, it is that scenario's.
        if (_momentIsDefault)
        {
            _momentIsDefault = false;
            RaisePropertyChanged(nameof(MomentIsDefault));
        }

        // A hand-edited moment is no longer the scenario's moment, so the selection stops claiming it
        // is (the calculator's active-preset banner clears the same way). Guarded, because filling the
        // field FROM a scenario raises this too.
        if (!_moments.FillingFromScenario)
        {
            ClearScenarioSelection();
        }
    }

    private void SetMomentPending(bool pending)
    {
        _momentPending = pending;
        RaisePropertyChanged(nameof(HasContract));
        RaiseStartChanged();
    }

    /// <summary>What the session is about changed: the target, the joined program or whether there are
    /// services.</summary>
    private void RaiseSubjectChanged()
    {
        // Options of a start go off with it: a box left ticked and greyed would claim what Start does not do.
        if (!StartsProgram)
        {
            GeckoSandboxOff = false;
            ReachElevatedEmbedded = false;
        }

        RaisePropertyChanged(nameof(StartsProgram));
        RaisePropertyChanged(nameof(StartsNoProgram));
        RaisePropertyChanged(nameof(StartOptionsEnabled));
        RaisePropertyChanged(nameof(CanLeaveTarget));
        RaisePropertyChanged(nameof(HasTargetArgs));
        RaisePropertyChanged(nameof(HasWorkingFolder));
        RaisePropertyChanged(nameof(ElevatedEmbeddedEnabled));
        RaiseStartChanged();
    }

    private void RaiseStartChanged()
    {
        RaisePropertyChanged(nameof(CanStart));
        RaisePropertyChanged(nameof(StartRefusalKey));
        RaisePropertyChanged(nameof(HasStartRefusal));
    }

    private void RaiseMomentPreviewChanged()
    {
        RaisePropertyChanged(nameof(MomentPreview));
        RaisePropertyChanged(nameof(HasMomentPreview));
        RaisePropertyChanged(nameof(HasContract));
    }

    /// <summary>
    /// 🔴 The zone is part of every question that fills the moment, so a new zone asks again (R4-Z1). A
    /// chosen scenario is a wall clock computed IN the zone, and kept as it was it named another instant in
    /// the new one: the 2038 boundary chosen in UTC and then read at UTC+01:00 is an hour short of it, under
    /// a selection that still claims the boundary. A "now, shifted" still being computed is asked again for
    /// the same reason. A date the user typed is theirs and stays as typed.
    /// </summary>
    private void AskAgainInZone()
    {
        if (_selectedScenario is { } scenario)
        {
            _ = ApplyScenarioAsync(scenario);
        }
        else if (_moments.IsRelativePending)
        {
            _ = Relative.ApplyAsync();
        }
    }

    /// <summary>Drop the scenario selection without re-computing anything - the moment no longer came from
    /// it. Writes the field directly, because the property's setter is the "apply this scenario" path.</summary>
    private void ClearScenarioSelection()
    {
        if (_selectedScenario is null)
        {
            return;
        }

        _selectedScenario = null;
        ScenarioExplains = string.Empty;
        ScenarioErrorKey = string.Empty;
        RaisePropertyChanged(nameof(SelectedScenario));
        RaisePropertyChanged(nameof(HasSelectedScenario));
        ScenarioPicker.SetChosen(false);
    }

    /// <summary>Fill the recent list from the session history: distinct target paths, newest first, capped.
    /// A record with no target path is skipped - <see cref="SessionReport.Record"/> writes an empty string when
    /// a session somehow ended without one, and an entry that cannot be run is not a shortcut.</summary>
    private void SeedRecentTargets(IEnumerable<string> pastTargets)
    {
        foreach (var path in pastTargets) // already newest first
        {
            if (RecentTargets.Count >= RecentTargetLimits.Max)
            {
                break;
            }

            if (!string.IsNullOrWhiteSpace(path) && FindRecentTarget(path) is null)
            {
                RecentTargets.Add(new RecentTarget(path));
            }
        }
    }

    /// <summary>Move the chosen target to the head of the recent list (adding it when it is new) and make
    /// it the dropdown's selection. Ordering matters: the selection is published BEFORE the list is
    /// trimmed, so the entry dropped off the tail can never be the one the control has selected.</summary>
    private void PromoteRecentTarget(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            _selectedTarget = null;
            RaisePropertyChanged(nameof(SelectedTarget));
            return;
        }

        var entry = FindRecentTarget(path);
        if (entry is null)
        {
            entry = new RecentTarget(path);
            RecentTargets.Insert(0, entry);
        }
        else
        {
            var index = RecentTargets.IndexOf(entry);
            if (index > 0)
            {
                RecentTargets.Move(index, 0);
            }
        }

        _selectedTarget = entry;
        RaisePropertyChanged(nameof(SelectedTarget));

        while (RecentTargets.Count > RecentTargetLimits.Max)
        {
            RecentTargets.RemoveAt(RecentTargets.Count - 1); // the oldest, never the selected head
        }
    }

    private RecentTarget? FindRecentTarget(string path)
        => RecentTargets.FirstOrDefault(t => RecentTarget.SamePath(t.FullPath, path));
}
