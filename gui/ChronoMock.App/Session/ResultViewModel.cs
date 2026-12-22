using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// What a session came to, as the result screen leads with it: the headline and the reason under it, how the
/// application ended, what was left behind and the diagnostics to hand to support. The verdict is part of
/// it, and the running session's footer shows the same one as a chip.
/// <para>
/// The facts themselves are the session's (<see cref="SessionResult"/>), shared with the audit beside it.
/// </para>
/// </summary>
public sealed class ResultViewModel : ObservableObject
{
    private readonly SessionResult _result;
    private string _lastError = string.Empty;
    private string _diagnosticsText = string.Empty;
    private string _diagnosticsSavedPath = string.Empty;

    internal ResultViewModel(SessionResult result) => _result = result;

    /// <summary>True once a verdict has arrived - the indicator stays hidden until then.</summary>
    public bool VerdictKnown { get => _result.VerdictKnown; private set => Set(ref _result.VerdictKnown, value); }

    /// <summary>The verdict kind, driving the indicator's glyph and colour (chrono-mock 7.1).</summary>
    public VerdictKind VerdictKind { get => _result.VerdictKind; private set => Set(ref _result.VerdictKind, value); }

    /// <summary>Translation key for the verdict label ("verdict.works" etc.).</summary>
    public string VerdictLabelKey { get => _result.VerdictLabelKey; private set => Set(ref _result.VerdictLabelKey, value); }

    /// <summary>The core's specific reason key (rendered raw if untranslated).</summary>
    public string VerdictReasonKey { get => _result.VerdictReasonKey; private set => Set(ref _result.VerdictReasonKey, value); }

    /// <summary>The plain-language "what this means for the test" key, shown for a non-works verdict.</summary>
    public string VerdictMeaningKey { get => _result.VerdictMeaningKey; private set => Set(ref _result.VerdictMeaningKey, value); }

    /// <summary>
    /// Translation key for the one word the result phase leads with: the verdict when the session produced
    /// one, and otherwise what stopped it from producing one.
    /// </summary>
    /// <remarks>
    /// 🔴 THE VERDICT IS NOT THE WHOLE ANSWER. A session that vanished right after injection may carry a
    /// "works" verdict from its first blink, and a start that failed carries none at all - the summary
    /// already leads with DID NOT TAKE EFFECT over any verdict for the first case, and this is the same rule
    /// on screen. An error before the first heartbeat is "did not start": the application never ran under
    /// the fake clock, whatever the core managed to say about it. An error after one keeps the verdict, because
    /// the substitution did work for as long as the session lasted and the status line says how it ended.
    /// </remarks>
    public string HeadlineKey => _result.StatusKind switch
    {
        SessionStatusKind.DidNotTakeEffect => "result.headline_did_not_take_effect",
        SessionStatusKind.Error when !_result.HasTiming => "result.headline_did_not_start",
        _ when IsCutShort => "result.headline_cut_short",
        _ => _result.VerdictKnown ? _result.VerdictLabelKey : "result.headline_no_verdict",
    };

    /// <summary>The kind behind <see cref="HeadlineKey"/>, driving its glyph and colour: an outcome
    /// without a verdict word is drawn as a failure when the substitution never took effect and as
    /// undetermined when nothing was judged.</summary>
    public VerdictKind Kind => _result.StatusKind switch
    {
        SessionStatusKind.DidNotTakeEffect => VerdictKind.Fails,
        SessionStatusKind.Error when !_result.HasTiming => VerdictKind.Fails,
        _ when IsCutShort => VerdictKind.Undetermined,
        _ => _result.VerdictKnown ? _result.VerdictKind : VerdictKind.Undetermined,
    };

    /// <summary>The headline is the verdict word itself, so the verdict's own reason and meaning belong under it.
    /// Under any other headline they would explain a word that is not on the screen.</summary>
    private bool LeadsWithVerdict => _result.VerdictKnown && HeadlineKey == _result.VerdictLabelKey;

    /// <summary>
    /// The core's reason for the verdict, for EVERY verdict the result phase leads with.
    /// </summary>
    /// <remarks>
    /// 🔴 UNLIKE <see cref="AuditViewModel.ExplainsVerdict"/>, which hides the reason under a clean "works"
    /// because a badge in a footer needs no caveat. The result phase exists to explain, and to somebody on
    /// their first run "Works" alone says nothing about what worked - the core's sentence ("every process that
    /// read the time saw the fake clock") is the explanation, and it arrives for works as for the rest.
    /// </remarks>
    public bool HasReason => LeadsWithVerdict && _result.VerdictReasonKey.Length > 0;

    /// <summary>The plain-language meaning, under the headline it is about (see <see cref="HasReason"/>).</summary>
    public bool HasMeaning => LeadsWithVerdict && _result.VerdictHasMeaning;

