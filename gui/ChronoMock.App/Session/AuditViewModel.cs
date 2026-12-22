using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// What the application read its time from, as the audit section shows it: the channels the session covered,
/// left real, could not hook or could not watch, the warnings, the processes the hook never got into and the
/// web engines it reached. The section stands on two screens, while the session runs and once it is over,
/// and binds this as its DataContext on both.
/// <para>
/// The facts themselves are the session's (<see cref="SessionResult"/>), shared with the result beside it.
/// This is the one place that folds a coverage report into them.
/// </para>
/// </summary>
public sealed class AuditViewModel : ObservableObject
{
    // The key of the one warning that must not sit below the fold: a registry value the session could not
    // remove (docs/09 section 12.19). A literal, because the wire carries it as a string.
    private const string LeftBehindKey = "embedded.policy_value_left";

    private readonly SessionResult _result;

    internal AuditViewModel(SessionResult result) => _result = result;

    /// <summary>Raised when the list of warnings changes. The result's caveats are drawn from the same
    /// warnings, so whoever holds both passes it on.</summary>
    internal event EventHandler? WarningsChanged;

    /// <summary>True once a coverage report has arrived - the audit block stays hidden until then.</summary>
    public bool CoverageKnown
    {
        get => _result.CoverageKnown;
        private set
        {
            if (Set(ref _result.CoverageKnown, value))
            {
                RaisePropertyChanged(nameof(HasCoverageNote));
                RaisePropertyChanged(nameof(IsPending));
                RaisePropertyChanged(nameof(NeverArrived));
                RaisePropertyChanged(nameof(NeverStarted));
                RaisePropertyChanged(nameof(StartsOpen));
            }
        }
    }

    /// <summary>
    /// The audit has not arrived and still can, so the place for it says the report is on its way.
    /// </summary>
    /// <remarks>
    /// 🔴 A PLACE THAT IS EMPTY HAS TO SAY WHY. The session phase hides the audit until a report arrives,
    /// which left 300 px of nothing between the controls and the footer on the first render - a screen
    /// that looks unfinished rather than one that is waiting. This is the state behind the sentence that
    /// fills it. WPF has no negating visibility converter here and a second converter would be a second
    /// thing to keep in step, so the model says each case out loud, as it does for the scenario selection.
    ///
    /// It used to be "coverage not known" alone, which kept promising the report after the session was over.
    /// </remarks>
    public bool IsPending => !_result.CoverageKnown && !SessionResult.IsTerminal(_result.StatusKind);

    /// <summary>
    /// The session is over and no audit ever arrived, so the place for it has to say that it will not.
    /// </summary>
    /// <remarks>
    /// 🔴 A PROMISE THE TOOL CANNOT KEEP. The session phase told an ended session with no report that the list
    /// would appear once the tool had checked - after the application had vanished, with nothing left to
    /// check.
    /// </remarks>
    public bool NeverArrived => !_result.CoverageKnown && SessionResult.IsTerminal(_result.StatusKind) && !NeverStarted;

    /// <summary>
    /// The application was never started under the fake clock, so there was nothing to check.
    /// </summary>
    /// <remarks>
    /// 🔴 "THE SESSION ENDED BEFORE THE TOOL COULD CHECK" IS FALSE FOR A START THAT FAILED. There was no
    /// session to end: the core could not attach, or refused the handshake, and the application never ran
    /// under the fake clock at all. The result phase put that sentence under a "did not start" headline on
    /// its first render. A failure before the first heartbeat is this case, and it gets its own sentence.
    /// </remarks>
    public bool NeverStarted
        => !_result.CoverageKnown && _result.StatusKind == SessionStatusKind.Error && !_result.HasTiming;

    /// <summary>
    /// The audit section is drawn open when the verdict is worse than a clean works.
    /// </summary>
    /// <remarks>
    /// 🔴 THE EVIDENCE IS THE ANSWER TO A BAD VERDICT. A reader who sees "Partial" or "Fails" has exactly
    /// one question - which clocks went to the real one - and the audit is where it is answered. Folded, they
    /// would have to know to open it - open, the answer is already on the screen. A clean works has nothing to
    /// worry the reader, so it stays folded. A vanish and a failed start carry no verdict at all, so they keep
    /// the section folded and let their own sentence stand. OneWay in the view, so the reader can still fold
    /// it and it stays folded - which holds only while this is announced for a reason, never on every report.
    /// </remarks>
    public bool StartsOpen => _result.CoverageKnown && _result.VerdictKnown && _result.VerdictKind != VerdictKind.Works;

