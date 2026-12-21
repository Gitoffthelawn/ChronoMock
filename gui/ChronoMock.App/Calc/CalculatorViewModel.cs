using System.Collections.ObjectModel;
using System.ComponentModel;
using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>Where an expression starts (mirrors <c>calc::Base</c>): today / now / an explicit date.</summary>
public enum BaseKind
{
    Today,
    Now,
    Specific,

    /// <summary>A specific moment read in UTC rather than in the session zone. For a base whose
    /// meaning is an instant - Unix epoch zero, the 32-bit time_t limit - which must not move with
    /// the tester's zone. The conversion belongs to the core, so this kind travels to it as
    /// <c>--base-utc</c> rather than being converted here (one arithmetic, one place).
    /// <para>The unpacker's spelling of a preset's <c>absolute_utc</c>, not a choice on the screen: the
    /// picker offers three kinds, and a UTC instant is shown as <see cref="Specific"/> with the zone
    /// picker on UTC, so the one control that names zones is the one that says it.</para></summary>
    SpecificUtc,
}

/// <summary>Which kind of step a builder row is (mirrors calc's five typed steps): shift, snap, nearest,
/// set-time and zone (a fixed-offset re-expression of the same instant, <c>--to-zone</c>).</summary>
public enum StepKind
{
    Shift,
    Snap,
    Nearest,
    SetTime,
    Zone,
}

