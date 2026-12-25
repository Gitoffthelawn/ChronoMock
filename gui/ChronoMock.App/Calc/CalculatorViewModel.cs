using System.Collections.ObjectModel;
using System.ComponentModel;
using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>
/// The date-calculator screen's live state (Stage 4, GUI slice G3b/G3c/G4). Holds the builder inputs (base,
/// steps, calendar) and the result of evaluating them through <see cref="CalcClient"/> - the same engine
/// the CLI and substitution core use (ADR-6). Any input change recomputes - overlapping computes cancel the
/// previous one. Manual INPC, no MVVM package (gui-and-cli-constraints), like the session panel.
/// </summary>
public sealed class CalculatorViewModel : ObservableObject
{
    private readonly ICalcEngine _client;
    private readonly PresetLibrary? _presets;
    private IReadOnlyList<PresetItemViewModel> _allPresets = [];
    private IReadOnlyList<PresetItemViewModel> _visiblePresets = [];
    private PresetItemViewModel? _selectedPreset;
    private string _presetFilter = string.Empty;
    private bool _unpacking;
    private bool _hasActivePreset;
    private string _activeNoteKey = string.Empty;
    private string _activeNoteArgument = string.Empty;
    private readonly CalendarChoices _calendarChoices;
    private Task _calendarsRead = Task.CompletedTask;
    private readonly AnswerClock _clock;
    // What the clock contributed to the question the last answer was asked for (see ClockStamp).
    private string _askedClock = string.Empty;
    private bool _hasParamInputs;
    private string _activePresetName = string.Empty;
    private string _activePresetExplains = string.Empty;
    private PresetInfo? _activePreset;

    private BaseKindOption _baseKind;
    private CalendarOption _calendar;
    private ZoneOption _baseZone;
    private string _resultWeekday = string.Empty;
    private string _resultDate = "-";
    private string _resultTime = string.Empty;
    private string _resultZone = string.Empty;
    private string _metadataLine = string.Empty;
    private string _error = string.Empty;
    private string _errorDetail = string.Empty;
    private bool _hasError;
    private bool _calendarMissing;
    private bool _hasResult;
    private bool _hasSignificance;
    private string _significanceCalendar = string.Empty;
    private bool _canUseInSubstitution;
    private string _customFormatMask = string.Empty;
    private bool _hasCustomFormat;
    private string _customFormatWarning = string.Empty;
    private bool _hasCustomFormatWarning;
    private string _clampNotice = string.Empty;
    private bool _hasClampNotice;
    private string _resultMomentLocal = string.Empty;
    private int _resultZoneBias;
    private bool _computedOnce;

    /// <summary>Which edit of the builder the result on screen answers (R4-W4). Every edit asks, and a
    /// result is applied only while it answers the newest edit. It also owns the in-flight run's
    /// cancellation, which two hand-kept fields used to do (see LatestAnswer for the ownership rule).</summary>
    private readonly LatestAnswer _result = new();

    /// <summary>How long an action pressed during a recompute waits for the answer to the current input
    /// before giving up. Above the engine's own 10 s limit, so an honest run always answers inside it.
    /// </summary>
    private static readonly TimeSpan ActionWait = TimeSpan.FromSeconds(15);

    /// <summary>A "Use this date" press is waiting for its result - a second press is ignored until it is done.</summary>
    private bool _sendingToSubstitution;

    /// <summary>How long the builder stays quiet before a keystroke turns into a calc process. Every edit
    /// used to spawn one immediately - typing a date meant about ten process launches, and unpacking a
    /// preset about nine - which is visible jank on a machine with an AV scanner in the loop (the typical
    /// QA box). The engine call is unchanged - only its cadence is.</summary>
    private static readonly TimeSpan EditDebounce = TimeSpan.FromMilliseconds(250);

    private readonly Debounce _recomputeDebounce = new(EditDebounce);

    /// <summary>Puts the last answer on screen again, or null when there is none to show.</summary>
    private Action? _showAgain;

    public CalculatorViewModel(
        ICalcEngine client, PresetLibrary? presets = null, CalendarChoices? calendars = null, AnswerClock? clock = null)
    {
        _client = client ?? throw new ArgumentNullException(nameof(client));
        _presets = presets;
        _calendarChoices = calendars ?? new CalendarChoices(null);
        _calendarChoices.PropertyChanged += OnCalendarChoicesChanged;
        _clock = clock ?? AnswerClock.System;
        ChooseFirstPreset = new RelayCommand(() =>
        {
            if (_visiblePresets.Count > 0)
            {
                SelectedPreset = _visiblePresets[0];
            }
        });
        _result.CurrentChanged += (_, _) => RaisePropertyChanged(nameof(IsResultStale));

        // 🔴 Three kinds on screen, not four. "Specific instant (UTC)" was a fourth entry that meant
        // "Specific date, read in UTC" - a zone folded into the base kind, from before the zone picker
        // existed. Beside that picker it was one idea in two places, and it left the picker LYING: a
        // preset that carried a UTC instant set this kind while the picker went on saying "this machine".
        // A UTC instant now arrives as a Specific date with the picker on UTC, which says the same thing
        // in the one place that says zones. The engine reads --base X --zone +00:00 as the same instant
        // as --base-utc X (verified on the CLI: epoch 2147570047 both ways, 2026-09-21).
        BaseKinds =
        [
            new BaseKindOption(BaseKind.Today, "calc.base.today"),
            new BaseKindOption(BaseKind.Now, "calc.base.now"),
            new BaseKindOption(BaseKind.Specific, "calc.base.specific"),
        ];
        _baseKind = BaseKinds[0];

        // The Specific-date base is the shared MomentInput over a MomentField (locale-safe ISO, rule 2),
        // seeded to the default the calculator first shows. Editing it recomputes like the old text box did.
        Base.LoadCanonical("2026-01-01T00:00:00");
        Base.Changed += (_, _) =>
        {
            RaisePropertyChanged(nameof(ShowBaseError));
            TriggerRecompute();
        };

        StepKinds =
        [
            new StepKindOption(StepKind.Shift, "calc.kind_shift"),
            new StepKindOption(StepKind.Snap, "calc.kind_snap"),
            new StepKindOption(StepKind.Nearest, "calc.kind_nearest"),
            new StepKindOption(StepKind.SetTime, "calc.kind_settime"),
            new StepKindOption(StepKind.Zone, "calc.kind_zone"),
        ];

        Units = StepViewModel.AllUnits;

        SnapTargets =
        [
            new SnapTargetOption("som", "calc.snap.som"),
            new SnapTargetOption("eom", "calc.snap.eom"),
            new SnapTargetOption("soq", "calc.snap.soq"),
            new SnapTargetOption("eoq", "calc.snap.eoq"),
            new SnapTargetOption("soy", "calc.snap.soy"),
            new SnapTargetOption("eoy", "calc.snap.eoy"),
        ];

        NearestTargets =
        [
            new NearestTargetOption("nbd", "calc.nearest.nbd"),
            new NearestTargetOption("pbd", "calc.nearest.pbd"),
            new NearestTargetOption("next-leap-day", "calc.nearest.leap"),
        ];

        _calendar = _calendarChoices.Start;

        // Host first and selected, so opening the calculator computes exactly what it computed before this
        // picker existed. Built once here rather than cached statically, so the host label is read at the
        // moment this panel is created.
        BaseZones = TimeInputs.CalcZones();
        _baseZone = BaseZones[0];

        // The strip reads the zone at the moment it asks, so a new zone needs no wiring beyond a Trigger.
        Analysis = new ReverseAnalysisViewModel(client, () => _baseZone, EditDebounce);

        CustomFormatRow = new(string.Empty, string.Empty, hasValue: false, CommandCopy.Sibling());

        Steps.CollectionChanged += (_, _) =>
        {
            NumberSteps();
            TriggerRecompute();
        };
    }