    /// <summary>The core's reason for the verdict, as the audit block prints it beside its evidence.</summary>
    public string VerdictReasonKey => _result.VerdictReasonKey;

    /// <summary>The plain-language meaning of the verdict, on the same terms as <see cref="VerdictReasonKey"/>.</summary>
    public string VerdictMeaningKey => _result.VerdictMeaningKey;

    /// <summary>
    /// The audit block prints the verdict's reason beside its evidence only while the session runs.
    /// </summary>
    /// <remarks>
    /// While a session is live the verdict word is a chip in the footer and its reasoning belongs with the
    /// lists that produced it. Once the session is over the result phase leads with the word and prints the
    /// reason under it, and the same sentence inside the audit as well would put one line on the screen
    /// twice. The block is one component on both screens, so the choice is made here, where the phase is
    /// known, rather than by a switch on the drawing.
    /// </remarks>
    public bool ExplainsVerdict => _result.VerdictHasReason && !SessionResult.IsTerminal(_result.StatusKind);

    /// <summary>The meaning line of the audit block, on the same terms as <see cref="ExplainsVerdict"/>.</summary>
    public bool ExplainsMeaning => _result.VerdictHasMeaning && !SessionResult.IsTerminal(_result.StatusKind);

    /// <summary>True when this session is driven over CDP (a Chromium/Electron target, ADR-9). The coverage
    /// unit is then a JS context, not an OS process, so the audit accumulates every context and the note
    /// reflects that. Set once at start from the plan.</summary>
    /// <remarks>A test sets it to drive the CDP coverage branch without a Chromium target and a live debug
    /// port. Production sets it in exactly one place, from the session plan.</remarks>
    public bool IsCdp
    {
        get => _result.IsCdp;
        internal set
        {
            if (Set(ref _result.IsCdp, value))
            {
                RaisePropertyChanged(nameof(CoverageNoteKey));
                RaisePropertyChanged(nameof(HasCoverageNote));
            }
        }
    }

    /// <summary>Size of the process family the session verdict covers (parent plus children).</summary>
    public int ProcessCount
    {
        get => _result.ProcessCount;
        private set
        {
            if (Set(ref _result.ProcessCount, value))
            {
                RaisePropertyChanged(nameof(IsFamily));
                RaisePropertyChanged(nameof(HasCoverageNote));
            }
        }
    }

    /// <summary>True when the session spanned more than one process (the verdict is the family aggregate).</summary>
    public bool IsFamily => _result.IsFamily;

    /// <summary>Translation key for the coverage note: a CDP session shows every JS context, a native
    /// family session shows the parent's call counts with the whole family's warnings and uncovered
    /// channels (rule 4 - counts are never summed across processes).</summary>
    public string CoverageNoteKey => _result.IsCdp ? "coverage.contexts_note" : "coverage.family_note";

    /// <summary>Whether to show the coverage note: for CDP once coverage arrived (it spans contexts), for
    /// native only when the session spanned a process family.</summary>
    public bool HasCoverageNote => _result.IsCdp ? _result.CoverageKnown : IsFamily;

    /// <summary>Covered channels with their call counts, from the parent process (never summed, rule 4).</summary>
    public IReadOnlyList<CoveredChannel> Covered
    {
        get => _result.Covered;
        private set { if (SetItems(ref _result.Covered, value)) { RaisePropertyChanged(nameof(HasCovered)); RaisePropertyChanged(nameof(HasRows)); } }
    }

    /// <summary>Channels hooked but deliberately left real (e.g. QPC-based waits, ADR-2), with their counts.</summary>
    public IReadOnlyList<CoveredChannel> Observed
    {
        get => _result.Observed;
        private set { if (SetItems(ref _result.Observed, value)) { RaisePropertyChanged(nameof(HasRows)); } }
    }

    /// <summary>Uncovered channel identifiers (raw API names, not translation keys) - the partial verdict's
    /// evidence, unioned over every process of the family (R2-W5).</summary>
    public IReadOnlyList<string> Uncovered
    {
        get => _result.Uncovered;
        private set { if (SetItems(ref _result.Uncovered, value)) { RaisePropertyChanged(nameof(HasUncovered)); RaisePropertyChanged(nameof(HasRows)); } }
    }