/// <summary>A base option for the dropdown: the kind plus its translation key (rule 15/16 - the view
/// renders the key, the view model stays language-agnostic).</summary>
public sealed record BaseKindOption(BaseKind Kind, string LabelKey)
{
    // Resolved label for type-to-select: a drop-down's TextSearch.TextPath points here, because the built-in
    // typeahead reads a property on the item, not the record's ToString() or the text the item template draws.
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>A step-kind option for a row's kind dropdown: the kind plus its translation key.</summary>
public sealed record StepKindOption(StepKind Kind, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>A shift unit option: the CLI token (<c>y</c>, <c>mo</c>, <c>bd</c>, ...) plus its translation key.</summary>
public sealed record UnitOption(string Token, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>A snap-target option: the CLI token (<c>som</c>/<c>eom</c>/<c>soq</c>/<c>eoq</c>/<c>soy</c>/<c>eoy</c>)
/// plus its translation key (mirrors <c>parse_snap</c>).</summary>
public sealed record SnapTargetOption(string Token, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>A nearest-target option: the CLI token (<c>nbd</c>/<c>pbd</c>/<c>next-leap-day</c>) plus its
/// translation key (mirrors <c>parse_nearest</c>). The business-day targets need a calendar (without one the
/// engine returns a calendar error) - the leap-day target is pure arithmetic and needs none.</summary>
public sealed record NearestTargetOption(string Token, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>
/// A calendar option: the id passed to <c>--calendar</c> (null = omit it) plus its label. The label is a
/// translation key for a calendar this window ships a text for, and for any other the calendar file's own
/// English name, or its id when the file names none (R5-D66) - shown as written, because a key the window
/// does not know is shown as itself (<see cref="TranslationKeyConverter.Resolve"/>).
/// </summary>
public sealed record CalendarOption(string? Id, string LabelKey)
{
    // The calendars this window has a text of its own for - the ones it ships. Texts, not a list of what
    // exists: what exists is the engine's answer (chrono calendars, R5-P12).
    private static readonly (string Id, string LabelKey)[] ShippedLabels =
    [
        ("us-banking", "calc.cal.us_banking"),
        ("us-federal", "calc.cal.us_federal"),
        ("pl", "calc.cal.pl"),
    ];

    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);

    /// <summary>No calendar - the option every list starts with.</summary>
    public static CalendarOption None { get; } = new(null, "calc.cal.none");

    /// <summary>The list before the engine has answered, and with no engine to ask (a test): no calendar,
    /// then the calendars this window ships.</summary>
    public static IReadOnlyList<CalendarOption> Shipped { get; } =
        [None, .. ShippedLabels.Select(s => new CalendarOption(s.Id, s.LabelKey))];

    /// <summary>The option for a calendar the engine listed.</summary>
    public static CalendarOption From(CatalogueCalendar calendar)
    {
        ArgumentNullException.ThrowIfNull(calendar);
        var label = ShippedLabels.Where(s => SameId(s.Id, calendar.Id)).Select(s => s.LabelKey).FirstOrDefault()
            ?? (string.IsNullOrWhiteSpace(calendar.Name?.En) ? calendar.Id : calendar.Name.En);
        return new CalendarOption(calendar.Id, label);
    }

    /// <summary>Whether two calendar ids name the same calendar - without case, the way the engine finds its
    /// file on Windows (<c>--calendar PL</c> counts in <c>pl.json</c>).</summary>
    public static bool SameId(string? a, string? b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
}

/// <summary>
/// One output-format row: its translated label and the value the engine produced, or the out-of-range
/// marker when the moment falls outside what that format can hold.
/// <para>
/// Updated in place when a new result lands, not rebuilt (R4-Z4). A rebuilt row is a new control, so a
/// refresh took keyboard focus off the Copy button it was on, and a press that waited for the fresh result
/// had no button left to answer on. <see cref="HasValue"/> is false while the row shows the marker, which
/// is a sentence about the value rather than the value, so it is not something to copy (R4-Z3).
/// </para>
/// </summary>
public sealed class FormatRow : ObservableObject
{
    private string _label;
    private string _value;
    private bool _hasValue;

    /// <param name="copy">What the row's Copy says it did. A sibling of the screen's other copy outcomes, so a
    /// copy from one row silences another's. A row made alone gets one of its own.</param>
    public FormatRow(string label, string value, bool hasValue, CopyOutcome? copy = null)
    {
        _label = label;
        _value = value;
        _hasValue = hasValue;
        Copy = copy ?? new CopyOutcome();
    }

    public string Label { get => _label; private set => Set(ref _label, value); }

    /// <summary>What the row's last copy did, shown on its Copy button (R5-D81).</summary>
    public CopyOutcome Copy { get; }

    public string Value { get => _value; private set => Set(ref _value, value); }

    /// <summary>Whether <see cref="Value"/> is a value of this format, as opposed to the marker saying there
    /// is none. Gates the row's Copy.</summary>
    public bool HasValue { get => _hasValue; private set => Set(ref _hasValue, value); }

    /// <summary>Name the row anew - the custom format's row, whose name is the mask that made its value.</summary>
    internal void Rename(string label) => Label = label;

    /// <summary>Show a new value in this row, or the marker when there is none.</summary>
    internal void Show(string value, bool hasValue)
    {
        Value = value;
        HasValue = hasValue;
    }
}

/// <summary>
/// One step in the builder. A step carries a kind (shift / snap / ...) and the fields that kind needs -
/// only the selected kind's editor is visible, and <see cref="ToArgs"/> emits that kind's calc flag. Editing
/// any field raises PropertyChanged, which the parent turns into a live recompute ("result after each step",
/// 7.3). One unified view model (not a class per kind) keeps the hand-rolled INPC style and lets the kind
/// switch in place without swapping the item in the collection.
/// </summary>
public sealed class StepViewModel : ObservableObject
{
    public static IReadOnlyList<string> Signs { get; } = ["+", "-"];

    /// <summary>Every shift unit the engine's step grammar accepts, in the order the pickers show them.
    /// Static and shared, because the substitution panel offers the same units for a moment relative to now
    /// (its own list is this one minus business days, which need a calendar a session has not got) - two
    /// hand-kept copies would drift the day a unit is added.</summary>
    public static IReadOnlyList<UnitOption> AllUnits { get; } =
    [
        new UnitOption("s", "calc.unit.seconds"),
        new UnitOption("m", "calc.unit.minutes"),
        new UnitOption("h", "calc.unit.hours"),
        new UnitOption("d", "calc.unit.days"),
        new UnitOption("w", "calc.unit.weeks"),
        new UnitOption("mo", "calc.unit.months"),
        new UnitOption("q", "calc.unit.quarters"),
        new UnitOption("y", "calc.unit.years"),
        new UnitOption("bd", "calc.unit.business_days"),
    ];

    private StepKindOption _kind;
    private string _sign = "+";
    private string _amount = "1";
    private UnitOption _unit;
    private SnapTargetOption _snapTarget;
    private NearestTargetOption _nearestTarget;
    private string _setTimeText = "23:59:59";
    private string _zoneText = "+00:00";
    private int _number;

    public StepViewModel(
        IReadOnlyList<StepKindOption> kinds,
        IReadOnlyList<UnitOption> units,
        IReadOnlyList<SnapTargetOption> snapTargets,
        IReadOnlyList<NearestTargetOption> nearestTargets)
    {
        Kinds = kinds;
        Units = units;
        SnapTargets = snapTargets;
        NearestTargets = nearestTargets;
        _kind = kinds[0];                   // shift - the common default
        _unit = units[3];                   // days
        _snapTarget = snapTargets[1];       // end-of-month
        _nearestTarget = nearestTargets[0]; // next business day
    }

    public IReadOnlyList<StepKindOption> Kinds { get; }
    public IReadOnlyList<UnitOption> Units { get; }
    public IReadOnlyList<SnapTargetOption> SnapTargets { get; }
    public IReadOnlyList<NearestTargetOption> NearestTargets { get; }

    /// <summary>The step's place in the builder, from 1, for the names a screen reader reads ("Step 2",
    /// "Remove step 2") so that five steps are not five identical stops (R5-D82). Set by the builder when
    /// the list changes and never part of the question the engine is asked.</summary>
    public int Number
    {
        get => _number;
        internal set => Set(ref _number, value);
    }

    public StepKindOption SelectedKind
    {
        get => _kind;
        set
        {
            if (Set(ref _kind, value))
            {
                RaisePropertyChanged(nameof(IsShift));
                RaisePropertyChanged(nameof(IsSnap));
                RaisePropertyChanged(nameof(IsNearest));
                RaisePropertyChanged(nameof(IsSetTime));
                RaisePropertyChanged(nameof(IsZone));
            }
        }
    }

    /// <summary>Whether the shift editor applies (the row's kind is Shift).</summary>
    public bool IsShift => _kind.Kind == StepKind.Shift;

    /// <summary>Whether the snap editor applies (the row's kind is Snap).</summary>
    public bool IsSnap => _kind.Kind == StepKind.Snap;

    /// <summary>Whether the nearest editor applies (the row's kind is Nearest).</summary>
    public bool IsNearest => _kind.Kind == StepKind.Nearest;

    /// <summary>Whether the set-time editor applies (the row's kind is SetTime).</summary>
    public bool IsSetTime => _kind.Kind == StepKind.SetTime;

    /// <summary>Whether the zone editor applies (the row's kind is Zone).</summary>
    public bool IsZone => _kind.Kind == StepKind.Zone;

    // Shift fields.
    public string Sign { get => _sign; set => Set(ref _sign, value); }
    public string Amount { get => _amount; set => Set(ref _amount, value); }
    public UnitOption Unit { get => _unit; set => Set(ref _unit, value); }

    // Snap field.
    public SnapTargetOption SnapTarget { get => _snapTarget; set => Set(ref _snapTarget, value); }

    // Nearest field.
    public NearestTargetOption NearestTarget { get => _nearestTarget; set => Set(ref _nearestTarget, value); }

    // Set-time field: a wall-clock time HH:MM:SS. Range is validated by the engine (BadSetTime), so an
    // out-of-range time surfaces as an honest result error rather than being clamped here.
    public string SetTimeText { get => _setTimeText; set => Set(ref _setTimeText, value); }

    // Zone field: a fixed offset +HH:MM for --to-zone (re-express the same instant, not the session zone).
    // The engine validates the shape, so a bad offset surfaces as an honest result error.
    public string ZoneText { get => _zoneText; set => Set(ref _zoneText, value); }

    /// <summary>The calc flag pair for this step, e.g. <c>--shift +18y</c>, <c>--snap eoq</c>,
    /// <c>--nearest nbd</c>, <c>--set-time 23:59:59</c> or <c>--to-zone +05:45</c>.</summary>
    /// <para>The mapping itself lives in <see cref="UnpackedMoment.StepArgs"/> so the builder and the
    /// substitution panel's scenario list emit identical flags for the same step - two spellings of one
    /// grammar would drift, and the drift would only show as a wrong date.</para>
    public IReadOnlyList<string> ToArgs() => UnpackedMoment.StepArgs(new UnpackedStep(
        _kind.Kind, Sign, Amount, Unit.Token, _snapTarget.Token, _nearestTarget.Token, _setTimeText, _zoneText));
}

/// <summary>A preset as the left-column list shows it (7.3): the localized name and "what this date tests"
/// subtitle, whether it needs parameters (marked - its unpack is a later slice), and the underlying
/// <see cref="PresetInfo"/> for unpacking into the builder.</summary>
public sealed class PresetItemViewModel(PresetInfo info, string culture)
{
    public PresetInfo Info { get; } = info;
    public string DisplayName { get; } = info.LocalizedName(culture);
    public string DisplayExplains { get; } = info.LocalizedExplains(culture);
    public bool IsParametric => Info.IsParametric;
}

/// <summary>One preset-parameter input in the active-preset panel (7.3, docs/04 4.2). A <c>date</c>
/// parameter is a text box (a bare date is midnight) - a <c>duration</c> is an amount plus a unit - a
/// <c>variant</c> is a choice. Seeded from the default the catalogue gives, and left EMPTY where the preset
/// gives none. The label is the parameter id as a technical name (like the format labels) - the preset
/// schema carries no localized label. Editing raises PropertyChanged so the parent re-resolves.</summary>
public sealed record VariantOption(string Token, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

public sealed partial class ParamInputViewModel : ObservableObject
{
    // The shape of a complete date as the engine writes and reads one - a date, optionally with its time,
    // the year written in full (four digits or more, a minus before the common era) - not its validity:
    // the engine judges the calendar, and its sentence shows when a full shape is no date. Generated at
    // build time like the shapes in Session/MomentParse.cs. It is anchored and has no nested repetition,
    // so a match takes time linear in the text and needs no timeout.
    [System.Text.RegularExpressions.GeneratedRegex(
        @"^-?\d{4,}-\d{2}-\d{2}(T\d{2}:\d{2}:\d{2})?$", System.Text.RegularExpressions.RegexOptions.CultureInvariant)]
    private static partial System.Text.RegularExpressions.Regex DateShape();

    private string _dateText = string.Empty;
    private string _amount = string.Empty;
    private UnitOption _unit;
    private VariantOption? _variant;

    public ParamInputViewModel(
        CatalogueParameter param, IReadOnlyList<UnitOption> units, string culture = LocalizationService.DefaultCulture)
    {
        ArgumentNullException.ThrowIfNull(param);
        ArgumentNullException.ThrowIfNull(units);
        Param = param;
        Units = units;
        IsDate = param.Type == "date";
        IsDuration = param.Type == "duration";
        IsVariant = param.Type == "variant";

        // The preset's own name for it (R4/19), in the window's language or English. The id is the last
        // resort, for a file that names none: before labels it was all the window had, and it showed
        // "trial length" above a field in every language.
        var named = PresetInfo.Localized(param.Label, culture);
        Label = string.IsNullOrWhiteSpace(named) ? param.Id.Replace('_', ' ') : named;
        VariantOptions = [.. (param.Choices ?? []).Select(c => new VariantOption(c.Label, $"calc.variant.{c.Label}"))];

        // 🔴 NOTHING INVENTED (R4-S22). A duration without a default used to show "1 day" and compute with it,
        // and a variant without one showed "day before" - values nobody entered, while the engine said the
        // parameter had no value. Now an input the preset leaves empty IS empty, and the "fill in the
        // parameters" note is true. The unit list still needs a selection, so it starts on days, harmless with
        // no amount beside it.
        var days = units.FirstOrDefault(u => u.Token == "d") ?? units[0];
        _unit = days;
        var given = param.Default;
        if (IsDate && given.ValueKind == System.Text.Json.JsonValueKind.String)
        {
            _dateText = ShownDate(given.GetString()!);
        }
        else if (IsDuration && given.ValueKind == System.Text.Json.JsonValueKind.Object)
        {
            _amount = given.GetProperty("amount").GetInt64().ToString(System.Globalization.CultureInfo.InvariantCulture);
            var token = given.GetProperty("unit").GetString();
            _unit = units.FirstOrDefault(u => u.Token == token) ?? days;
        }
        else if (IsVariant && given.ValueKind == System.Text.Json.JsonValueKind.String)
        {
            var label = given.GetString();
            _variant = VariantOptions.FirstOrDefault(v => v.Token == label);
        }
    }

    public CatalogueParameter Param { get; }
    public IReadOnlyList<UnitOption> Units { get; }
    public string Label { get; }
    public bool IsDate { get; }
    public bool IsDuration { get; }
    public bool IsVariant { get; }

    /// <summary>The choices of a variant parameter, as the catalogue lists them.</summary>
    public IReadOnlyList<VariantOption> VariantOptions { get; }

    /// <summary>Raised once for each change of the value - the date, the amount, the unit or the choice - and
    /// for nothing else (R5-WY5). The builder resolved the preset again on EVERY property this raised, and a
    /// date raises two (its text and the calendar's day), so each keystroke in a date resolved twice. A list
    /// of property names kept by the builder instead would miss the next value property in silence.</summary>
    public event EventHandler? ValueChanged;

    public string DateText
    {
        get => _dateText;
        set
        {
            if (Set(ref _dateText, value))
            {
                RaisePropertyChanged(nameof(SelectedDate));
                ValueChanged?.Invoke(this, EventArgs.Empty);
            }
        }
    }

    /// <summary>The calendar popup of the shared date input binds here, the way it does on a MomentField:
    /// a picked day writes the ISO date text, a typed valid ISO date moves the calendar. Culture-invariant
    /// either way (rule 2). Null while the text is not a date - the calendar then shows no selection
    /// rather than a guess.</summary>
    public DateTime? SelectedDate
    {
        get => DateTime.TryParseExact(
            _dateText, "yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture,
            System.Globalization.DateTimeStyles.None, out var d)
            ? d
            : null;
        set
        {
            if (value is { } picked)
            {
                DateText = picked.ToString("yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture);
            }
        }
    }

    public string Amount { get => _amount; set => SetValue(ref _amount, value); }
    public UnitOption Unit { get => _unit; set => SetValue(ref _unit, value); }
    public VariantOption? Variant { get => _variant; set => SetValue(ref _variant, value); }

    private void SetValue<T>(ref T field, T value, [System.Runtime.CompilerServices.CallerMemberName] string? name = null)
    {
        if (Set(ref field, value, name))
        {
            ValueChanged?.Invoke(this, EventArgs.Empty);
        }
    }

    /// <summary>The parameter id, used to build the value map.</summary>
    public string Id => Param.Id;

    /// <summary>The resolved value, or null while it is not there yet: a date not entered, an amount left
    /// blank, a variant not chosen, or a parameter type this build does not resolve (the catalogue lists only
    /// the types the engine builds, so that last one is a defence).</summary>
    public ParamValue? ToValue()
    {
        if (IsVariant)
        {
            return _variant is { } chosen ? new VariantValue(chosen.Token) : null;
        }

        if (IsDuration)
        {
            // Blank is "not entered yet", like a half-typed date. Anything else goes to the engine as typed,
            // so its own reason shows for an amount it cannot read.
            var amount = _amount.Trim();
            return amount.Length > 0 ? new DurationValue(amount, _unit.Token) : null;
        }

        if (IsDate)
        {
            // Only a date-shaped text is a value. The field updates on every keystroke now that it is the
            // shared date input (the calendar needs the live text), so "2026-0" on the way to a date must
            // count as not entered yet rather than reach the engine and flash an error mid-word. A full
            // shape that is no date (2026-02-31) still goes through, so the engine's own reason shows.
            var text = _dateText.Trim();
            return DateShape().IsMatch(text) ? new DateValue(text) : null;
        }

        return null;
    }

    // A default at midnight is shown as the bare date the field is made for - the same moment, the form a
    // person types. One with a time keeps it: cutting it off would move the moment without a word.
    private static string ShownDate(string iso)
        => iso.EndsWith("T00:00:00", StringComparison.Ordinal) ? iso[..^"T00:00:00".Length] : iso;
}

/// <summary>One reading of an analyzed date (7.3): its interpretation label (a key), the resolved date with
/// its weekday, and any significance markers. Built from the engine's <see cref="CalcReading"/>.</summary>
public sealed class ReadingRow
{
    public ReadingRow(CalcReading reading)
    {
        ReadingLabelKey = $"calc.reading.{reading.Reading}";
        var t = reading.Iso.IndexOf('T', StringComparison.Ordinal);
        Date = t >= 0 ? reading.Iso[..t] : reading.Iso;
        // The time the engine says this reading has to show - always for an epoch reading, for an ISO one
        // only when the pasted text wrote it. It used to be cut off with the rest of `iso` (R4-S23).
        Time = reading.Time ?? string.Empty;
        // The engine sends the weekday name in English - map it to a key so the view renders it in the
        // current language (rule 15), rather than baking an English literal into a bound string. Kept as a
        // key (not resolved here) so this row stays language-neutral and unit-testable without a WPF host.
        WeekdayKey = ResultProjection.WeekdayKey(reading.Metadata.Weekday);
        Significance = new ObservableCollection<string>(reading.Significance.Select(key => $"calc.sig.{key}"));
    }

    public string ReadingLabelKey { get; }

    /// <summary>Translation key for the weekday name, rendered via KeyToText. Paired with <see cref="Date"/>.</summary>
    public string WeekdayKey { get; }

    /// <summary>The resolved date (no time), shown next to the weekday.</summary>
    public string Date { get; }

    /// <summary>The time of day after the date, or empty when the reading has none to show.</summary>
    public string Time { get; }

    public ObservableCollection<string> Significance { get; }
}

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

        _calendar = CalendarOption.None;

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
    /// (<c>chrono calendars</c>, R5-P12) - the shipped ones until it has answered, and with no engine to ask.
    /// </summary>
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

    public CalendarOption SelectedCalendar
    {
        get => _calendar;
        set
        {
            if (Set(ref _calendar, value))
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

    // The engine's list replaced the one the picker showed: the calendar picked so far stays picked when it is
    // listed, and gives way to "no calendar" when it is not.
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

        var culture = LocalizationService.CurrentCulture;

        // Ordered invariantly, like every other ordering and comparison in this project (R2-N19): a
        // current-culture sort reorders the same catalogue from one machine to the next, so a preset a
        // colleague describes as "third in the list" is not the same preset on the reader's box.
        _allPresets = catalogue.Presets
            .Select(PresetInfo.From)
            .Where(p => p.ForCalculator)
            .Select(p => new PresetItemViewModel(p, culture))
            .OrderBy(p => p.DisplayName, StringComparer.InvariantCulture)
            .ToList();
        await _calendarsRead; // never throws - a list that could not be read is said, not thrown
        PresetStatus.Ready(_allPresets.Count, catalogue.Refused);
        ApplyPresetFilter();
    }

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
        ClearResult();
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

    private Task RecomputeAsync() => _result.RunAsync<CalcResult?>(
        // A Specific base that is not a well-formed moment yet must not spawn a broken --base: the
        // MomentInput shows the precise inline reason, and the result is cleared rather than left stale
        // (rule 6). Today and Now carry no base text, so they always compute. The arguments are built
        // inside the run, so a throw there is answered like any other failure.
        async token =>
        {
            if (IsSpecificBase && !Base.IsValid)
            {
                return null;
            }

            _askedClock = ClockStamp();
            return await _client.EvaluateAsync(BuildCurrentArgs(), token);
        },
        result =>
        {
            if (result is null)
            {
                ClearResult();
            }
            else
            {
                ApplyResult(result);
            }
        },
        e =>
        {
            if (e is CalcException calc)
            {
                ShowError(DescribeCalcError(calc.Message), DetailForCalcError(calc.Message), IsNeedsCalendar(calc.Message));
            }
            else
            {
                // Any other failure (a malformed/incomplete calc result dereferenced in ApplyResult) is
                // surfaced as an honest error, never silently swallowed by this fire-and-forget task (M-11,
                // rule 6). A .NET fault, not an engine refusal, so there is no second line to add.
                ShowError(e.Message, string.Empty, calendarMissing: false);
            }
        });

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

    private void ApplyResult(CalcResult result)
    {
        // Guard the nested non-nullable pieces too, not just Moment (M-11, tied to L-11): System.Text.Json
        // does not enforce non-nullability, so an incomplete/other-schema payload can leave Formats or
        // Metadata null and NRE below (moment.Formats.IsoDate, moment.Metadata.Weekday). Honest error instead.
        if (result.Moment is not { } moment || moment.Formats is null || moment.Metadata is null)
        {
            ShowError(Tr("calc.err.incomplete_result"), string.Empty, calendarMissing: false);
            return;
        }

        Show(ResultProjection.From(moment, Calendars, Tr));
    }

    /// <summary>Put a result column on screen - a computed moment's, or the empty one. One method for both,
    /// so every line the result writes is also a line the clear clears (R4-N43).</summary>
    private void Show(ResultLines lines)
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
        CustomFormatRow.Rename(_customFormatMask);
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
    /// The rows are updated in place when the same labels come back, which is every result but the first
    /// after a clear or a language switch (R4-Z4).
    /// </para>
    /// </summary>
    private void ShowFormats(IReadOnlyList<FormatValue> fresh)
    {
        if (fresh.Count == 0)
        {
            ClearFormats();
            return;
        }

        var labels = fresh.Select(row => Tr(row.LabelKey)).ToArray();
        if (!Formats.Select(row => row.Label).SequenceEqual(labels, StringComparer.Ordinal))
        {
            ClearFormats();
            for (var i = 0; i < fresh.Count; i++)
            {
                Formats.Add(new FormatRow(labels[i], fresh[i].Value ?? Tr("calc.out_of_range"), fresh[i].Value is not null, CommandCopy.Sibling()));
            }

            return;
        }

        for (var i = 0; i < fresh.Count; i++)
        {
            Formats[i].Show(fresh[i].Value ?? Tr("calc.out_of_range"), fresh[i].Value is not null);
        }
    }

    /// <summary>
    /// Clear the result column to an honest empty state: an unreadable base (the MomentInput already says
    /// why), an engine refusal, or a preset still waiting for a parameter. Nothing of the result before it
    /// may stay - see <see cref="Show"/>.
    /// </summary>
    private void ClearResult() => Show(ResultLines.Empty);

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