    public IReadOnlyList<BaseKindOption> BaseKinds { get; }
    public IReadOnlyList<StepKindOption> StepKinds { get; }
    public IReadOnlyList<UnitOption> Units { get; }
    public IReadOnlyList<SnapTargetOption> SnapTargets { get; }
    public IReadOnlyList<NearestTargetOption> NearestTargets { get; }

    /// <summary>The calendars a business-day step can count in: no calendar, then the engine's list
    /// (<c>chrono calendars</c>, R5-P12).</summary>
    public IReadOnlyList<CalendarOption> Calendars => _calendarChoices.Options;

    /// <summary>Why the list of calendars could not be read, in the interface language, under the calendar
    /// field - empty when it was read.</summary>
    public string CalendarError => _calendarChoices.Error;

    public bool HasCalendarError => _calendarChoices.HasError;

    public ObservableCollection<StepViewModel> Steps { get; } = [];

    /// <summary>Translation keys of the result's significance markers ("calc.sig.&lt;key&gt;"), rendered by
    /// the view through the shared key-to-text converter (rule 15/16).</summary>
    public ObservableCollection<string> Significance { get; } = [];

    /// <summary>The output formats, each a label plus value, with a copy affordance in the view.</summary>
    public ObservableCollection<FormatRow> Formats { get; } = [];

    /// <summary>The calculator presets, filtered to this module and the current text filter (7.3). Replaced
    /// whole when the filter changes, never emptied and refilled row by row (R5-U7): a list cleared under the
    /// chosen row loses it at every keystroke, though the row still matches.</summary>
    public IReadOnlyList<PresetItemViewModel> Presets { get => _visiblePresets; private set => Set(ref _visiblePresets, value); }

    /// <summary>Whether the filter left nothing of a list that has presets - said in the list's place, as the
    /// session's list says it, so an empty well never reads as an empty catalogue.</summary>
    public bool HasNoPresetMatches => _allPresets.Count > 0 && _visiblePresets.Count == 0;

    /// <summary>Whether the list itself is shown: read, and with rows left by the search. An empty list was a
    /// thin bordered strip over the sentence that says why it is empty.</summary>
    public bool ShowsPresetRows => PresetStatus.ShowsList && _visiblePresets.Count > 0;

    /// <summary>Choose the first preset the filter left standing - the search box binds this to Enter, as the
    /// session's does.</summary>
    public System.Windows.Input.ICommand ChooseFirstPreset { get; }

    /// <summary>The preset chosen in the list. Setting it to a real item fills the builder from that preset
    /// (fill-on-select), which is now the only way a preset reaches the builder, so the list reads like the
    /// scenario list in the setup phase (GUI rule 2). A null - the list deselecting when the filter hides the
    /// chosen row - does not clear the builder, the same way the scenario list leaves its fill in place.
    /// Filling while unpacking is exempt from the by-hand-edit clear, so this does not fight itself.</summary>
    public PresetItemViewModel? SelectedPreset
    {
        get => _selectedPreset;
        set
        {
            if (Set(ref _selectedPreset, value) && value is not null)
            {
                ApplyPreset(value.Info);
            }
        }
    }

    /// <summary>Whether a preset is currently the source of the builder (its name and framing show, and it
    /// clears the moment a field is edited by hand).</summary>
    public bool HasActivePreset { get => _hasActivePreset; private set => Set(ref _hasActivePreset, value); }

    /// <summary>
    /// The note under the active preset's name, as a translation key, empty when the preset filled the
    /// builder: <c>calc.preset_needs_params</c> while a parameter has no value, <c>scenario.unsupported</c>
    /// when the preset is in a shape this window cannot represent, and since R5/6a
    /// <c>calc.preset_calendar_missing</c> or <c>calc.preset_calendar_unchecked</c> when it counts in a
    /// calendar that is not on the engine's list, or when that list could not be read. The second is a
    /// defence - the catalogue lists only what the engine accepts - and it used to read "fill in the
    /// parameters below" too, over a preset with no parameters to fill (R4-S22, owner's decision D3).
    /// </summary>
    public string ActiveNoteKey
    {
        get => _activeNoteKey;
        private set
        {
            if (Set(ref _activeNoteKey, value))
            {
                RaisePropertyChanged(nameof(HasActiveNote));
                RaisePropertyChanged(nameof(ActiveNoteText));
            }
        }
    }

    public bool HasActiveNote => _activeNoteKey.Length > 0;

    /// <summary>The note as the reader sees it: <see cref="ActiveNoteKey"/> in the interface language, filled
    /// with the calendar id a calendar note names.</summary>
    public string ActiveNoteText => _activeNoteKey.Length == 0
        ? string.Empty
        : TextFormat.Translate(Tr, _activeNoteKey, _activeNoteArgument);

    /// <summary>The active preset's localized name (data locale).</summary>
    public string ActivePresetName { get => _activePresetName; private set => Set(ref _activePresetName, value); }

    /// <summary>The active preset's "what this date tests" line (data locale).</summary>
    public string ActivePresetExplains { get => _activePresetExplains; private set => Set(ref _activePresetExplains, value); }

    /// <summary>The active preset's parameter inputs (empty for a non-parametric preset).</summary>
    public ObservableCollection<ParamInputViewModel> ParamInputs { get; } = [];

    /// <summary>Whether the active preset shows parameter inputs.</summary>
    public bool HasParamInputs { get => _hasParamInputs; private set => Set(ref _hasParamInputs, value); }

    /// <summary>Reverse analysis (7.3): the reading(s) a pasted date resolves to, both shown when ambiguous.
    /// Its own view model (R5-D9), bound as the strip's DataContext.</summary>
    public ReverseAnalysisViewModel Analysis { get; }

    public BaseKindOption SelectedBase
    {
        get => _baseKind;
        set
        {
            if (Set(ref _baseKind, value))
            {
                RaisePropertyChanged(nameof(IsSpecificBase));
                RaisePropertyChanged(nameof(ShowBaseError));
                TriggerRecompute();
            }
        }
    }

    /// <summary>Whether the "specific date" text box applies (the base is an explicit moment). Both
    /// explicit kinds use it - they differ in the ZONE the typed moment is read in, not in whether
    /// one is typed.</summary>
    public bool IsSpecificBase => _baseKind.Kind is BaseKind.Specific or BaseKind.SpecificUtc;