    /// <summary>
    /// The warnings that undo a works headline as evidence (<see cref="SessionResult.WarningsThatUndoEvidence"/>),
    /// each as its own sentence under the reason. Empty under any other headline.
    /// </summary>
    /// <remarks>
    /// 🔴 THE SCREEN SAYS WHAT THE COPY SAYS. A works session of a Go program, or of an application that read
    /// none of the clocks the session replaces, gets the unreliable banner in the copied summary (R5-D3), and
    /// the screen showed a green "Works" with both sentences folded inside the audit, behind a warning count.
    /// The CLI prints them in its report, so the window was the one place a tester could miss them. The
    /// verdict stays, as it does in the CLI. A partial or failing verdict has its meaning line and an open
    /// audit already, so the sentences are not repeated there.
    /// </remarks>
    public IReadOnlyList<string> EvidenceCaveats
        => LeadsWithVerdict && _result.VerdictKind == VerdictKind.Works ? [.. _result.EvidenceUndoingWarnings] : [];

    public bool HasEvidenceCaveats => EvidenceCaveats.Count > 0;

    /// <summary>The status line tells how the session ended, unless the headline already did: a target that
    /// vanished has "did not take effect" as its headline and how long it lived under it, and the status
    /// sentence would say the same thing a third time.</summary>
    public bool HasEnding => _result.StatusKind != SessionStatusKind.DidNotTakeEffect;

    /// <summary>The core stopped before it closed the session (<see cref="SessionResult.IsCutShort"/>, R4-W3).</summary>
    public bool IsCutShort => _result.IsCutShort;

    /// <summary>The core's reason key for a target that vanished, shown with <see cref="LivedMs"/>. On screen only
    /// for a session that did not take effect - the summary composes the same two into one line.</summary>
    public string VanishReasonKey => _result.VanishReasonKey;

    public bool HasVanishReason
        => _result.StatusKind == SessionStatusKind.DidNotTakeEffect && _result.VanishReasonKey.Length > 0;

    /// <summary>How long the vanished target lived, in milliseconds - what tells a single-instance hand-off
    /// (gone within a blink) from an application that ran and then quit.</summary>
    public long LivedMs => _result.LivedMs;

    /// <summary>True once a heartbeat or the end timing arrived: the facts block of the result phase has
    /// something to say. A start that failed or was refused has no timing and shows no facts.</summary>
    public bool HasTiming => _result.HasTiming;

    /// <summary>How long the machine slept during the session, written like the elapsed lines beside it, or
    /// empty when it did not sleep (R5-D71). The session clock stood still for that long.</summary>
    public string HostSlept => HasHostSlept ? ClockView.FormatDuration(_result.HostSleptMs) : string.Empty;

    /// <summary>True when the machine slept during the session - the result's fact row shows only then.</summary>
    public bool HasHostSlept => _result.HostSleptMs > 0;

    /// <summary>The target's own exit code, from <c>ended.target_exit_code</c> - present only for a native
    /// session whose app exited on its own (null for a Stop/end or a CDP session). Informational, never a
    /// verdict - shown so the reader can tell "the app closed itself (code N)" from "the session was stopped".</summary>
    public int? TargetExitCode
    {
        get => _result.TargetExitCode;
        private set
        {
            if (Set(ref _result.TargetExitCode, value))
            {
                RaisePropertyChanged(nameof(HasTargetExit));
                RaisePropertyChanged(nameof(TargetExitText));
            }
        }
    }

    public bool HasTargetExit => _result.TargetExitCode.HasValue;

    /// <summary>The exit code as the panel shows it, with the hexadecimal form of a crash (see
    /// <see cref="SessionResult.ExitCodeLabel"/>), or empty when there is none.</summary>
    public string TargetExitText => _result.TargetExitCode is int code ? SessionResult.ExitCodeLabel(code) : string.Empty;

    /// <summary>The processes the session went on for after the application closed (ADR-16), one line each
    /// in the CLI report's own spelling: "app.exe (pid 5150)", or "pid 5151" for one the process list could
    /// not name. Lines rather than wire records because the screen and the copied summary print the same
    /// text, and one formatter cannot disagree with itself. Under the exit code, because "exited on its own"
    /// alone reads as the end of the session, and for a launcher it was not.</summary>
    public IReadOnlyList<string> FollowedRows
    {
        get => _result.FollowedRows;
        private set { if (Set(ref _result.FollowedRows, value)) { RaisePropertyChanged(nameof(HasFollowed)); } }
    }

    public bool HasFollowed => _result.FollowedRows.Count > 0;

