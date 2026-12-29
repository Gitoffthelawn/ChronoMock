using System.Globalization;
using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.App.Calc;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// Drives one live session and projects it onto the two-clock panel. It gates on <c>ready</c> (checks the
/// protocol version and bitness with <see cref="HandshakeGate"/>) BEFORE it lets the core launch the target,
/// then relays every <c>state</c> heartbeat into the two clocks until the session ends (docs/07 GUI-over-CLI,
/// docs/08 sections 3, 6, 7).
/// <para>
/// What the screens show around the clocks belongs to four view models of its own: the form a session starts
/// from (<see cref="Setup"/>), the audit of its clocks (<see cref="Audit"/>), what it came to
/// (<see cref="Result"/>) and the sessions before it (<see cref="History"/>). This one runs the session and
/// tells them what happened.
/// </para>
/// <para>
/// The event-to-view mapping lives in <see cref="Apply"/>, which is pure and synchronous, so it is unit
/// tested without a core process. <see cref="StartAsync"/> is entered on the UI thread and never configures
/// its awaits off it, so every <see cref="Apply"/> call lands on the UI thread and property changes are
/// raised there. The core stays the single source of truth for the clocks (untouchable rule 2) - the panel
/// only renders what the heartbeat reports and never derives time itself.
/// </para>
/// </summary>
public sealed class SessionViewModel : ObservableObject
{
    private static readonly TimeSpan ReadyTimeout = TimeSpan.FromSeconds(10);

    /// <summary>Idle watchdog window (M-10): with no core event for this long, the session is treated as
    /// hung. The core emits a <c>state</c> heartbeat every ~1 s of REAL time regardless of mode
    /// (flow/frozen/xN), so 15 s is 15 missed heartbeats - comfortably above the noise, and above the
    /// worst-case latency to the FIRST event (the core's prepare: launch + inject, itself bounded by
    /// INJECT_TIMEOUT), so a slow start never trips it.</summary>
    internal static readonly TimeSpan IdleTimeout = CoreClient.QuietLimit;

    /// <summary>The start command uses id 1 (see <see cref="SessionPlan"/>) - in-flight commands (jump,
    /// set_multiplier) take ids from here up. An error's id tells the two apart (RELEASE-001): an id at or
    /// above this answers one of OUR in-flight commands, while id 1 (or none) is the response to the start
    /// command or an unsolicited failure - a start/fatal error, never an in-flight rejection.</summary>
    private const long FirstInFlightCommandId = 10;

    private CoreSession? _session;
    private long _nextCommandId = FirstInFlightCommandId;
    // What the session has said about itself - status, verdict, audit, processes, timing (R5-D62). The status
    // is projected here, the rest by Audit and Result, and SessionReport composes the reports from it.
    private readonly SessionResult _result = new();
    private string _multiplierText = string.Empty;
    private bool _timersKeepTheirPace;
    private bool _idle = true;
    private readonly IDiagnosticsLog _diagnosticsLog;
    // How a session reaches its core: null is the core process every build ships (CoreClient), a test passes
    // a connection that answers in the order it chooses, so the whole start-to-record path runs without a
    // core process (R5-D63).
    private readonly Func<string, ICoreConnection>? _connect;
    private bool _launched;
    private bool _stopRequested;
    // The setup the session was started with, taken at Start, so history and the reports record what was
    // REQUESTED even after the form is changed (rule 4 - the record is the start). See SessionSetup for why
    // the target and the zone are in it. Null means "no session has started yet", and every reader falls
    // back to the live form for it (Requested), so a view model that never ran (a unit test, a fresh window)
    // reads exactly as it did before. Never cleared: a new session replaces it at its own Start.
    private SessionSetup? _started;
    private string _inFlightErrorKey = string.Empty;

    /// <summary>Bare view-model: history is in-memory and the diagnostics log is a no-op, so a default
    /// construction and unit tests touch no files.</summary>
    public SessionViewModel() : this(new InMemorySessionHistoryStore())
    {
    }

    public SessionViewModel(
        ISessionHistoryStore history,
        IDiagnosticsLog? diagnosticsLog = null,
        ICalcEngine? calcClient = null,
        ScenarioPicker? scenarios = null,
        bool canReachElevated = false,
        TimeSpan? momentWait = null,
        Func<string, ICoreConnection>? connect = null)
    {
        _connect = connect;
        _diagnosticsLog = diagnosticsLog ?? new NoOpDiagnosticsLog();
        Audit = new AuditViewModel(_result);
        Result = new ResultViewModel(_result);
        Audit.WarningsChanged += (_, _) => Result.EvidenceChanged();
        History = new HistoryViewModel(history);
        Setup = new SetupViewModel(
            calcClient, scenarios, canReachElevated, momentWait, () => _idle, History.Records.Select(r => r.TargetPath));

        ServiceNews = new ServiceNewsViewModel(_result);
        Consent = new ServiceConsent(() => Planner);

        // Live: choosing a mode while a session runs changes its rate (flow -> x1, frozen -> x0, xN -> N).
        Setup.ModeChosen += (_, _) => SendMultiplier(Setup.SelectedMode.Rate);
        Setup.PropertyChanged += (_, e) =>
        {
            // The started-at fact falls back to the form until a session has captured its snapshot.
            if (e.PropertyName == nameof(SetupViewModel.MomentPreview))
            {
                RaisePropertyChanged(nameof(StartedAtPreview));
            }
        };

        // The panel's actions, lifted off this view model so it holds state and they hold behaviour (GUI
        // rule 15). Built last, once every part exists for the commands to reach. The window that hosts the
        // phases attaches a shell to these later (SessionCommands.AttachShell) - this view model never sees it
        // (rule 16).
        Commands = new SessionCommands(this);
    }

    /// <summary>Who is asked what a command line would start. Made when it is asked, so a view model built in a
    /// test looks for no engine.</summary>
    internal IRunPlanner Planner { get => field ?? AppPaths.RunPlanner; init; }

    /// <summary>Where the lists of this computer's services and running programs come from.</summary>
    internal IMachineCatalogue Machine { get => field ?? AppPaths.Machine; init; }