    /// <summary>Whether to show the base's validation message: only for a Specific base that is malformed.
    /// Shown BELOW the start-point row so it never shifts the row (mirrors the substitution At row).</summary>
    public bool ShowBaseError => IsSpecificBase && Base.HasError;

    /// <summary>The Specific-date base as a MomentField, edited through the shared MomentInput control (an
    /// ISO date box plus a calendar popup, locale-safe, rule 2). Used only when the base kind is Specific -
    /// Today/Now need no text. Editing it recomputes and drops any active preset framing (via Changed).</summary>
    public ChronoMock.App.MomentField Base { get; } = new();

    /// <summary>The calendar chosen. The picker loses its selection when the list behind it is replaced - the
    /// engine answered, or the window's language changed - which says nothing about the choice, so an empty
    /// selection is not one.</summary>
    public CalendarOption SelectedCalendar
    {
        get => _calendar;
        set
        {
            if (value is not null && Set(ref _calendar, value))
            {
                TriggerRecompute();
            }
        }
    }

    /// <summary>The zone catalogue for the start point: the host entry first, then the closed list the
    /// substitution panel offers.</summary>
    public IReadOnlyList<ZoneOption> BaseZones { get; }

    /// <summary>The session zone the start point is read in. Changing it changes which civil day "today" is,
    /// so it re-runs the calculation like any other builder edit (through the debounce, never around it).
    /// </summary>
    public ZoneOption SelectedBaseZone
    {
        get => _baseZone;
        set
        {
            if (Set(ref _baseZone, value))
            {
                TriggerRecompute();
                // A pasted number is an instant, read in this same zone - the one `--zone` names for
                // `--analyze` in the CLI too (R4-S23, owner's decision D4) - so its readings move with it.
                Analysis.Trigger();
            }
        }
    }

    /// <summary>The <c>--zone</c> argument for the current pick, or null for the host entry, which means
    /// "send nothing and let the engine read the host's zone" (untouchable rule 2: the panel still SHOWS
    /// which zone that is, it just does not pin it).</summary>
    private string? BaseZoneOffset => ZoneArgument(_baseZone);

    /// <summary>The <c>--zone</c> argument for a pick of the zone list, or null for the host entry. One rule
    /// for the builder and the reverse analysis, which read a pasted number in the same zone (R4-S23).</summary>
    internal static string? ZoneArgument(ZoneOption zone)
        => zone.IsHost ? null : ZoneLabel.OffsetFromBiasMinutes(zone.BiasMinutes);

    /// <summary>The argument list the CURRENT builder state produces - the one <see cref="RecomputeAsync"/>
    /// actually sends. Its own method so a test can read what this panel would ask for: asserting
    /// <see cref="BuildCalcArgs"/> alone proves the builder is right and says nothing about whether the
    /// view model passes it the zone the user picked, which is the half that would silently do nothing.
    /// </summary>
    internal IReadOnlyList<string> BuildCurrentArgs() => BuildCalcArgs(
        _baseKind.Kind, Base.Canonical, Steps.Select(s => s.ToArgs()), _calendar.Id, _customFormatMask,
        BaseZoneOffset);

    /// <summary>Free-text filter over the preset list - the rule every scenario list shares (<see cref="ScenarioFilter"/>).</summary>
    public string PresetFilter
    {
        get => _presetFilter;
        set
        {
            if (Set(ref _presetFilter, value))
            {
                ApplyPresetFilter();
            }
        }
    }

    public string ResultWeekday { get => _resultWeekday; private set => Set(ref _resultWeekday, value); }
    public string ResultDate { get => _resultDate; private set => Set(ref _resultDate, value); }
    public string ResultTime { get => _resultTime; private set => Set(ref _resultTime, value); }
    public string ResultZone { get => _resultZone; private set => Set(ref _resultZone, value); }
    public string MetadataLine { get => _metadataLine; private set => Set(ref _metadataLine, value); }
    public string Error { get => _error; private set => Set(ref _error, value); }
    public bool HasError { get => _hasError; private set => Set(ref _hasError, value); }

    /// <summary>The engine's own sentence beneath the translated message - the step number and the year
    /// range it names are detail no key reproduces. Empty when it would only repeat the line above it.</summary>
    public string ErrorDetail
    {
        get => _errorDetail;
        private set { if (Set(ref _errorDetail, value)) { RaisePropertyChanged(nameof(HasErrorDetail)); } }
    }

    /// <summary>True when there is a technical line worth showing under the message.</summary>
    public bool HasErrorDetail => _errorDetail.Length > 0;

    /// <summary>Whether the last evaluation failed for the one reason a control on this screen can fix:
    /// a step counts business days and no calendar is picked. It marks the calendar picker, so the
    /// sentence in the result column is not the only place the tester has to connect the two.</summary>
    public bool CalendarMissing { get => _calendarMissing; private set => Set(ref _calendarMissing, value); }

    public bool HasResult { get => _hasResult; private set => Set(ref _hasResult, value); }
    public bool HasSignificance { get => _hasSignificance; private set => Set(ref _hasSignificance, value); }

    /// <summary>Which calendar judged the weekend and holiday marks in the block above, as a sentence, or
    /// empty when no calendar was applied.
    ///
    /// It is there because those marks are a JUDGEMENT and read like a fact: the same Sunday is not a
    /// business day under the calendars we ship and is one under a calendar whose weekend falls on Friday
    /// and Saturday. The tester reads the block in the result column while the calendar picker sits in the
    /// middle one, so without this the rule that decided the line is nowhere near the line.
    ///
    /// Stated whether or not any calendar mark actually fired, because their ABSENCE is the same
    /// calendar's judgement: a date with no weekend mark has none ACCORDING TO THIS FILE.
    ///
    /// The calendar is read from the RESULT, not from the picker, so it can never name a different
    /// calendar from the one that produced the marks being shown.</summary>
    public string SignificanceCalendar
    {
        get => _significanceCalendar;
        private set
        {
            if (Set(ref _significanceCalendar, value))
            {
                RaisePropertyChanged(nameof(HasSignificanceCalendar));
            }
        }
    }

    public bool HasSignificanceCalendar => _significanceCalendar.Length > 0;

    /// <summary>An optional custom output-format mask (.NET/Java tokens, case-sensitive - M is month, m is
    /// minute), so the tester can hit the exact string the tested app's field expects (7.3). Empty means no
    /// custom-format row. Editing it recomputes but keeps any active preset (it reformats the same moment, it
    /// does not change it - unlike a builder edit, which drops the preset framing).</summary>
    public string CustomFormatMask
    {
        get => _customFormatMask;
        set
        {
            if (Set(ref _customFormatMask, value) && _computedOnce)
            {
                // Through the debounce, like every other edit. This setter predates the quiet period by
                // five days and was simply not moved onto it, so typing a ten-character mask cost ten
                // process launches - measured, not supposed. It does NOT go through TriggerRecompute,
                // because that also drops the active preset and reformatting the same moment must not.
                // It does ask, though: the custom-format row on screen answers the OLD mask until the run
                // lands, and a Copy pressed in between must wait for the new one (R4-W4).
                _result.Ask();
                _ = _recomputeDebounce.RunAsync(RecomputeAsync);
            }
        }
    }