    /// <summary>Channels the session meant to watch and could not hook, unioned over the family. Its own
    /// list rather than part of <see cref="Uncovered"/>, because it is not the partial verdict's evidence
    /// - it is the panel admitting that a watch it promised is not running.</summary>
    public IReadOnlyList<string> Unobserved
    {
        get => _result.Unobserved;
        private set { if (SetItems(ref _result.Unobserved, value)) { RaisePropertyChanged(nameof(HasUnobserved)); RaisePropertyChanged(nameof(HasRows)); } }
    }

    /// <summary>Channels that came under the fake clock only once their module loaded, unioned over the
    /// family. Every one is also in <see cref="Covered"/> or <see cref="Observed"/> with its count - this
    /// names which of those counts are floors, which the late-hook warning needs and cannot say itself.</summary>
    public IReadOnlyList<string> InstalledLate
    {
        get => _result.InstalledLate;
        private set { if (SetItems(ref _result.InstalledLate, value)) { RaisePropertyChanged(nameof(HasRows)); } }
    }

    /// <summary>Warning translation keys the core raised (rendered in the current language), unioned over
    /// every process of the family and the session aggregate (R2-W5, R2-S9).</summary>
    public IReadOnlyList<string> Warnings
    {
        get => _result.Warnings;
        private set
        {
            if (SetItems(ref _result.Warnings, value))
            {
                RaisePropertyChanged(nameof(HasWarnings));
                WarningsChanged?.Invoke(this, EventArgs.Empty);
            }
        }
    }

    /// <summary>The processes this session's family spawned without the hook inside them, as the session
    /// verdict names them - each ran on the real clock the whole time. Raw wire records: the screen folds
    /// them into a table by executable and role (UncoveredProcessRowsConverter), the copied summary prints
    /// them one per pid the way the CLI report does. The wire names at most a fixed number of them
    /// (UNCOVERED_CHILDREN_WIRE_MAX) - <see cref="UncoveredChildrenTotal"/> is the true count regardless.</summary>
    public IReadOnlyList<UncoveredChild> UncoveredChildren
    {
        get => _result.UncoveredChildren;
        private set
        {
            if (Set(ref _result.UncoveredChildren, value))
            {
                RaisePropertyChanged(nameof(UncoveredChildrenUnnamed));
                RaisePropertyChanged(nameof(HasUnnamedUncoveredChildren));
            }
        }
    }

    /// <summary>How many processes ran without the hook, named or not - the number the heading and the
    /// chip print. Never below the length of the named list: a core that counted fewer than it named would
    /// be a core contradicting itself, and the screen prints the larger of the two rather than a count
    /// smaller than the rows under it.</summary>
    public int UncoveredChildrenTotal
    {
        get => _result.UncoveredChildrenTotal;
        private set
        {
            if (Set(ref _result.UncoveredChildrenTotal, value))
            {
                RaisePropertyChanged(nameof(HasUncoveredChildren));
                RaisePropertyChanged(nameof(UncoveredChildrenUnnamed));
                RaisePropertyChanged(nameof(HasUnnamedUncoveredChildren));
            }
        }
    }

    /// <summary>How many of the counted processes the report could not name - the ones past the wire's cap.
    /// Said in words under the table, so a total above the rows is never a mismatch left for the reader to
    /// notice (untouchable rule 4). Distinct from a named row that has no image: that process was seen and
    /// gone before it could be asked, this one was never listed at all.</summary>
    public int UncoveredChildrenUnnamed => _result.UncoveredChildrenUnnamed;

    public bool HasUncoveredChildren => _result.UncoveredChildrenTotal > 0;

    public bool HasUnnamedUncoveredChildren => UncoveredChildrenUnnamed > 0;

    /// <summary>The web engines inside the application the session reached through their debugging ports,
    /// as the verdict names them - whether any of their pages was put on the session clock is
    /// <see cref="EnginePagesReached"/>, not this list. Raw wire records: the
    /// screen folds them into a table of name and port (EngineRowsConverter), the copied summary prints
    /// the pid beside them the way the CLI report does. Empty for a session that found none, and for a
    /// Chromium session, which opens its own port rather than finding one.</summary>
    public IReadOnlyList<ReachedEngine> Engines
    {
        get => _result.Engines;
        private set { if (Set(ref _result.Engines, value)) { RaisePropertyChanged(nameof(HasEngines)); } }
    }