    /// <summary>The form a session starts from.</summary>
    public SetupViewModel Setup { get; }

    /// <summary>What the application read its time from.</summary>
    public AuditViewModel Audit { get; }

    /// <summary>What the session came to.</summary>
    public ResultViewModel Result { get; }

    /// <summary>What happens to the Windows services of the session.</summary>
    public ServiceNewsViewModel ServiceNews { get; }

    /// <summary>The question before services are restarted.</summary>
    internal ServiceConsent Consent { get; }

    /// <summary>The sessions before this one.</summary>
    public HistoryViewModel History { get; }

    /// <summary>The panel's actions as bindable commands, so the phase views bind <c>Command</c> and carry
    /// no Click handler of their own (GUI rules 11 and 15).</summary>
    public SessionCommands Commands { get; }

    public ClockView Fake { get; } = new("clock.fake");

    public ClockView Real { get; } = new("clock.real");

    /// <summary>
    /// The moment to jump the running clock to - a SEPARATE field from the start moment on the form.
    /// </summary>
    /// <remarks>
    /// 🔴 SEPARATE ON PURPOSE, and the re-analysis that split it named three faults in sharing the start
    /// field. An in-flight jump would rewrite where the session started, and <c>ResetSession</c> keeps the
    /// form filled, so "New session" would carry the jump target into the next run's Starts-at. The start
    /// field pre-fills with the start moment while the clock has moved on, so a jump without an edit would
    /// send the clock backwards to the start. And the start field's setter drives the setup form
    /// (CanStart, the default-moment note, the scenario selection), none of which a jump has any business
    /// touching. This field starts empty and drives nothing but its own Jump button.
    /// </remarks>
    public MomentField JumpMoment { get; } = new();

    /// <summary>Translation key for the current status label (the view renders it in the user's language).</summary>
    public string StatusKey { get => _result.StatusKey; private set => Set(ref _result.StatusKey, value); }

    public SessionStatusKind StatusKind
    {
        get => _result.StatusKind;
        private set
        {
            if (Set(ref _result.StatusKind, value))
            {
                RaisePropertyChanged(nameof(IsRunning));
                RaisePropertyChanged(nameof(CanCopySummary));
                RaisePropertyChanged(nameof(CanEditTime));
                RaisePropertyChanged(nameof(ShowsSessionControls));
                RaisePropertyChanged(nameof(ShowsInFlightError));
                Audit.JudgementChanged();
                Result.JudgementChanged();
                RaisePropertyChanged(nameof(ShowsSetupPhase));
                RaisePropertyChanged(nameof(ShowsSessionPhase));
                RaisePropertyChanged(nameof(ShowsResultPhase));
            }
        }
    }

    /// <summary>True while the session is live - the in-flight controls bind their visibility to this.</summary>
    public bool IsRunning => _result.StatusKind == SessionStatusKind.Running;

    /// <summary>
    /// The session phase's controls are still worth showing: the session is live, or on its way in or out.
    /// </summary>
    /// <remarks>
    /// 🔴 NOT <see cref="IsRunning"/>. An ended session kept the whole control card on screen, disabled, with a
    /// Stop that could stop nothing - nine buttons offered to a reader who could press none of them. They go
    /// once the session is over. Stopping is not over: the reader has just pressed Stop, and the card stays,
    /// disabled, until the core confirms, rather than vanishing under the pointer.
    /// </remarks>
    public bool ShowsSessionControls => !SessionResult.IsTerminal(_result.StatusKind);

    /// <summary>
    /// Which of the three phases the window shows. Exactly one is true for any status, and the three are
    /// defined against each other so a status added later still lands somewhere rather than showing nothing.
    /// </summary>
    /// <remarks>
    /// 🔴 THE PHASE IS THE STATUS, NOT <see cref="IsIdle"/>. A finished session sets <see cref="IsIdle"/>
    /// true again - the setup form unlocks so the tester can edit and re-run - so a selector reading IsIdle
    /// would throw the reader back to the setup screen the instant a session ended, losing the verdict the
    /// session was run to produce. The status stays terminal until a new session starts, which is what the
    /// result phase is keyed to.
    /// </remarks>
    public bool ShowsSetupPhase => _result.StatusKind == SessionStatusKind.Idle;

    /// <summary>See <see cref="ShowsSetupPhase"/> - the result phase owns every terminal status.</summary>
    public bool ShowsResultPhase => SessionResult.IsTerminal(_result.StatusKind);

    /// <summary>See <see cref="ShowsSetupPhase"/> - a session on its way in, live, or shutting down.</summary>
    public bool ShowsSessionPhase => !ShowsSetupPhase && !ShowsResultPhase;

    /// <summary>True once a session has started (running or finished) - there is then something to copy.
    /// The Copy summary button binds its visibility to this (chrono-mock 7.2, 8.8).</summary>
    public bool CanCopySummary => _result.StatusKind is not (SessionStatusKind.Idle or SessionStatusKind.Connecting);

    /// <summary>The current rate as data, e.g. "x60" - empty until the first heartbeat.</summary>
    public string MultiplierText { get => _multiplierText; private set => Set(ref _multiplierText, value); }

    /// <summary>
    /// The timers inside the application do not follow the speed of this session, which the session phase says
    /// next to the buttons that change it: the option for it is chosen before the start.
    /// </summary>
    public bool TimersKeepTheirPace { get => _timersKeepTheirPace; internal set => Set(ref _timersKeepTheirPace, value); }

    /// <summary>Translation key for a per-command in-flight error (e.g. an invalid jump moment), empty when
    /// none. Unlike a fatal error it does NOT end the session - the core rejected one command and kept
    /// running, so the panel surfaces it and stays live (rule 6).</summary>
    public string InFlightErrorKey
    {
        get => _inFlightErrorKey;
        private set
        {
            if (Set(ref _inFlightErrorKey, value))
            {
                RaisePropertyChanged(nameof(HasInFlightError));
                RaisePropertyChanged(nameof(ShowsInFlightError));
            }
        }
    }

    /// <summary>True when a per-command in-flight error is being shown.</summary>
    public bool HasInFlightError => _inFlightErrorKey.Length > 0;

