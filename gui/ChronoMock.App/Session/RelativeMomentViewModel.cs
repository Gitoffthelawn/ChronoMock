namespace ChronoMock.App;

/// <summary>
/// The "relative to now" line under the moment field: a sign, an amount and a unit, plus the one action
/// that turns them into the moment above. The panel's equivalent of <c>chrono run --at +30d</c>.
///
/// <para>
/// Its own view model rather than four more properties on <see cref="SetupViewModel"/>: a sign, an amount and
/// a unit are one line of the form with one error of its own, and the form only needs the moment they give.
/// </para>
/// </summary>
public sealed class RelativeMomentViewModel : ShiftInput
{
    private readonly MomentRequests _requests;
    private string _errorKey = string.Empty;

    /// <param name="requests">What fills the moment field the At row edits, shared with the scenario list,
    /// so an answer from this line and one from a scenario can never overwrite whichever was asked later
    /// (R4-S25). It also carries the session zone, read at the moment of use, so changing the zone changes
    /// what "now plus one day" means with no wiring between the two.</param>
    internal RelativeMomentViewModel(MomentRequests requests)
    {
        _requests = requests ?? throw new ArgumentNullException(nameof(requests));
    }

    /// <summary>Why the last attempt did not fill the field, or empty when it did.</summary>
    public string ErrorKey
    {
        get => _errorKey;
        private set
        {
            if (Set(ref _errorKey, value))
            {
                RaisePropertyChanged(nameof(HasError));
            }
        }
    }

    public bool HasError => !string.IsNullOrEmpty(_errorKey);

    /// <summary>The arguments this line would send, or null when the amount is not usable - the one place
    /// the controls become a question. <see cref="ApplyAsync"/> sends exactly this, so a test reading it
    /// reads what the panel asks, not a rebuild of it: a test over
    /// <see cref="RelativeMoment.BuildArgs"/> alone would pass over controls bound to nothing.</summary>
    internal IReadOnlyList<string>? CurrentArgs()
        => Token is { } token ? RelativeMoment.BuildArgs(token, _requests.ZoneBias) : null;

    /// <summary>
    /// Fill the moment field with now, shifted by this delta. The arithmetic belongs to the engine (months,
    /// quarters and years fold onto the civil date), and the session zone travels with the question, because
    /// "now plus one day" is a different civil date read from another zone (untouchable rule 2). An answer
    /// that comes after the field was typed in, or after a scenario was chosen, fills nothing (R4-S25).
    /// </summary>
    public async Task ApplyAsync()
    {
        ErrorKey = string.Empty;

        var args = CurrentArgs();
        if (args is null)
        {
            ErrorKey = "moment.relative_bad_amount";
            return;
        }

        if (await _requests.FillRelativeAsync(args) is { } errorKey)
        {
            ErrorKey = errorKey;
        }
    }
}