    public bool HasEngines => _result.Engines.Count > 0;

    /// <summary>
    /// Whether the session put any page on its clock through an engine's debugging port - the session
    /// verdict's context count, read as the CLI report reads it (R5, P15). The engines note and the copied
    /// summary say only what this says: they used to say the engines' pages ran on the session clock
    /// whenever an engine was reached, also when no page was put on it.
    /// </summary>
    public bool EnginePagesReached
    {
        get => _result.EnginePagesReached;
        private set { if (Set(ref _result.EnginePagesReached, value)) { RaisePropertyChanged(nameof(EnginesNoteKey)); } }
    }

    /// <summary>The note under the engines table, one of two keys by <see cref="EnginePagesReached"/>.</summary>
    public string EnginesNoteKey => _result.EnginePagesReached ? "audit.engines_note" : "audit.engines_note_none";

    public bool HasCovered => _result.Covered.Count > 0;

    public bool HasUncovered => _result.Uncovered.Count > 0;

    public bool HasUnobserved => _result.Unobserved.Count > 0;

    /// <summary>Whether the audit table has a row to show: any function the session saw, wherever it read
    /// from. The table folds the channel lists into one (AuditRowsConverter), so its visibility is the union
    /// of theirs.</summary>
    public bool HasRows => _result.Covered.Count > 0 || _result.Observed.Count > 0 || _result.Uncovered.Count > 0
        || _result.Unobserved.Count > 0 || _result.InstalledLate.Count > 0;

    public bool HasWarnings => _result.Warnings.Count > 0;

    /// <summary>
    /// Fold one <c>coverage</c> event into the audit.
    /// </summary>
    internal void Fold(CoverageEvent c)
    {
        if (_result.IsCdp)
        {
            // CDP emits one coverage per JS context - accumulate them all (each context's counts stay
            // its own, never summed across contexts, rule 4) - union the warnings and uncovered lists.
            // Two pages both produce "page Date.now", so two contexts reading one channel become two
            // rows that tell apart only by their read count (rule 4 keeps each context's count its own,
            // never summed). The raw context id used to prefix each row - dropped in P6 as a number that
            // named nothing to the reader.
            Covered = [.. _result.Covered, .. c.Covered];
            Observed = [.. _result.Observed, .. c.Observed];
            FoldGaps(c);
        }
        else if (c.Kind == CoverageEvent.UnitContext)
        {
            // A page or worker inside a natively hooked application, reached through its web
            // engine's debugging port (docs/09 section 12). Its number is a context index, never a
            // pid, so it must not be mistaken for the parent. Rows accumulate per context like the
            // CDP branch above and stand after the parent's, whichever event arrives last.
            _result.PageCovered = [.. _result.PageCovered, .. c.Covered];
            Covered = [.. _result.ParentCovered, .. _result.PageCovered];
        }
        else if (c.Kind == CoverageEvent.UnitProcess)
        {
            // Native. Call counts stay the PARENT's - the process the first event names - because
            // summing them across processes would fabricate a per-process picture (untouchable rule
            // 4), and a per-process family breakdown is a later slice. But a LATER event for that
            // same pid replaces the earlier one: the core reports a process when it is discovered
            // and again when the session ends, and the first snapshot is taken inside the guard
            // window, so its counts are the session's first blink (R2-X8) - measured, a probe that
            // read the clock 25 times showed "×2" in this panel.
            _result.ParentPid ??= c.Pid;
            if (c.Pid == _result.ParentPid)
            {
                _result.ParentCovered = c.Covered.ToList();
                Covered = [.. _result.ParentCovered, .. _result.PageCovered];
                Observed = c.Observed.ToList();
            }

            // Warnings and uncovered channels are not counts - they are the REASON behind the family
            // verdict, and the core raises them per process (R2-W5). A child that opened a network
            // connection, ran an unscaled wait, or failed to hook a channel says so on its own event,
            // so dropping every event after the first left the panel with the right verdict and no
            // reason for it (rule 6). Union them across the family, exactly like the CLI driver
            // (driver_run) and the CDP branch above. A channel can therefore be covered in the parent
            // and uncovered in a child at once - that is the honest reading, and it is precisely why
            // the family verdict is partial (Verdict::combine).
            FoldGaps(c);
        }
        else
        {
            // A kind this build does not know - a newer core naming a unit this panel has never
            // heard of. Its number is neither a pid nor a context index, so it must not become the
            // parent and its counts have no row to go in. What it says about the session - the
            // warnings and the gaps - is evidence all the same, and stays (rule 4, rule 6).
            Uncovered = Joined(_result.Uncovered, c.Uncovered);
            Unobserved = Joined(_result.Unobserved, c.Unobserved);
        }

        // Every kind says what it warned about, and every kind is coverage the panel now knows.
        Warnings = Joined(_result.Warnings, c.WarningKeys);
        CoverageKnown = true;
    }