    /// <summary>The in-flight error, for as long as the session it is about can still act on it.</summary>
    /// <remarks>A refused command from a session that has since ended explains nothing on the session phase,
    /// where it would sit under "Session ended" saying the clock did not move.</remarks>
    public bool ShowsInFlightError => HasInFlightError && !SessionResult.IsTerminal(_result.StatusKind);

    /// <summary>True when no session is running - the setup inputs bind their enabled state to this, so the
    /// user can still fix an invalid moment (which disables Start but not the fields).</summary>
    public bool IsIdle
    {
        get => _idle;
        private set
        {
            if (Set(ref _idle, value))
            {
                RaisePropertyChanged(nameof(CanEditTime));
                Setup.IdleChanged();
            }
        }
    }

    /// <summary>Whether the time inputs (moment and mode) may be edited. When idle they set the START
    /// config - while a session runs they act live (moment -> jump, mode -> set_multiplier). Locked only
    /// during the brief connecting/ending transitions. Target, zone and scale-duration stay start-only
    /// (zone cannot re-render in flight, scale-duration has no in-flight command).</summary>
    public bool CanEditTime => _idle || IsRunning;

    /// <summary>True once the session has ended AND been closed down, so a finished result can be returned to
    /// a fresh setup form (New session). Only the terminal states qualify - a live or a still-closing session
    /// is not a result to leave yet. Tracks the same set as <see cref="ShowsSessionControls"/>, from the other
    /// side.
    /// <para>
    /// The status turns terminal as the event stream ends, and the start task then still records the session,
    /// disposes the core and captures its diagnostics before it goes idle - up to about two seconds when the
    /// core has to be stopped. A new form begun in between was then written over by that tail (R4-S27), so
    /// the button waits for idle as well.
    /// </para></summary>
    public bool CanBeginNewSession => SessionResult.IsTerminal(_result.StatusKind) && _idle;

    /// <summary>
    /// Return a finished session to a fresh setup form: clear the result and the audit
    /// and go back to idle, KEEPING the target, the moment and the history, so the tester can run again at
    /// once. It never starts a session (rule 7) - it lands on the filled setup form and waits for Start.
    /// A no-op unless the session has ended, so a stray call while one is live cannot wipe a live result.
    /// </summary>
    public void BeginNewSession()
    {
        if (!CanBeginNewSession)
        {
            return;
        }

        // Asked before the reset clears it. The core reports what it covers once it is in the program.
        var wasInTheProgram = Audit.CoverageKnown;
        ResetSession();
        // The mode the session STARTED with, not the speed it was left at (R5-D51). The live speed buttons
        // move the Mode list while the session runs (SetupViewModel.ShowRate), so the new form came up at x60
        // after a session started in flow. The list is on the setup screen only, so nobody changed it by
        // hand in between, and the callers that fill the form from history or the calculator do it after
        // this. Not in ResetSession, which also runs at Start, where the list is the user's choice.
        if (_started is { } started)
        {
            Setup.SelectedMode = started.Mode;
            if (Setup.IsJoining && wasInTheProgram)
            {
                // What the session left in the program cannot be used by a second one. One that never got in
                // left nothing, and joining can be tried again.
                Setup.StartInstead("setup.joined_before");
            }
        }

        IsIdle = true;
        SetStatus("status.idle", SessionStatusKind.Idle);
    }

    /// <summary>The moment the session STARTED at, formatted like the form's preview, from the start
    /// snapshot rather than the form - the form is unlocked once the session is over.</summary>
    public string StartedAtPreview => ClockView.FormatMoment(Requested.Moment, Requested.Zone.Label);

    /// <summary>
    /// Where the fake clock stopped, formatted like <see cref="StartedAtPreview"/>.
    /// </summary>
    /// <remarks>
    /// 🔴 THE END TIMING FROM <c>ended</c>, NOT THE LAST HEARTBEAT. The heartbeat is up to a second old when
    /// the session ends, which at ×1440 is up to a day of fake time - the summary already prefers the
    /// authoritative end wall for the same reason, and a screen that named a different moment from the
    /// summary copied off it would be two answers to one question. The heartbeat is the fallback for a
    /// session that ended without one (a vanished target).
    /// </remarks>
    public string FakeEndPreview
        => ClockView.FormatMoment(_result.FakeEndWall.Length > 0 ? _result.FakeEndWall : Fake.Wall, Fake.Zone);

    /// <summary>
    /// Take a moment built elsewhere (the calculator's "Use this date"), with its zone (rule 2 - a moment
    /// never travels without one). On the setup form it becomes the start moment and the zone, and a zone
    /// the closed catalogue does not offer leaves the current one standing, which the calculator already
    /// refuses to send. While a session runs it becomes the Jump to target instead, in the session's zone.
    /// Nothing starts and nothing jumps (rule 7).
    /// </summary>
    /// <remarks>
    /// 🔴 It leaves a finished result first, the way <see cref="LoadFromHistory"/> does. Idle is true once a
    /// session has ended, so the moment used to land on the setup form while the result screen stayed on
    /// top of it: the press switched to this module and showed the same verdict as before, with the new
    /// date invisible behind it.
    /// </remarks>
    /// <returns>True when a field took the moment, false when nothing did - a session on its way in or
    /// out, or a running one handed a text the jump field could not re-express. The caller switches to
    /// this module only on true, so a press that adopted nothing does not land on a form that shows
    /// nothing of it.</returns>
    public bool AdoptMoment(string momentLocal, int zoneBias)
    {
        if (IsRunning)
        {
            // A live run's START is not up for editing, but its clock is: the date goes to the Jump to
            // field, re-expressed in the session's zone (which cannot change in flight), and waits for
            // the Jump button - the press fills a field, it never jumps by itself (rule 7). It used to
            // switch to this module and leave the field empty, which read as the press doing nothing.
            return JumpMoment.LoadInZone(momentLocal, zoneBias, Setup.SelectedZone.BiasMinutes);
        }

        if (!_idle)
        {
            return false;
        }

        BeginNewSession();
        Setup.TakeMoment(momentLocal, zoneBias);
        return true;
    }

