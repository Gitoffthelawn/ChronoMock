namespace ChronoMock.App.Calc;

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
    /// <c>--nearest nbd</c>, <c>--set-time 23:59:59</c> or <c>--to-zone +05:45</c>.
    /// <para>The mapping itself lives in <see cref="UnpackedMoment.StepArgs"/> so the builder and the
    /// substitution panel's scenario list emit identical flags for the same step - two spellings of one
    /// grammar would drift, and the drift would only show as a wrong date.</para></summary>
    public IReadOnlyList<string> ToArgs() => UnpackedMoment.StepArgs(new UnpackedStep(
        _kind.Kind, Sign, Amount, Unit.Token, _snapTarget.Token, _nearestTarget.Token, _setTimeText, _zoneText));
}