    /// <summary>
    /// Fold what the family's verdict says about the audit: the processes the hook never got into, the
    /// engines it reached and the warnings that are about the family rather than one process.
    /// </summary>
    internal void Fold(SessionVerdictEvent verdict)
    {
        ProcessCount = verdict.ProcessCount;
        // Named on the one event that speaks for the whole family - none of them has a coverage event of its
        // own, that is what uncovered means. The total is the true count and the list is the wire's capped
        // slice of it, so the screen prints the total and says how many it could not name.
        UncoveredChildren = verdict.UncoveredChildren;
        UncoveredChildrenTotal = Math.Max(verdict.UncoveredChildrenTotal, verdict.UncoveredChildren.Count);
        // Taken as they come. Everything the rows need deciding - a nameless engine, an endpoint seen twice -
        // is decided in the converter, which is where presentation belongs.
        Engines = verdict.Engines;
        EnginePagesReached = verdict.ContextCount > 0;
        // Session-level warnings join the per-process ones (R2-S9). They are about the family, not about any
        // one process, so the panel shows them in the same list - a warning the reader has to attribute to an
        // event type is a warning they will not read. The one that says something is STILL SET on this machine
        // leads, ahead of what the processes said: the list is shown through a window shorter than itself, and
        // this line may not sit below the fold.
        Warnings =
        [
            .. verdict.WarningKeys.Where(w => w == LeftBehindKey),
            .. _result.Warnings,
            .. verdict.WarningKeys.Where(w => w != LeftBehindKey).Except(_result.Warnings),
        ];
    }

    /// <summary>The machine slept during the session - on the list the moment the core notices, rather than
    /// with the verdict at the end.</summary>
    internal void WarnOfSleep() => Warnings = Joined(_result.Warnings, SessionResult.HostSleptWarning);

    /// <summary>The status, the verdict or the first timing changed: say what of the audit follows them. Not
    /// said on a heartbeat that changes none of the three - <see cref="StartsOpen"/> announced again would open
    /// a section the reader has folded.</summary>
    internal void JudgementChanged()
    {
        RaisePropertyChanged(nameof(IsPending));
        RaisePropertyChanged(nameof(NeverArrived));
        RaisePropertyChanged(nameof(NeverStarted));
        RaisePropertyChanged(nameof(VerdictReasonKey));
        RaisePropertyChanged(nameof(VerdictMeaningKey));
        RaisePropertyChanged(nameof(ExplainsVerdict));
        RaisePropertyChanged(nameof(ExplainsMeaning));
        RaisePropertyChanged(nameof(StartsOpen));
    }

    /// <summary>Forget the last session's audit. Every list is a union over a session's reports, and a union
    /// with the previous session is the audit describing a session that is not this one (untouchable rule 4),
    /// so a list added above is cleared here too.</summary>
    internal void Clear()
    {
        ProcessCount = 0;
        CoverageKnown = false;
        IsCdp = false;
        _result.ParentPid = null;
        _result.ParentCovered = [];
        _result.PageCovered = [];
        Covered = [];
        Observed = [];
        Uncovered = [];
        Unobserved = [];
        InstalledLate = [];
        Warnings = [];
        UncoveredChildren = [];
        UncoveredChildrenTotal = 0;
        Engines = [];
        EnginePagesReached = false;
    }

    private void FoldGaps(CoverageEvent c)
    {
        Uncovered = Joined(_result.Uncovered, c.Uncovered);
        Unobserved = Joined(_result.Unobserved, c.Unobserved);
        InstalledLate = Joined(_result.InstalledLate, c.InstalledLate);
    }

    /// <summary>What is already said, then what a report adds to it, in the order it was said.</summary>
    private static IReadOnlyList<string> Joined(IReadOnlyList<string> said, IEnumerable<string> added)
        => [.. said, .. added.Where(a => !said.Contains(a))];
}