    /// <summary>Repeat a past session by filling the setup form with its parameters. It never starts a
    /// session (untouchable rule 7, docs/04 section 6) and is ignored while one is running.</summary>
    public void LoadFromHistory(SessionRecord record)
    {
        ArgumentNullException.ThrowIfNull(record);

        // Ignore while a session is active - filling would clobber a live run's setup. Checked on both the
        // lifecycle flag (set by Start, covers Connecting) and the running status (set by state events), so
        // it holds however the state was reached. The History panel sits outside the disabled setup block.
        if (!_idle || IsRunning)
        {
            return;
        }

        // 🔴 Leave the result FIRST. The history well lives on the result screen, so this used to fill the
        // setup form behind that screen: every field changed and nothing on the display did, which read as
        // a button that does nothing. A no-op on a fresh form, and it keeps the history (rule 7 - nothing
        // starts, the filled form waits for Start).
        BeginNewSession();

        History.NoteKey = Setup.Load(record);
    }

    /// <summary>
    /// Change the multiplier in flight (0 freezes, N resumes at N times). The core re-anchors from the
    /// current clock so the fake time is continuous across the change (ADR-5). No-op unless a session is
    /// running - the controls are only shown then, but the guard keeps a stray call safe.
    /// </summary>
    public void SendMultiplier(long multiplier)
    {
        var session = _session;
        if (session is null || !IsRunning)
        {
            return;
        }

        InFlightErrorKey = string.Empty;
        session.SendInFlight(new SetMultiplierCommand { Id = _nextCommandId++, Multiplier = multiplier });
    }

    /// <summary>
    /// Largest speed the custom-speed box accepts. Mirrors the core's own bound (chrono_core's
    /// MULTIPLIER_MAX), so the box refuses locally with a readable message instead of sending a value
    /// the core will reject over the wire. The core still validates - this is a courtesy, not the gate,
    /// and the two must be changed together (R2-K2).
    /// </summary>
    internal const long MaxSpeed = 1_000_000;

    /// <summary>
    /// Parse a custom speed ("500" or "x500") and apply it in flight. A malformed or negative value
    /// surfaces an in-flight error rather than doing nothing silently (rule 6). Parsing is culture-invariant
    /// (a Polish box and a US one read "500" the same). No-op unless a session is running.
    /// </summary>
    public void SetCustomSpeed(string? raw)
    {
        if (!IsRunning)
        {
            return;
        }

        InFlightErrorKey = string.Empty; // a fresh attempt clears any prior in-flight error
        var trimmed = raw?.Trim().TrimStart('x', 'X', '×');
        if (long.TryParse(trimmed, NumberStyles.Integer, CultureInfo.InvariantCulture, out var multiplier)
            && multiplier >= 0
            && multiplier <= MaxSpeed)
        {
            SendMultiplier(multiplier);
        }
        else
        {
            InFlightErrorKey = "speed.invalid";
        }
    }

    /// <summary>
    /// Jump the fake clock by a relative delta (e.g. "+1d", "-2h" - units s/m/h/d/w). The core adds it to
    /// the current fake time and re-anchors - a backward jump never rewinds the duration axis (rule 3). The
    /// core validates the delta and reports a bad one as an error. No-op unless a session is running.
    /// </summary>
    public void SendJump(string delta)
    {
        var session = _session;
        if (session is null || !IsRunning)
        {
            return;
        }

        InFlightErrorKey = string.Empty; // a fresh attempt clears any prior in-flight error
        session.SendInFlight(new JumpCommand
        {
            Id = _nextCommandId++,
            To = new MomentSpec { Kind = "relative", Delta = delta },
        });
    }

    /// <summary>
    /// Jump the fake clock to an ABSOLUTE moment (entered in the session zone, rule 2) while running - the
    /// in-flight counterpart of the start moment. The core re-anchors the wall and validates the moment,
    /// reporting a bad one (DST gap, non-leap Feb 29, out of range) as a per-command error that does NOT
    /// end the session (see <see cref="Apply"/>). No-op unless a session is running.
    /// </summary>
    public void SendJumpAbsolute(string momentLocal, int zoneBiasMinutes)
    {
        var session = _session;
        if (session is null || !IsRunning)
        {
            return;
        }

        InFlightErrorKey = string.Empty;
        session.SendInFlight(new JumpCommand
        {
            Id = _nextCommandId++,
            To = new MomentSpec { Kind = "absolute", Local = momentLocal, TzBiasMin = zoneBiasMinutes },
        });
    }

    /// <summary>Jump the wall to the moment typed in the session's jump field, in the session zone (rule 2).
    /// No-op if that moment is malformed (the Jump button is disabled then) or no session is running.</summary>
    public void JumpToEnteredMoment()
    {
        if (JumpMoment.IsValid)
        {
            SendJumpAbsolute(JumpMoment.Canonical, Setup.SelectedZone.BiasMinutes);
        }
    }

    /// <summary>
    /// Fold <c>ended</c> into the view state. Guarded on the terminal state like <c>state</c> (M-9): a late
    /// <c>ended</c> after a terminal outcome must not overwrite the honest outcome in the summary and history.
    /// The one exception is the exit code after <c>vanished</c>: the core sends there how the target ended, a
    /// crash among them (docs/08), and the status stays "did not take effect".
    /// </summary>
    private void ApplyEnded(EndedEvent e)
    {
        if (StatusKind == SessionStatusKind.DidNotTakeEffect)
        {
            Result.FoldExit(e);
            return;
        }

        if (SessionResult.IsTerminal(StatusKind))
        {
            return;
        }

        _result.EndedSeen = true;
        if (e.FakeEndWall is not null)
        {
            // The core's authoritative end timing (docs/08 section 6) - prefer it over the last heartbeat.
            _result.FakeEndWall = e.FakeEndWall;
            _result.ElapsedRealMs = e.ElapsedRealMs;
            _result.ElapsedFakeMs = e.ElapsedFakeMs;
            PublishElapsed();
        }

        Result.Fold(e);
        SetStatus("status.ended", SessionStatusKind.Ended);
    }

