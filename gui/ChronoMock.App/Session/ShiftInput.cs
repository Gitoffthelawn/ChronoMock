using ChronoMock.App.Calc;

namespace ChronoMock.App;

/// <summary>
/// A shift from now as somebody enters it: a sign, a whole number and a unit, which is what
/// <see cref="Controls.AmountUnitInput"/> binds to. Shared by the relative line of the setup form and the
/// shortcut that counts its date at each start, so both offer the same units and spell them the same way.
/// </summary>
public class ShiftInput : ObservableObject
{
    // "+ 1 day" - the commonest relative start, and the same default a fresh calculator shift step opens
    // on, so the surfaces do not disagree about what a new delta looks like.
    private string _sign = StepViewModel.Signs[0];
    private string _amount = "1";
    private UnitOption _unit = RelativeMoment.Units.First(u => u.Token == "d");

    /// <summary>The signs offered - the same pair the calculator's shift step uses.</summary>
    public IReadOnlyList<string> Signs => StepViewModel.Signs;

    /// <summary>The units offered - the calculator's, minus business days (a session has no calendar).</summary>
    public IReadOnlyList<UnitOption> Units => RelativeMoment.Units;

    public string Sign { get => _sign; set => Set(ref _sign, value); }

    public string Amount { get => _amount; set => Set(ref _amount, value); }

    public UnitOption Unit { get => _unit; set => Set(ref _unit, value); }

    /// <summary>The shift as the engine spells it (<c>+30d</c>), or null when the amount is not usable.</summary>
    internal string? Token => RelativeMoment.ShiftToken(_sign, _amount, _unit.Token);
}