    /// <summary>The result rendered through <see cref="CustomFormatMask"/> (the engine's <c>custom_format</c>),
    /// as a format row of its own so its Copy is the same press as every other row's. Built from the civil
    /// date, so it renders even when epoch/FILETIME are out of range. Its name is the mask that made its
    /// value, drawn as every format row's name is (R5-D81).</summary>
    public FormatRow CustomFormatRow { get; }

    /// <summary>What the last "Copy as command" did, shown on its button (R5-D81). The calculator's copy
    /// outcomes are siblings, so one copy silences another's - the clipboard holds one text.</summary>
    public CopyOutcome CommandCopy { get; } = new();

    /// <summary>Whether a custom-format result is present (a non-empty mask produced a value), gating its row.</summary>
    public bool HasCustomFormat { get => _hasCustomFormat; private set => Set(ref _hasCustomFormat, value); }

    /// <summary>Why the custom-format line may not be what the reader expects: the letter runs the engine
    /// did not recognise, which it passed through as text. Empty when the mask was fully understood.
    /// Without this the row shows raw mask letters inside something shaped like a date, and the reader's
    /// first guess is their own typo rather than an unbuilt token (rule 6).</summary>
    public string CustomFormatWarning { get => _customFormatWarning; private set => Set(ref _customFormatWarning, value); }

    /// <summary>Whether to show <see cref="CustomFormatWarning"/> beneath the custom-format row.</summary>
    public bool HasCustomFormatWarning { get => _hasCustomFormatWarning; private set => Set(ref _hasCustomFormatWarning, value); }

    /// <summary>Why a step's day is not the one that was typed: a month-folding shift landed in a
    /// shorter month, so 31 January + 1 month is 28 February. Correct and documented, and invisible in
    /// a result that shows no intermediate steps - which leaves the reader unable to tell the rule
    /// from a defect on a date they are about to act on.</summary>
    public string ClampNotice { get => _clampNotice; private set => Set(ref _clampNotice, value); }

    /// <summary>Whether to show <see cref="ClampNotice"/> beneath the result.</summary>
    public bool HasClampNotice { get => _hasClampNotice; private set => Set(ref _hasClampNotice, value); }

    /// <summary>Whether the current result can go to the substitution panel: a valid moment whose zone the
    /// substitution offers, so it transfers with its zone and never as a bare local date (rule 2).
    /// <para>
    /// It describes the LAST answer, and stays as it was while a newer one is computed, so the button does
    /// not blink off at every edit. The press itself never acts on that answer if a newer one is coming -
    /// see <see cref="RequestUseInSubstitutionAsync"/>.
    /// </para></summary>
    public bool CanUseInSubstitution { get => _canUseInSubstitution; private set => Set(ref _canUseInSubstitution, value); }

    /// <summary>Whether the result on screen answers an earlier state of the builder than the one shown -
    /// from an edit until the result of it lands (R4-W4). The result column shows that rather than pass the
    /// old date off as the answer to the new input.</summary>
    public bool IsResultStale => !_result.IsCurrent;

    /// <summary>Raised when the user sends the result to substitution: the local moment and its zone bias.
    /// The host window (which knows both modules) fills the substitution panel and switches to it.</summary>
    public event Action<string, int>? UseInSubstitutionRequested;

    /// <summary>Whether a zone bias is one the substitution panel offers (so a moment can transfer faithfully).</summary>
    public static bool CanTransferZone(int biasMinutes)
        => ChronoMock.App.TimeInputs.Zones.Any(zone => zone.BiasMinutes == biasMinutes);

    /// <summary>
    /// Send the result to the substitution panel (7.3, 6.3): the moment with its zone.
    /// <para>
    /// 🔴 The result for the builder AS IT STANDS, never the one on screen while a newer one is coming
    /// (R4-W4). Pressing the button takes focus from the field being edited, which commits the edit and
    /// only schedules its result, so the press used to send the date from before the edit - deterministic
    /// for every field that commits on leaving it. The press now waits for the answer to the current input
    /// (a recompute, well under a second) and sends that, or nothing when that answer is an error.
    /// </para>
    /// </summary>
    public async Task RequestUseInSubstitutionAsync()
    {
        // One press, one transfer. A second press while the first still waits would send the same date
        // again - the substitution panel filled and switched to twice. Kept here rather than by disabling
        // the button: its IsEnabled is bound to CanUseInSubstitution, and a value set on the control would
        // replace that binding for good.
        if (_sendingToSubstitution)
        {
            return;
        }

        _sendingToSubstitution = true;
        try
        {
            AskAgainIfTheClockMoved();
            if (await _result.WhenCurrentAsync(ActionWait) && CanUseInSubstitution)
            {
                UseInSubstitutionRequested?.Invoke(_resultMomentLocal, _resultZoneBias);
            }
        }
        finally
        {
            _sendingToSubstitution = false;
        }
    }

    /// <summary>
    /// The value a Copy press on <paramref name="row"/> should put on the clipboard: the row's value in the
    /// result for the builder as it stands (R4-W4), or null when there is none to copy - the answer is an
    /// error, or the moment falls outside that format (R4-Z3). Waits for a result being computed, like
    /// <see cref="RequestUseInSubstitutionAsync"/>, because the row on screen still shows the old one.
    /// </summary>
    public async Task<string?> CopyValueAsync(FormatRow row)
    {
        ArgumentNullException.ThrowIfNull(row);
        AskAgainIfTheClockMoved();
        return await _result.WhenCurrentAsync(ActionWait) && row.HasValue ? row.Value : null;
    }

    /// <summary>
    /// The command line a "Copy as command" press puts on the clipboard (R5-D54): the question this result
    /// answers, asked of the engine from a terminal. Built from the builder as it stands once its result is
    /// current, like <see cref="CopyValueAsync"/>, so the pasted command answers what the screen shows - and
    /// null without a result, or from an engine with no executable to name.
    /// </summary>
    public async Task<string?> CopyCommandAsync()
    {
        AskAgainIfTheClockMoved();
        return await _result.WhenCurrentAsync(ActionWait) && HasResult ? _client.CommandLine(BuildCurrentArgs()) : null;
    }

    /// <summary>
    /// Ask again when the answer on screen was computed for a clock that has moved on (R5-P13): a Today base
    /// past midnight in its zone, a Now base past the second it was read at. Nothing in the builder changes
    /// when time passes, so the answer counted as current - a "Today + 30 d" from yesterday went to the
    /// substitution panel and the clipboard as today's. Asked when the screen is shown again and before
    /// either of those, which then wait for the new answer as they wait for any other. A specific date never
    /// moves with the clock, and a screen showing no result (a scenario waiting for its parameters) has none
    /// to bring up to date.
    /// </summary>
    private void AskAgainIfTheClockMoved()
    {
        if (HasResult && _baseKind.Kind is (BaseKind.Today or BaseKind.Now) && ClockStamp() != _askedClock)
        {
            _result.Ask();
            _ = AskForTheMovedClockAsync();
        }
    }