    /// <summary>
    /// Fold one event into the view state. Pure and synchronous (no I/O, no threading) so the mapping is
    /// unit-testable - the live loop marshals each call onto the UI thread. A late <c>state</c> after a
    /// terminal outcome is ignored, so a finished session is never resurrected as "running".
    /// </summary>
    public void Apply(ChronoEvent evt)
    {
        NoteForReport(evt);
        switch (evt)
        {
            case StateEvent s when CanReturnToRunning(StatusKind):
                ServiceNews.Settle();
                Fake.Wall = s.Fake.Wall;
                Fake.Zone = ZoneLabel.FromBiasMinutes(s.Fake.ZoneBiasMin);
                Real.Wall = s.Real.Wall;
                Real.Zone = ZoneLabel.FromBiasMinutes(s.Real.ZoneBiasMin);
                // 🔴 The same multiplication sign the rate BUTTONS wear. This read "x60" beside a control
                // labelled "×60" - one rate written two ways on one screen, and the session phase puts
                // them within a hundred pixels of each other. The number is the core's, the notation is
                // ours, and there is only one of it.
                MultiplierText = $"×{s.Multiplier}";
                Setup.ShowRate(s.Multiplier);
                _result.ElapsedRealMs = s.ElapsedRealMs;
                _result.ElapsedFakeMs = s.ElapsedFakeMs;
                PublishElapsed();
                SetStatus("status.running", SessionStatusKind.Running);
                break;
            case VanishedEvent vd:
                Result.Fold(vd);
                SetStatus("status.did_not_take_effect", SessionStatusKind.DidNotTakeEffect);
                break;
            case EndedEvent e:
                ApplyEnded(e);
                break;
            case ErrorEvent err when StatusKind == SessionStatusKind.Running && IsInFlightError(err):
                // A per-command error (e.g. an invalid in-flight jump moment): the core rejects the one
                // command WE sent - its id echoes our command's - and keeps running, so surface it and STAY
                // live, never end the session (rule 6).
                InFlightErrorKey = InFlightKey(err.Key);
                break;
            case ErrorEvent err when !SessionResult.IsTerminal(StatusKind):
                // A start-time or fatal error (bad start moment, hook DLL missing, launch/inject/attach
                // failed). The session never became live: the status was set to "running" optimistically
                // right after `start`, but this error answers the START command (id 1) or is unsolicited (no
                // id) - NOT an in-flight rejection (RELEASE-001). Land on a failure status carrying the
                // core's specific translated reason as the headline, so a failed start never reads as
                // "Session ended". The core then emits `ended` (clean is true even here), but the terminal
                // status ignores it (the guard above), so the honest failure stands.
                SetStatus(err.Key, SessionStatusKind.Error);
                break;
            case VerdictEvent v:
                // The per-process verdict, at start. It gates refuse_start and is the first indicator shown.
                Result.Fold(v);
                Audit.JudgementChanged();
                if (v.RefuseStart)
                {
                    // The core stopped the target rather than hand back a session whose evidence would be
                    // about the real clock. Say so as a terminal state - the verdict and its reason are
                    // already shown beside it, and IsReliable is false, so nothing here reads as a
                    // successful run (untouchable rule 4).
                    SetStatus("status.refused", SessionStatusKind.Refused);
                }

                break;
            case SessionVerdictEvent sv:
                // The family aggregate, at end - it overrides the per-process verdict on the indicator.
                Audit.Fold(sv);
                Result.Fold(sv);
                Audit.JudgementChanged();
                break;
            case CoverageEvent c:
                Audit.Fold(c);
                break;
            case ServiceEvent news:
                ServiceNews.Fold(news);
                break;
            default:
                // ready and ack do not change the panel.
                break;
        }
    }

    /// <summary>
    /// What an event adds to the report beyond the panel's projection (<see cref="SessionResult.Absorb"/>,
    /// R5-D71), and the two things of it the panel shows: the sleep warning, on the list the moment the core
    /// notices rather than with the verdict at the end, and the slept time on the result.
    /// </summary>
    private void NoteForReport(ChronoEvent evt)
    {
        var sleptBefore = _result.HostSleptMs;
        if (_result.Absorb(evt))
        {
            Audit.WarnOfSleep();
        }

        if (_result.HostSleptMs != sleptBefore)
        {
            Result.HostSleptChanged();
        }
    }

    /// <summary>
    /// Spawn the core, gate on <c>ready</c>, launch the demo target, and relay its state until the core
    /// closes the stream. Safe to call from a UI click handler - it never throws for the expected failures,
    /// it turns them into an honest status instead.
    /// </summary>
    public async Task StartAsync()
    {
        // 🔴 A press straight after choosing a scenario waits for its date (R4-S25), and a wait that runs out
        // refuses, which the form says. CanStart is read AFTER the wait: a scenario that gave no date refuses
        // the start, it does not start the session with the old date (R4-Z2).
        if (!await Setup.WhenMomentCurrentAsync())
        {
            return;
        }

        // A window closing while this waited starts nothing (R4/13): it would launch the application after
        // the window that was to show it had gone.
        if (!Setup.CanStart || _closing)
        {
            return;
        }

        AgreedRestart? agreed = null;
        SessionSetup asked;
        do
        {
            asked = Setup.Current;
            if (asked.Services.Count == 0)
            {
                agreed = null;
                break;
            }

            agreed = await Consent.AskAsync(asked);

            // Read again: working the restart out takes a moment, in which the form can change or the window close.
            if (agreed is null || !Setup.CanStart || _closing)
            {
                return;
            }
        }
        while (Setup.Current != asked); // the yes was for the form as it was, so the form as it is asks for its own

        _run = RunSessionAsync(agreed);
        await _run;
    }

    /// <summary>The session itself, from the moment Start is committed until the window is usable again -
    /// its task is what a closing window waits for (<see cref="FinishForCloseAsync"/>).</summary>
    private Task? _run;

    /// <summary>Set once the window has begun to close. Checked before each step that would take the session
    /// further, because a launch after that point would be an application nobody asked for any more.</summary>
    private bool _closing;

    /// <summary>Whether the window has begun to close.</summary>
    internal bool IsClosing => _closing;