    /// <summary>The copies of the program running outside the session that the application most likely
    /// passed its work to (ADR-4, 2026-11-11), in the spelling of <see cref="FollowedRows"/>. They run on the
    /// real clock and are why the verdict is not Works, so they stand on the result itself, under the exit
    /// code, where the tester looks for what happened to the application. Empty for every other session.</summary>
    public IReadOnlyList<string> CopiesOutsideRows
    {
        get => _result.CopiesOutsideRows;
        private set { if (Set(ref _result.CopiesOutsideRows, value)) { RaisePropertyChanged(nameof(HasCopiesOutside)); } }
    }

    public bool HasCopiesOutside => _result.CopiesOutsideRows.Count > 0;

    /// <summary>The processes of the application a refusal could not end, from <c>verdict.left_running</c>
    /// (R4-S5), in the spelling of <see cref="FollowedRows"/>. They run on the real clock, which the status
    /// line alone would hide - it says the application was ended. Empty for every session not refused.</summary>
    public IReadOnlyList<string> LeftRunningRows
    {
        get => _result.LeftRunningRows;
        private set { if (Set(ref _result.LeftRunningRows, value)) { RaisePropertyChanged(nameof(HasLeftRunning)); } }
    }

    public bool HasLeftRunning => _result.LeftRunningRows.Count > 0;

    /// <summary>Whether a refusal could not look for all of the application's processes, from
    /// <c>verdict.family_search_incomplete</c> - some may run on the real clock unnamed, so the status that
    /// says the application was ended must not stand alone. False for every session not refused.</summary>
    public bool RefusalIncomplete
    {
        get => _result.RefusalIncomplete;
        private set => Set(ref _result.RefusalIncomplete, value);
    }

    /// <summary>Cleanup residue translation keys from <c>ended.residue_keys</c> - what a teardown could not
    /// remove (today only a CDP temp profile that stayed locked). Empty on a clean end - rendered as
    /// warnings so a session reports the mess it left rather than hiding it (rule 6).</summary>
    public IReadOnlyList<string> ResidueKeys
    {
        get => _result.ResidueKeys;
        private set { if (Set(ref _result.ResidueKeys, value)) { RaisePropertyChanged(nameof(HasResidue)); } }
    }

    public bool HasResidue => _result.ResidueKeys.Count > 0;

    /// <summary>The raw failure detail when something went wrong - shown verbatim so a failure is never silent.</summary>
    public string LastError
    {
        get => _lastError;
        private set { if (Set(ref _lastError, value)) { RaisePropertyChanged(nameof(HasLastError)); } }
    }

    /// <summary>True when a raw failure detail is being shown (see <see cref="LastError"/>).</summary>
    public bool HasLastError => _lastError.Length > 0;

    /// <summary>The captured diagnostics block (core stderr and parse errors, with a header naming the
    /// status, target, and requested moment) for the Copy-diagnostics action. Empty on a clean success, so
    /// the button is hidden on the happy path (RELEASE-012).</summary>
    public string DiagnosticsText
    {
        get => _diagnosticsText;
        private set { if (Set(ref _diagnosticsText, value)) { RaisePropertyChanged(nameof(HasDiagnostics)); } }
    }

    public bool HasDiagnostics => _diagnosticsText.Length > 0;

    /// <summary>Path of the diagnostics log file written for this session, or empty when none was written
    /// (a clean success, or a read-only medium where the in-memory copy still stands). Shown so the user
    /// knows which file to attach to a report.</summary>
    public string DiagnosticsSavedPath
    {
        get => _diagnosticsSavedPath;
        private set { if (Set(ref _diagnosticsSavedPath, value)) { RaisePropertyChanged(nameof(HasDiagnosticsSaved)); } }
    }

    public bool HasDiagnosticsSaved => _diagnosticsSavedPath.Length > 0;

    /// <summary>The per-process verdict, at start - the first indicator shown.</summary>
    internal void Fold(VerdictEvent verdict)
    {
        SetVerdict(verdict.Verdict, verdict.ReasonKey);
        // Empty and false unless the core refused and could not end, or look for, all of the application (R4-S5).
        LeftRunningRows = SessionReport.ProcessLines(verdict.LeftRunning);
        RefusalIncomplete = verdict.FamilySearchIncomplete;
    }

    /// <summary>The family's verdict, at the end. It overrides the per-process one.</summary>
    internal void Fold(SessionVerdictEvent verdict)
    {
        FollowedRows = SessionReport.ProcessLines(verdict.Followed);
        CopiesOutsideRows = SessionReport.ProcessLines(verdict.CopiesOutside);
        SetVerdict(verdict.Verdict, verdict.ReasonKey);
    }