    // Not through the debounce: the clock moving is not an edit, so there is no burst to absorb, and the
    // press that asked waits for this very answer.
    private Task AskForTheMovedClockAsync() => RecomputeAsync();

    /// <summary>What the clock contributes to the answer for the base as it stands (<see cref="AnswerClock"/>).</summary>
    private string ClockStamp() => _clock.Stamp(_baseKind.Kind, _baseZone);

    /// <summary>Add a step (defaults to shift) and wire its edits to a recompute.</summary>
    public void AddStep()
    {
        var step = new StepViewModel(StepKinds, Units, SnapTargets, NearestTargets);
        step.PropertyChanged += OnStepChanged;
        Steps.Add(step); // CollectionChanged triggers the recompute
    }

    /// <summary>Remove a step.</summary>
    public void RemoveStep(StepViewModel step)
    {
        step.PropertyChanged -= OnStepChanged;
        Steps.Remove(step); // CollectionChanged triggers the recompute
    }

    // A step's number is a name for the reader, not part of the question, so renumbering asks nothing.
    private void OnStepChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(StepViewModel.Number))
        {
            TriggerRecompute();
        }
    }

    private void NumberSteps()
    {
        for (var i = 0; i < Steps.Count; i++)
        {
            Steps[i].Number = i + 1;
        }
    }

    /// <summary>The window is closing: cancel the result and the analysis being computed, so their engine
    /// processes are stopped rather than left to finish after the window has gone (R4/13, from the review
    /// of #86). A recompute still waiting out its quiet period needs nothing - it resumes on the window's
    /// thread, which is gone by then.</summary>
    public void Abandon()
    {
        _result.Abandon();
        Analysis.Abandon();
        _calendarChoices.Abandon();
    }

    /// <summary>Compute once when the screen is first shown (never from the constructor, so building the
    /// window in a test spawns no process).</summary>
    public Task EnsureComputedAsync()
    {
        if (_computedOnce)
        {
            _calendarChoices.FollowTheDay();
            AskAgainIfTheClockMoved();
            return Task.CompletedTask;
        }

        _computedOnce = true;
        // Both catalogues at once, and the scenario list ready only when both are: a scenario that counts in
        // a calendar is judged against the engine's list, so it cannot be picked before that list is known.
        _calendarsRead = _calendarChoices.LoadAsync();
        _ = LoadPresetsAsync();
        Analysis.Start(); // the reverse-analysis strip is live from the start (its default example)
        _result.Ask();
        return RecomputeAsync();
    }

    // Another list replaced the one the picker showed: the calendar picked so far stays picked when it is
    // listed, and gives way to "no calendar" when it is not. An answer that came first names its calendar by
    // the id, so it is put on screen again now that the name is known.
    private void OnCalendarChoicesChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(CalendarChoices.Error))
        {
            RaisePropertyChanged(nameof(CalendarError));
            RaisePropertyChanged(nameof(HasCalendarError));
            return;
        }

        if (e.PropertyName != nameof(CalendarChoices.Options))
        {
            return;
        }

        var kept = _calendarChoices.Find(_calendar.Id);
        var moved = !CalendarOption.SameId(kept.Id, _calendar.Id);
        _calendar = kept;
        RaisePropertyChanged(nameof(Calendars));
        // Raised even when the option is equal to the one held: the list is new, and the picker has to find
        // its selection in it again.
        RaisePropertyChanged(nameof(SelectedCalendar));
        if (moved)
        {
            TriggerRecompute();
        }
        else
        {
            _showAgain?.Invoke();
        }
    }

    /// <summary>Where the scenario list stands - reading, failed, empty, or read with files left out.</summary>
    public CatalogueStatus PresetStatus { get; } = new();

    /// <summary>Read the shared preset catalogue through the engine, keep the presets this module offers, and
    /// show them (7.3). On first reveal, never in the constructor, so building the window in a test starts no
    /// process. A failed read says why in the list's own place, and the next reveal does not retry - the
    /// catalogue is the window's ("PresetLibrary"), which retries for whoever asks next.</summary>
    private async Task LoadPresetsAsync()
    {
        if (_presets is null)
        {
            PresetStatus.Ready(0, []);
            return;
        }

        PresetStatus.Reading();
        PresetCatalogue catalogue;
        try
        {
            catalogue = await _presets.ReadAsync();
        }
        catch (OperationCanceledException)
        {
            return; // the window is closing
        }
        catch (CalcException e)
        {
            PresetStatus.Failed(e.Message, Tr);
            return;
        }

        _allPresets = InLanguage(
            catalogue.Presets.Select(PresetInfo.From).Where(p => p.ForCalculator), LocalizationService.CurrentCulture);
        await _calendarsRead; // never throws - a list that could not be read is said, not thrown
        PresetStatus.Ready(_allPresets.Count, catalogue.Refused);
        ApplyPresetFilter();
    }

    // Ordered invariantly, like every other ordering and comparison in this project (R2-N19): a
    // current-culture sort reorders the same catalogue from one machine to the next, so a preset a
    // colleague describes as "third in the list" is not the same preset on the reader's box.
    private static List<PresetItemViewModel> InLanguage(IEnumerable<PresetInfo> presets, string culture)
        => [.. presets
            .Select(p => new PresetItemViewModel(p, culture))
            .OrderBy(p => p.DisplayName, StringComparer.InvariantCulture)];

    private void ApplyPresetFilter()
    {
        Presets = [.. _allPresets.Where(p => ScenarioFilter.Matches(p.DisplayName, p.DisplayExplains, _presetFilter))];
        RaisePropertyChanged(nameof(HasNoPresetMatches));
        RaisePropertyChanged(nameof(ShowsPresetRows));

        // The row of the preset the builder still holds is chosen again when the filter shows it again. A
        // filter that hid it took the list's selection with it (the builder keeps the preset, see
        // SelectedPreset), and without this the row came back unmarked - and a press on it filled the
        // parameters again from their defaults, over what the tester had typed. Set without applying.
        if (HasActivePreset && _selectedPreset is null
            && _visiblePresets.FirstOrDefault(p => ReferenceEquals(p.Info, _activePreset)) is { } shown)
        {
            _selectedPreset = shown;
            RaisePropertyChanged(nameof(SelectedPreset));
        }
    }

    private void TriggerRecompute()
    {
        if (!_computedOnce)
        {
            return;
        }

        // A by-hand edit means the builder is no longer "the preset", so drop its framing (rule 6).
        // Edits made while unpacking a preset are exempt.
        if (_unpacking)
        {
            // Unpacking clears and refills the builder step by step, and each of those raised a recompute.
            // ResolveActivePreset computes once at the end, which is the only result anyone sees.
            return;
        }

        ClearActivePreset();

        // Asked HERE, at the edit, not when the run starts a quarter of a second later: in between, the
        // result on screen answers the builder as it was, and an action pressed then must know (R4-W4).
        _result.Ask();
        _ = _recomputeDebounce.RunAsync(RecomputeAsync);
    }

    /// <summary>Apply a preset by filling the builder from its moment, so the result recomputes through the
    /// normal pipeline (7.3, one source of truth). A parametric preset can't be filled without values, so it
    /// shows an honest "needs parameters" note instead of a wrong date (rule 6) - its inputs are slice G4-2.</summary>
    public void ApplyPreset(PresetInfo preset)
    {
        ArgumentNullException.ThrowIfNull(preset);
        _activePreset = preset;
        PopulateParamInputs(preset);
        ResolveActivePreset();
    }

    // Build the parameter inputs for a preset (empty for a non-parametric one), seeded from the file
    // defaults, and wire each to a re-resolve so filling a value recomputes.
    private void PopulateParamInputs(PresetInfo preset)
    {
        ClearParamInputsOnly();
        var culture = LocalizationService.CurrentCulture;
        foreach (var param in preset.Parameters)
        {
            var input = new ParamInputViewModel(param, Units, culture);
            input.ValueChanged += OnParamChanged;
            ParamInputs.Add(input);
        }

        HasParamInputs = ParamInputs.Count > 0;
    }

    private void OnParamChanged(object? sender, EventArgs e) => ResolveActivePreset();

    // Gather the parameter inputs and fill the builder from the preset's moment. A missing date leaves the
    // inputs shown with the honest note and does not fill a wrong moment (rule 6).
    private void ResolveActivePreset()
    {
        if (_activePreset is not { } preset)
        {
            return;
        }

        // The result on screen answers whatever the builder held before this preset, from here on.
        _result.Ask();

        var culture = LocalizationService.CurrentCulture;

        // A scenario that counts in a calendar the engine does not list is not computed at all (R5-P12): the
        // builder used to keep whatever calendar was picked before, so a market with no calendar here counted
        // its business days in another country's, with no word anywhere. When the list itself could not be
        // read, that is what the note says - "not installed" would be a claim nobody checked.
        if (preset.Calendar is { } wanted && !_calendarChoices.Lists(wanted))
        {
            var noteKey = HasCalendarError ? "calc.preset_calendar_unchecked" : "calc.preset_calendar_missing";
            ShowWithoutResult(preset, culture, noteKey, wanted);
            return;
        }
        var values = new Dictionary<string, ParamValue>();
        foreach (var input in ParamInputs)
        {
            if (input.ToValue() is not { } value)
            {
                ShowWithoutResult(preset, culture, "calc.preset_needs_params");
                return;
            }

            values[input.Id] = value;
        }

        try
        {
            var unpacked = PresetUnpack.UnpackMoment(preset.Moment, preset.Parameters, values);
            _unpacking = true;
            try
            {
                while (Steps.Count > 0)
                {
                    RemoveStep(Steps[0]);
                }

                // A scenario defines its moment whole, zone included: a UTC instant (epoch zero, the 2038
                // boundary) is a Specific date read in UTC, and every other base is read in the host's
                // zone, the way the calculator always read it. Set on every apply, so a UTC scenario's
                // zone does not linger under the next one and quietly turn its "Today" into the UTC day.
                var isUtcInstant = unpacked.Base == BaseKind.SpecificUtc;
                SelectedBase = BaseKinds.First(b => b.Kind == (isUtcInstant ? BaseKind.Specific : unpacked.Base));
                SelectedBaseZone = isUtcInstant
                    ? BaseZones.First(z => !z.IsHost && z.BiasMinutes == 0)
                    : BaseZones.First(z => z.IsHost);
                if (unpacked.Base is BaseKind.Specific or BaseKind.SpecificUtc)
                {
                    Base.LoadCanonical(unpacked.BaseText);
                }

                foreach (var step in unpacked.Steps)
                {
                    AddUnpackedStep(step);
                }

                ApplyMarketCalendar(preset.Calendar);
            }
            finally
            {
                // The flag suppresses the live recompute while the builder is filled programmatically, so a
                // throw that left it raised would leave the builder silently dead for the rest of the
                // window's life. It is cleared on the way out whatever happens, not on the paths we listed.
                _unpacking = false;
            }
        }
        catch (Exception ex) when (ex is NotSupportedException or InvalidOperationException
                                       or KeyNotFoundException or FormatException)
        {
            // A shape the builder cannot represent - after R4/18 a defence, since the catalogue lists only
            // what the engine accepts and hands it in canonical form. PresetUnpack throws
            // NotSupportedException for it, the other three stay as defence for the builder-filling half.
            // Said as what it is, not as "fill in the parameters" (R4-S22, D3), and never a crash (M-8).
            ShowWithoutResult(preset, culture, "scenario.unsupported");
            return;
        }

        ShowActivePreset(preset, culture, noteKey: string.Empty);

        // Debounced for the same reason as the mask above: this runs again on every keystroke in a
        // parameter input, and each complete value used to spawn its own calc. The unpack itself is
        // in-memory and stays immediate - it is the process launch that is worth waiting a moment for.
        _ = _recomputeDebounce.RunAsync(RecomputeAsync);
    }

    private void ClearParamInputsOnly()
    {
        foreach (var input in ParamInputs)
        {
            input.ValueChanged -= OnParamChanged;
        }

        ParamInputs.Clear();
        HasParamInputs = false;
    }

    /// <summary>Select the calendar a regional preset implies (docs/05 3.5), so a market preset computes
    /// without the user first picking one - the calendar the engine names for the preset's market, the same
    /// one `calc --preset` and `run --preset` count in. A preset with no market leaves the calendar as it is.</summary>
    // The calendar was checked against the engine's list before the builder was filled, so it is on it.
    private void ApplyMarketCalendar(string? calendarId)
    {
        if (calendarId is not null)
        {
            SelectedCalendar = _calendarChoices.Find(calendarId);
        }
    }

    private void AddUnpackedStep(UnpackedStep spec)
    {
        var step = new StepViewModel(StepKinds, Units, SnapTargets, NearestTargets);
        step.PropertyChanged += OnStepChanged;
        step.SelectedKind = StepKinds.First(k => k.Kind == spec.Kind);
        switch (spec.Kind)
        {
            case StepKind.Shift:
                step.Sign = spec.Sign;
                step.Amount = spec.Amount;
                step.Unit = Units.FirstOrDefault(u => u.Token == spec.UnitToken) ?? step.Unit;
                break;
            case StepKind.Snap:
                step.SnapTarget = SnapTargets.FirstOrDefault(t => t.Token == spec.SnapToken) ?? step.SnapTarget;
                break;
            case StepKind.Nearest:
                step.NearestTarget = NearestTargets.FirstOrDefault(t => t.Token == spec.NearestToken) ?? step.NearestTarget;
                break;
            case StepKind.SetTime:
                step.SetTimeText = spec.SetTime;
                break;
            case StepKind.Zone:
                step.ZoneText = spec.ZoneOffset;
                break;
        }

        Steps.Add(step);
    }

    /// <summary>
    /// A preset that cannot fill the builder yet - a parameter missing, or a shape the builder cannot hold -
    /// shows its name and the "needs parameters" note over NO result (R4-S21). It used to leave the
    /// previous result standing under the new preset's name, with "Use this date" live on it. The builder
    /// is left as it was: nothing claims it is the preset's any more once the result is gone.
    /// <para>
    /// Settled, not asked: there is nothing to compute until a parameter arrives, and a run scheduled by an
    /// edit made just before choosing the preset must find nothing to do rather than land the old builder's
    /// result under this preset.
    /// </para>
    /// </summary>
    private void ShowWithoutResult(PresetInfo preset, string culture, string noteKey, string noteArgument = "")
    {
        ShowActivePreset(preset, culture, noteKey, noteArgument);
        _result.Settle();
        Answer(ClearResult);
    }

    private void ShowActivePreset(PresetInfo preset, string culture, string noteKey, string noteArgument = "")
    {
        ActivePresetName = preset.LocalizedName(culture);
        ActivePresetExplains = preset.LocalizedExplains(culture);
        _activeNoteArgument = noteArgument;
        ActiveNoteKey = noteKey;
        RaisePropertyChanged(nameof(ActiveNoteText));
        HasActivePreset = true;
    }

    private void ClearActivePreset()
    {
        HasActivePreset = false;
        ActiveNoteKey = string.Empty;
        ActivePresetName = string.Empty;
        ActivePresetExplains = string.Empty;
        _activePreset = null;
        ClearParamInputsOnly();

        // The list must stop showing a row as the source of a builder that is no longer it. A highlighted row
        // already equal to the selection cannot be re-chosen (the setter sees the same reference and does
        // nothing), so without this the reader has no way back to the preset they just edited away from.
        if (_selectedPreset is not null)
        {
            _selectedPreset = null;
            RaisePropertyChanged(nameof(SelectedPreset));
        }
    }

    /// <summary>Build the calc arguments for the current builder state (pure - unit-tested). Each step
    /// contributes its own flag pair, so the grammar is not shift-specific.
    /// <para>
    /// <paramref name="zoneOffset"/> is the SESSION zone the base is read in (<c>--zone</c>), not the
    /// <c>--to-zone</c> step that re-expresses the answer: "today" is a different day either side of
    /// midnight, so the two are different questions. Null means send nothing and let the engine use the
    /// host's zone - the calculator's behaviour before the base-zone picker existed. This is the ONE place
    /// that emits <c>--zone</c> for a calc invocation, so no caller can end up passing it twice.
    /// </para></summary>
    public static IReadOnlyList<string> BuildCalcArgs(
        BaseKind baseKind,
        string baseText,
        IEnumerable<IReadOnlyList<string>> stepArgLists,
        string? calendarId,
        string? customFormatMask = null,
        string? zoneOffset = null)
    {
        // A UTC base travels as its own flag, so the core does the conversion. Doing it here would put
        // instant arithmetic in the GUI, and the two halves could then disagree about one moment.
        var args = baseKind == BaseKind.SpecificUtc
            ? new List<string> { "--base-utc", baseText.Trim() }
            : new List<string> { "--base", baseKind switch
            {
                BaseKind.Today => "today",
                BaseKind.Now => "now",
                _ => baseText.Trim(),
            } };
        foreach (var stepArgs in stepArgLists)
        {
            args.AddRange(stepArgs);
        }

        if (calendarId is not null)
        {
            args.Add("--calendar");
            args.Add(calendarId);
        }

        // A blank mask means no custom format (an empty --format argument is a usage error), so it is only
        // appended when the tester actually typed a mask. Trimmed like the other builder fields.
        if (!string.IsNullOrWhiteSpace(customFormatMask))
        {
            args.Add("--format");
            args.Add(customFormatMask.Trim());
        }

        // Last, so the argument list a scenario produces is byte-for-byte what it produced when this flag
        // was appended at the call site - the move into here is a de-duplication, not a change of wire.
        if (!string.IsNullOrWhiteSpace(zoneOffset))
        {
            args.Add("--zone");
            args.Add(zoneOffset.Trim());
        }

        return args;
    }

    private Task RecomputeAsync() => _result.RunAsync<Action>(
        // A Specific base that is not a well-formed moment yet must not spawn a broken --base: the
        // MomentInput shows the precise inline reason, and the result is cleared rather than left stale
        // (rule 6). Today and Now carry no base text, so they always compute. The arguments are built
        // inside the run, so a throw there is answered like any other failure.
        async token =>
        {
            _calendarChoices.FollowTheDay();
            if (IsSpecificBase && !Base.IsValid)
            {
                return ClearResult;
            }

            // Kept with the answer: shown again after the language changed, it must not take the name of a
            // mask typed since.
            var mask = _customFormatMask;
            _askedClock = ClockStamp();
            var result = await _client.EvaluateAsync(BuildCurrentArgs(), token);
            return () => ApplyResult(result, mask);
        },
        Answer,
        e => Answer(() =>
        {
            if (e is CalcException calc)
            {
                ShowError(DescribeCalcError(calc.Message), DetailForCalcError(calc.Message), IsNeedsCalendar(calc.Message));
            }
            else
            {
                // Any other failure is surfaced as an honest error, never silently swallowed by this
                // fire-and-forget task (M-11, rule 6). A .NET fault, not an engine refusal, so there is no
                // second line to add.
                ShowError(e.Message, string.Empty, calendarMissing: false);
            }
        }));

    private void Answer(Action show)
    {
        _showAgain = show;
        show();
    }

    /// <summary>
    /// Everything this module keeps as finished text, again in the window's new language: the scenarios and
    /// the chosen one's framing, its parameters' names, why a list could not be read, and the answers on
    /// screen. Nothing is computed again - the answers are the same ones.
    /// </summary>
    internal void Reword()
    {
        var culture = LocalizationService.CurrentCulture;
        PresetStatus.Reword(Tr);
        _calendarChoices.Reword();
        var chosen = _selectedPreset?.Info;
        _allPresets = InLanguage(_allPresets.Select(p => p.Info), culture);
        ApplyPresetFilter();
        // The list drops its selection when its rows are replaced, so the same scenario is put back here - as
        // the field and not through the property, which would fill the builder from it again.
        _selectedPreset = _allPresets.FirstOrDefault(p => ReferenceEquals(p.Info, chosen));
        RaisePropertyChanged(nameof(SelectedPreset));
        if (HasActivePreset && _activePreset is { } preset)
        {
            ShowActivePreset(preset, culture, ActiveNoteKey, _activeNoteArgument);
        }

        foreach (var input in ParamInputs)
        {
            input.Reword(culture);
        }

        _showAgain?.Invoke();
        Analysis.Reword();
    }

    /// <summary>
    /// A failed evaluation shows the failure and NOTHING of the result before it (R4-S21). The old date,
    /// formats and metadata used to stay on screen under the error, and Copy copied them, so the screen
    /// answered a question the engine had just refused - the same honest empty state an unreadable base
    /// already got.
    /// </summary>
    private void ShowError(string message, string detail, bool calendarMissing)
    {
        ClearResult();
        Error = message;
        ErrorDetail = detail;
        HasError = true;
        CalendarMissing = calendarMissing;
    }

    /// <summary>The engine's stable key for "this step counts business days and you gave me no calendar".
    /// It travels inside the stderr sentence rather than as a field of its own, which is what the calc
    /// surface has always done (docs/08 section 10 says so in as many words), and a test in
    /// <c>crates/cli/src/calc.rs</c> holds the engine to carrying it.</summary>
    internal const string NeedsCalendarKey = "calc.needs_calendar";

    /// <summary>Whether an engine failure is the missing-calendar one. Keyed on the stable key alone, never
    /// on the prose around it, so rewording the engine's sentence cannot quietly unmark the picker.</summary>
    internal static bool IsNeedsCalendar(string message)
        => message.Contains(NeedsCalendarKey, StringComparison.Ordinal);

    /// <summary>What the tester reads when the engine refuses. The engine writes for the command line, so
    /// its sentence names a flag ("pass --calendar") that this screen has no way to pass - here the same
    /// condition is stated as the control that fixes it. Any other failure is passed through verbatim
    /// rather than smoothed into a generic apology: an untranslated sentence is worse than jargon only
    /// when it hides something, and this one still says what happened (rule 6).
    /// <para>
    /// One key, not a table, and deliberately so. The rest of the calc errors carry DATA in their text
    /// (which step, which year range) that no key alone can reproduce, so translating them properly is a
    /// structured-error change to the calc surface, not a lookup. This one needs no data: whichever step
    /// asked for business days, the answer is the same picker.
    /// </para></summary>
    /// <summary>
    /// The interface text for an engine failure. Every stable key the engine names is translated, not just
    /// the missing-calendar one: this used to hand the panel the engine's own English sentence, complete
    /// with the <c>chrono calc:</c> process prefix and the raw key in brackets, for eight cases out of nine.
    /// The mapping itself lives in <see cref="CalcErrorText"/>, which is pure and has its own tests.
    /// </summary>
    internal static string DescribeCalcError(string message) => CalcErrorText.Describe(message, Tr);

    /// <summary>
    /// The engine's own sentence, to show UNDER the translated message - or empty when the translation
    /// already is that sentence, because one line printed twice is noise rather than detail.
    /// <para>
    /// Most engine refusals name a step number or a year range that no key alone reproduces. Parsing those
    /// back out of English prose is exactly what keying on the key avoids, so the sentence is kept whole
    /// and shown as what it is: a technical line beneath a message the reader can act on.
    /// </para>
    /// </summary>
    internal static string DetailForCalcError(string message)
    {
        var detail = CalcErrorText.Detail(message);
        return string.Equals(detail, DescribeCalcError(message), StringComparison.Ordinal)
            ? string.Empty
            : detail;
    }

    /// <param name="mask">The custom format this result was asked with.</param>
    private void ApplyResult(CalcResult result, string mask)
    {
        // An answer about a date to read holds no moment and is whole all the same, so only this is asked here.
        // The parts a moment always has are asked for where the answer is read (EngineAnswer).
        if (result.Moment is not { } moment)
        {
            ShowError(Tr("calc.err.incomplete_result"), string.Empty, calendarMissing: false);
            return;
        }

        Show(ResultProjection.From(moment, Calendars, Tr, LocalizationService.CurrentCulture), mask);
    }

    /// <summary>Put a result column on screen - a computed moment's, or the empty one. One method for both,
    /// so every line the result writes is also a line the clear clears (R4-N43).</summary>
    private void Show(ResultLines lines, string mask)
    {
        HasError = false;
        Error = string.Empty;
        ErrorDetail = string.Empty;
        CalendarMissing = false;
        HasResult = lines.HasResult;
        CanUseInSubstitution = lines.CanUseInSubstitution;
        _resultMomentLocal = lines.MomentLocal;
        _resultZoneBias = lines.ZoneBias;
        ResultWeekday = lines.Weekday;
        ResultDate = lines.Date;
        ResultTime = lines.Time;
        ResultZone = lines.Zone;
        MetadataLine = lines.MetadataLine;
        Significance.Clear();
        foreach (var key in lines.SignificanceKeys)
        {
            Significance.Add(key);
        }

        HasSignificance = Significance.Count > 0;
        SignificanceCalendar = lines.SignificanceCalendar;
        ShowFormats(lines.Formats);
        CustomFormatRow.Rename(mask);
        CustomFormatRow.Show(lines.CustomFormat, lines.CustomFormat.Length > 0);
        HasCustomFormat = lines.CustomFormat.Length > 0;
        CustomFormatWarning = lines.CustomFormatWarning;
        HasCustomFormatWarning = lines.HasCustomFormatWarning;
        ClampNotice = lines.ClampNotice;
        HasClampNotice = lines.HasClampNotice;
    }

    /// <summary>
    /// Every output format of the moment, in the order the column lists them. Labels are translated
    /// (rule 15), the values are data, and format NAMES (US, PL, FILETIME, RFC 1123) are proper nouns that
    /// the Polish text keeps as they are. A null value is a moment outside what that format can hold.
    /// <para>
    /// The rows are updated in place when the same formats come back, which is every result but the first after
    /// a clear (R4-Z4), and after a language switch too: a Copy waiting for a fresh result holds its row.
    /// </para>
    /// </summary>
    private void ShowFormats(IReadOnlyList<FormatValue> fresh)
    {
        if (fresh.Count == 0)
        {
            ClearFormats();
            return;
        }

        if (!Formats.Select(row => row.LabelKey).SequenceEqual(fresh.Select(row => row.LabelKey), StringComparer.Ordinal))
        {
            ClearFormats();
            foreach (var row in fresh)
            {
                Formats.Add(new FormatRow(string.Empty, string.Empty, hasValue: false, CommandCopy.Sibling()) { LabelKey = row.LabelKey });
            }
        }

        for (var i = 0; i < fresh.Count; i++)
        {
            Formats[i].Rename(Tr(fresh[i].LabelKey));
            Formats[i].Show(fresh[i].Value ?? Tr("calc.out_of_range"), fresh[i].Value is not null);
        }
    }

    /// <summary>
    /// Clear the result column to an honest empty state: an unreadable base (the MomentInput already says
    /// why), an engine refusal, or a preset still waiting for a parameter. Nothing of the result before it
    /// may stay - see <see cref="Show"/>.
    /// </summary>
    private void ClearResult() => Show(ResultLines.Empty, string.Empty);

    /// <summary>Take the format rows off the screen. A press that is still waiting holds its row, so the
    /// row is told it has no value first - the press then copies nothing rather than a value from a result
    /// that is gone.</summary>
    private void ClearFormats()
    {
        foreach (var row in Formats)
        {
            row.Show(row.Value, hasValue: false);
        }

        Formats.Clear();
    }

    /// <summary>Resolve a translation key to text in the current language, for the composed result strings
    /// (metadata line, weekday, format labels) that the view binds as text rather than as a key.</summary>
    private static string Tr(string key) => TranslationKeyConverter.Resolve(key);

}