    /// <summary>Whether the session is over and left nothing its window would have to say: the application ended
    /// by itself and did not crash, the clock covered what it read, nothing went wrong on the way, nothing was
    /// left behind and the session is in the history. A window nobody opened may close itself only then
    /// (rule 6).</summary>
    internal bool EndedWithNothingToSay =>
        StatusKind == SessionStatusKind.Ended && Result.Kind == VerdictKind.Works
        && !_result.HasSomethingToReport && !Result.HasResidue && !History.HasError;

    private async Task RunSessionAsync(AgreedRestart? agreed)
    {
        IsIdle = false;
        _launched = false;
        _stopRequested = false;
        ResetSession();
        SetStatus("status.connecting", SessionStatusKind.Connecting);

        CoreSession? session = null;
        try
        {
            // Snapshot the start setup NOW, so history, the summary and the diagnostics block always report
            // what was REQUESTED (rule 4) - neither a later in-flight change nor an edit made after the
            // session ended, while the form is unlocked and the summary is still copyable.
            var setup = Setup.Current with { Agreed = agreed };
            _started = setup;
            RaisePropertyChanged(nameof(StartedAtPreview));

            // Build the plan by reading the target's PE header. Classify a TARGET problem here (RELEASE-007)
            // so it is not reported as a broken core install: a non-PE file yields InvalidOperationException
            // ("cannot determine the bitness"), while a missing or unreadable file propagates from PeReader
            // as an IO/access error (it does not swallow those - only a malformed PE becomes Unknown).
            //
            // Built OFF the UI thread (R4-N48): it reads the target's header twice and asks three times whether
            // a file beside it exists, and on a share that has gone each of those blocks for as long as the
            // share takes to fail - measured 21 s for one. Its inputs are the setup taken above, on this thread,
            // and a record nothing can change under the pool thread that reads it.
            SessionPlan plan;
            try
            {
                plan = await Task.Run(setup.Plan).ConfigureAwait(true);
            }
            catch (InvalidOperationException ex)
            {
                Result.NoteFault(ex);
                SetStatus("status.target_unsupported", SessionStatusKind.Error);
                return;
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                Result.NoteFault(ex);
                SetStatus("status.target_unreadable", SessionStatusKind.Error);
                return;
            }

            Audit.IsCdp = plan.IsCdp;
            TimersKeepTheirPace = plan.TimersKeepTheirPace;
            _result.CorePath = plan.CorePath;

            // The handshake and its two refusals (no ready, or a gate that says no) come back as ONE
            // translation key, because that is all the difference amounts to here - both refuse before the
            // target is ever launched (docs/08 section 3, zasady/13 section 11). The session comes back
            // either way so the finally below still disposes the core and still captures its stderr.
            var open = await CoreSession.OpenAsync(plan, ReadyTimeout, _connect);
            session = open.Session;
            _session = session;
            _result.HeardFrom(session);
            if (open.RefusalKey is not null)
            {
                SetStatus(open.RefusalKey, SessionStatusKind.Error);
                return;
            }

            // 🔴 The last point before the application starts, and the one a window closed while the plan was
            // built or the core was shaking hands reaches (R4/13): without this the core would launch the
            // target after the window was gone. One check here rather than one per await, because this is
            // the step that matters - the finally below lets the core go, and nothing ran, so nothing is
            // recorded.
            if (_closing)
            {
                return;
            }

            session.Send(plan.Start);
            _launched = true; // the target is now running - this session will be recorded in history on exit
            SetStatus("status.running", SessionStatusKind.Running);

            OnStreamEnded(await CoreSession.PumpAsync(session.Events, Apply, IdleTimeout), _stopRequested);
        }
        catch (Exception ex) when (ex is FileNotFoundException or InvalidOperationException
                                       or UnauthorizedAccessException
                                       or System.ComponentModel.Win32Exception)
        {
            // The core itself could not be started: its executable is missing or would not spawn (a broken
            // or incomplete install). Target-file problems were already classified above and returned, so
            // reaching here means the core, not the target (RELEASE-007).
            Result.NoteFault(ex);
            SetStatus("status.core_missing", SessionStatusKind.Error);
        }
        catch (IOException ex)
        {
            // The protocol pipe broke mid-session.
            Result.NoteFault(ex);
            SetStatus("status.error", SessionStatusKind.Error);
        }
        catch (Exception ex)
        {
            // Anything else - most likely a malformed core event dereferenced in Apply (M-11). Surface it
            // as an honest error rather than let it escape `async void OnStartClick` and crash the UI thread.
            Result.NoteFault(ex);
            SetStatus("status.error", SessionStatusKind.Error);
        }
        finally
        {
            // Nested, so nothing that fails on the way out can skip what makes the window usable again: an
            // exception out of recording the session used to leave the core undisposed and the window never
            // idle, with Start disabled for good and a hung core still running (R4-S27).
            try
            {
                if (_launched)
                {
                    // A session actually ran (the target launched) - record it with its final verdict.
                    await RecordSessionAsync();
                }
            }
            finally
            {
                try
                {
                    await CloseSessionAsync(session);
                }
                finally
                {
                    ServiceNews.Settle();
                    IsIdle = true;
                }
            }
        }
    }

    /// <summary>Dispose the core and capture its diagnostics, the part of the way out of a session that has to
    /// happen whatever else failed.</summary>
    private async Task CloseSessionAsync(CoreSession? session)
    {
        if (session is null)
        {
            // No core ran - it would not start, or the application could not be read - so there is nothing of
            // its own to drain. That is precisely the session someone asks for help with, and it used to leave
            // no block at all (R5/6b, D2): the block still says which core was asked for and what failed.
            CaptureDiagnostics([]);
            return;
        }

        // Dispose blocks briefly (it waits for the core to exit) and keeps that wait off the UI
        // thread itself - see CoreSession.DisposeAsync.
        await session.DisposeAsync();

        // Now that dispose has drained the core's stderr, capture diagnostics for support if the
        // session was anything but a clean success (RELEASE-012). A clean works session captures
        // nothing. (On a Stop the core was already disposed off-thread, so this is best-effort -
        // but a stopped healthy session has no error stderr to lose.)
        CaptureDiagnostics(session.Diagnostics, session.DiagnosticsDropped, session.CoreExitCode);

        if (ReferenceEquals(_session, session))
        {
            _session = null;
        }
    }