    /// <summary>The target vanished right after the start (ADR-4): why, and how long it lived.</summary>
    internal void Fold(VanishedEvent vanished)
    {
        _result.VanishReasonKey = vanished.ReasonKey;
        _result.LivedMs = vanished.LivedMs;
        RaisePropertyChanged(nameof(VanishReasonKey));
        RaisePropertyChanged(nameof(LivedMs));
    }

    /// <summary>Surface the target's own exit code and any cleanup residue the core reported, rather than
    /// dropping them (rule 6): the exit code tells a self-closed app from a stopped session, and residue names
    /// what a teardown left behind (a CDP temp profile that stayed locked).</summary>
    internal void Fold(EndedEvent ended)
    {
        FoldExit(ended);
        ResidueKeys = ended.ResidueKeys;
    }

    /// <summary>How the target itself ended - after a vanish the one thing <c>ended</c> adds, because the core
    /// says there whether it crashed (docs/08) and the status stays "did not take effect".</summary>
    internal void FoldExit(EndedEvent ended) => TargetExitCode = ended.TargetExitCode;

    /// <summary>A failure the session loop caught: its message for the screen, and the whole exception for the
    /// diagnostics block (R5/6b, D2) - the message alone reached support with no type and no stack.</summary>
    internal void NoteFault(Exception fault)
    {
        LastError = fault.Message;
        _result.Fault = fault;
    }

    /// <summary>Show the diagnostics block, and where it was saved when it was.</summary>
    internal void ShowDiagnostics(string block, string? savedPath)
    {
        DiagnosticsText = block;
        DiagnosticsSavedPath = savedPath ?? string.Empty;
    }

    /// <summary>The session has its first timing: the facts block of the result appears with it, and an error
    /// before it is "did not start" while after it the verdict stands.</summary>
    internal void TimingStarted()
    {
        _result.HasTiming = true;
        RaisePropertyChanged(nameof(HasTiming));
        JudgementChanged();
    }

    /// <summary>The slept time changed (<see cref="SessionResult.Absorb"/>).</summary>
    internal void HostSleptChanged()
    {
        RaisePropertyChanged(nameof(HostSlept));
        RaisePropertyChanged(nameof(HasHostSlept));
    }

    /// <summary>The status or the verdict changed: the headline and what hangs under it follow both alike.</summary>
    internal void JudgementChanged()
    {
        RaisePropertyChanged(nameof(HeadlineKey));
        RaisePropertyChanged(nameof(Kind));
        RaisePropertyChanged(nameof(HasReason));
        RaisePropertyChanged(nameof(HasMeaning));
        EvidenceChanged();
        RaisePropertyChanged(nameof(HasEnding));
        RaisePropertyChanged(nameof(IsCutShort));
        RaisePropertyChanged(nameof(HasVanishReason));
    }

    /// <summary>The caveats under a works headline follow the verdict and the warnings alike.</summary>
    internal void EvidenceChanged()
    {
        RaisePropertyChanged(nameof(EvidenceCaveats));
        RaisePropertyChanged(nameof(HasEvidenceCaveats));
    }

    /// <summary>Forget the last session's result, its error included.</summary>
    internal void Clear()
    {
        VerdictKnown = false;
        VerdictKind = VerdictKind.Unknown;
        VerdictLabelKey = "verdict.unknown";
        VerdictReasonKey = string.Empty;
        _result.VerdictHasReason = false;
        VerdictMeaningKey = string.Empty;
        _result.VerdictHasMeaning = false;

        _result.HasTiming = false;
        _result.EndedSeen = false;
        _result.ElapsedRealMs = 0;
        _result.ElapsedFakeMs = 0;
        _result.FakeEndWall = string.Empty;
        _result.VanishReasonKey = string.Empty;
        _result.LivedMs = 0;
        TargetExitCode = null;
        FollowedRows = [];
        CopiesOutsideRows = [];
        LeftRunningRows = [];
        RefusalIncomplete = false;
        ResidueKeys = [];
        _result.ForgetReportFacts();
        HostSleptChanged();
        LastError = string.Empty;
        ShowDiagnostics(string.Empty, null);
    }

    private void SetVerdict(string verdict, string reasonKey)
    {
        var kind = VerdictKinds.Parse(verdict);
        VerdictKind = kind;
        VerdictLabelKey = VerdictKinds.LabelKey(kind);

        // The specific reason and the plain-language meaning are shown beside the evidence only for a
        // non-works verdict - a clean "works" needs no caveat. The core stays authoritative for the reason key
        // (rules 15/16).
        VerdictReasonKey = reasonKey;
        _result.VerdictHasReason = kind != VerdictKind.Works && !string.IsNullOrEmpty(reasonKey);
        VerdictMeaningKey = VerdictKinds.MeaningKey(kind);
        _result.VerdictHasMeaning = VerdictMeaningKey.Length > 0;
        VerdictKnown = true;
        JudgementChanged();
    }
}