    /// <summary>
    /// Decide the final status once the event stream has ended, by WHY it ended (M-10). Its own method, with
    /// the Stop passed in rather than read, so the endings a live core produces can be reached without one -
    /// the result phase is drawn from them, and a Stop the core did or did not close is tested (R4-W3).
    /// </summary>
    internal void OnStreamEnded(bool watchdogFired, bool stopRequested)
    {
        if (stopRequested)
        {
            // The user pressed Stop. Show that plainly even if the core managed a clean `ended` first -
            // the verdict and coverage already captured still stand and are shown separately.
            SetStatus("status.stopped", SessionStatusKind.Stopped);
        }
        else if (!SessionResult.IsTerminal(StatusKind))
        {
            // No terminal event arrived. Either the idle watchdog fired (the core stopped heartbeating)
            // or the core just closed its stdout on its own (docs/08 section 7). Either way the finally
            // stops the core, the hook self-detaches, and the target returns to real time - do not hang.
            SetStatus(
                watchdogFired ? "status.core_unresponsive" : "status.core_stopped",
                watchdogFired ? SessionStatusKind.CoreUnresponsive : SessionStatusKind.CoreStopped);
        }
    }

    /// <summary>
    /// Stop a running session on the user's request (M-10). Disposes the core client OFF the UI thread (it
    /// blocks up to ~2 s waiting for the core to end, then kills it): a healthy core ends cleanly and emits
    /// its final verdict, a hung one is killed. In both cases the hook self-detaches when the core dies, so
    /// the target returns to real time - we never kill the application under test. The read loop then
    /// completes and <see cref="StartAsync"/> records the session and sets the Stopped status. No-op unless a
    /// session is running - the Stop control is only shown then, but the guard keeps a stray call safe.
    /// </summary>
    public void RequestStop()
    {
        var session = _session;
        if (session is null || !IsRunning)
        {
            return;
        }

        _stopRequested = true;
        // Drop out of Running immediately. Shutdown is asynchronous and takes up to the core's grace
        // period, and until now IsRunning stayed true throughout - so a click on Jump or a speed button
        // in that window reached a stream that was already closing and threw where nothing caught it.
        SetStatus("status.stopping", SessionStatusKind.Stopping);
        _ = session.DisposeAsync().AsTask();
    }

    /// <summary>
    /// The window is closing: end the session the way Stop does and wait for it to be over - recorded in the
    /// history, its diagnostics captured, the core let go - but never longer than <paramref name="limit"/>,
    /// because a window must always close. True when there was nothing to wait for or it ended in time.
    /// <para>
    /// 🔴 This replaced a dispose the window BLOCKED on, three seconds on the UI thread (R4-S24). The end of a
    /// session runs on that very thread, so the wait always ran out, and the application then exited before
    /// the session was recorded: measured, every close during a session took 3.05 s and recorded nothing.
    /// Nothing blocks here, so the end runs while the window waits - showing "Stopping" as a Stop does.
    /// </para>
    /// <para>
    /// A session still connecting is not stopped, it is not started: <see cref="RunSessionAsync"/> checks
    /// <see cref="_closing"/> before it launches anything. A Start still waiting for its date never commits
    /// at all, so it has no run to wait for.
    /// </para>
    /// </summary>
    public async Task<bool> FinishForCloseAsync(TimeSpan limit)
    {
        _closing = true;
        Setup.Abandon();
        var run = _run;
        if (run is null || run.IsCompleted)
        {
            return true;
        }

        RequestStop(); // a no-op unless the session is running - one still connecting stops itself above
        // A race with Task.Delay rather than WaitAsync, which would end a slow close with an exception instead
        // of the answer the caller asks for. The delay outliving a run that won lives only until the process
        // exits, which is what a closing window does next.
        return await Task.WhenAny(run, Task.Delay(limit)).ConfigureAwait(true) == run;
    }

    private void ResetSession()
    {
        Fake.Wall = "-";
        Fake.Zone = string.Empty;
        Real.Wall = "-";
        Real.Zone = string.Empty;
        MultiplierText = string.Empty;
        // Cleared, not zeroed on screen: "0:00:00" beside a clock is a measurement, and a session that
        // has not reported yet has not measured anything. The tile drops the line instead.
        Fake.Elapsed = string.Empty;
        Real.Elapsed = string.Empty;
        // Of the session before. One that is refused has no plan to set it from, and must not go on saying it.
        TimersKeepTheirPace = false;

        Audit.Clear();
        Result.Clear();
        ServiceNews.Clear();
        InFlightErrorKey = string.Empty;
        History.ForgetNotes();
        Setup.ForgetTargetNote();
        // The jump target belongs to the session it was typed in (R5-P11). It is read in the zone of the
        // session it is sent to, so a moment left from the last run would jump the next one somewhere nobody
        // asked for. Cleared to the untouched state - an empty field typed out says "the date is empty", and a
        // new session's field must not open on an error. The field is on the session screen only, so at Start
        // nothing typed for this session is lost.
        JumpMoment.Clear();
    }

    /// <summary>The setup the session STARTED with, falling back to the live form when no session has
    /// started (a fresh window, a unit test). Every report reads this rather than the form, so none of them
    /// can name a target, a zone or a moment chosen after the run.</summary>
    private SessionSetup Requested => _started ?? Setup.Current;

    /// <summary>
    /// Compose the paste-into-ticket session summary (chrono-mock 7.2, 8.8) in the interface language. It
    /// mirrors the CLI evidence export (crates/cli render_evidence): a session that is anything other than a
    /// clean "works" ALWAYS leads with an unreliable-evidence banner - evidence that hides doubt is worse
    /// than none. Pure over the view state, so it is unit tested with a fake translator - the caller supplies
    /// the key resolver (rule 15), never Application.Current directly, so this stays testable without WPF.
    /// </summary>
    public string BuildSummary(Func<string, string> translate)
    {
        ArgumentNullException.ThrowIfNull(translate);
        return SessionReport.Summary(_result, Requested, Fake.Wall, translate);
    }

    /// <summary>
    /// Capture the core's diagnostics for support when a session ended in anything but a clean success
    /// (RELEASE-012): compose the block, expose it for the Copy-diagnostics button, and write it to a log
    /// file beside the exe. A clean works session leaves nothing, so the happy path stays quiet. Called from
    /// the StartAsync finally AFTER the client is disposed, so the core's stderr has been fully drained.
    /// Internal so a unit test can drive it with a fake line list and a fake log (no core process).
    /// </summary>
    internal void CaptureDiagnostics(IEnumerable<string> lines, int dropped = 0, int? coreExit = null)
    {
        if (_result.IsReliable)
        {
            return; // a clean works session needs no diagnostics - keep the button and the log out of it
        }

        var block = BuildDiagnosticsBlock(lines, dropped, coreExit);
        // Best-effort file: a read-only medium returns null, and the in-memory copy behind the button stands.
        Result.ShowDiagnostics(block, _diagnosticsLog.Save(block));
    }

    /// <summary>Compose the diagnostics block: a header naming the status, target, and requested moment, then
    /// the core's stderr and parse-error lines verbatim. English and stable, like the core's own stderr and
    /// the CLI report - it is a technical artifact for a bug report, not interface text (rule 15 governs the
    /// UI - this is data). Pure over the view state, so it is unit tested with a fake line list.</summary>
    internal string BuildDiagnosticsBlock(IEnumerable<string> lines, int dropped = 0, int? coreExit = null)
        => SessionReport.Diagnostics(_result, Requested, lines, dropped, coreExit, DateTime.UtcNow);

    /// <summary>Build a history record from the START setup and the session's final verdict (docs/04
    /// section 6). Written from the Start finally, BEFORE the form unlocks, so reading live would be correct
    /// here today - it reads the start setup anyway, so the record does not depend on WHEN it happens to be
    /// built. The GUI's own clock is real (only the target is faked), so DateTime.UtcNow is the true end
    /// time.</summary>
    internal SessionRecord BuildRecord() => SessionReport.Record(_result, Requested, DateTime.UtcNow);

    /// <summary>Record the just-ended session in the history.</summary>
    internal Task RecordSessionAsync() => History.RecordAsync(BuildRecord());

    /// <summary>The texts this panel holds as made sentences, in the window's new language.</summary>
    internal void Reword()
    {
        Setup.Reword();
        ServiceNews.Reword();
    }

    internal void SetStatus(string key, SessionStatusKind kind)
    {
        StatusKey = key;
        StatusKind = kind;
    }

    /// <summary>
    /// True when a heartbeat may still put the session back into "running". Terminal statuses may not,
    /// and neither may <see cref="SessionStatusKind.Stopping"/>: the user has pressed Stop, shutdown is
    /// under way, and the in-flight controls are deliberately gone - "running" with dead buttons reads
    /// as a hang. Heartbeats keep arriving for up to the core's grace period, so without this every one
    /// of them undid the Stop (R2-W4).
    /// <para>
    /// Deliberately NOT folded into <see cref="SessionResult.IsTerminal"/>. That predicate also gates the
    /// <c>ended</c> event, which carries the core's authoritative end timing, the target's exit code
    /// and any cleanup residue - data we still want after a Stop.
    /// </para>
    /// </summary>
    internal static bool CanReturnToRunning(SessionStatusKind kind) =>
        !SessionResult.IsTerminal(kind) && kind != SessionStatusKind.Stopping;

    /// <summary>True when an error event answers one of OUR in-flight commands (jump/set_multiplier),
    /// whose ids run from <see cref="FirstInFlightCommandId"/> up. A start/fatal error instead carries the
    /// start command's id (1) or none, so it is never treated as an in-flight rejection (RELEASE-001).</summary>
    private static bool IsInFlightError(ErrorEvent err) => err.Id is >= FirstInFlightCommandId;

    /// <summary>
    /// Put the two durations on their own clocks, and say the session has timing the first time it does.
    /// </summary>
    /// <remarks>
    /// One place rather than three: the timing arrives from a heartbeat and again from the core's
    /// authoritative end report, and a third site resets it. Formatting it at each of them would be three
    /// chances for the fake clock's duration and the real one's to end up written differently.
    /// </remarks>
    private void PublishElapsed()
    {
        Fake.Elapsed = ClockView.FormatDuration(_result.ElapsedFakeMs);
        Real.Elapsed = ClockView.FormatDuration(_result.ElapsedRealMs);
        // Where the fake clock got to moves with every heartbeat.
        RaisePropertyChanged(nameof(FakeEndPreview));
        if (_result.HasTiming)
        {
            return;
        }

        // The rest follows the first timing only, so it is said once rather than on every heartbeat (R5-WY4).
        Result.TimingStarted();
        Audit.JudgementChanged();
    }

    /// <summary>
    /// The reason a rejected IN-FLIGHT command gets, where the core's key has a start-time tail on it.
    /// </summary>
    /// <remarks>
    /// 🔴 THE SCREEN CONTRADICTED ITSELF. The core sends one key for a bad moment whether it arrives with
    /// the start command or with a jump, and the same for a rate out of range - and both of its texts end
    /// "the session did not start". In flight that is false twice over: the core's own comment on the rate
    /// path says "the session keeps running at the rate it had", and the panel printed the denial directly
    /// under a status line reading "Running". Measured on the session-error render.
    ///
    /// So the key is mapped, not the text rewritten: at START those two sentences are correct and they are
    /// the whole headline there. The CLI never had this problem - its own wording for the same keys names
    /// the reason and stops ("the requested speed is outside the range this core accepts"), which is the
    /// shape these two now follow in flight.
    ///
    /// Two entries rather than a table over every key: these are the only two of the seven texts that
    /// mention starting AND can answer an in-flight command. The guard in SessionViewModelTests holds that
    /// pairing from both ends.
    /// </remarks>
    private static string InFlightKey(string coreKey) => coreKey switch
    {
        "moment.invalid" => "moment.invalid_in_flight",
        "time.bad_multiplier" => "time.bad_multiplier_in_flight",
        _ => coreKey,
    };
}
