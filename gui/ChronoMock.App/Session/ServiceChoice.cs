namespace ChronoMock.App;

/// <summary>
/// The Windows services the next session takes in (ADR-40), as the setup form holds them. Nothing is stopped or
/// started from here: Start works out what has to be restarted for them and asks first
/// (<see cref="ServiceConsent"/>).
/// </summary>
public sealed class ServiceChoice : ObservableObject
{
    private readonly bool _isAdministrator;
    private IReadOnlyList<ChosenService> _chosen = [];

    /// <param name="isAdministrator">Whether this window runs as administrator, which Windows wants from
    /// whoever stops and starts a service.</param>
    internal ServiceChoice(bool isAdministrator) => _isAdministrator = isAdministrator;

    /// <summary>The services, in the order they were chosen.</summary>
    public IReadOnlyList<ChosenService> Chosen => _chosen;

    public bool HasAny => _chosen.Count > 0;

    /// <summary>Whether services can be chosen in this window. A list that Start would have to refuse is not
    /// offered.</summary>
    internal bool CanChoose => _isAdministrator;

    /// <summary>Whether services are chosen that this window cannot restart. A shortcut or a past session brings
    /// them in all the same, because leaving them out would be another session than the one asked for.</summary>
    public bool IsOutOfReach => HasAny && !_isAdministrator;

    /// <summary>The names people see, in one line.</summary>
    public string Titles => string.Join(", ", _chosen.Select(service => service.Label));

    /// <summary>Take these services in place of the ones before, each of them once.</summary>
    internal void Take(IEnumerable<ChosenService> services)
    {
        IReadOnlyList<ChosenService> taken = [.. services.DistinctBy(service => service.Name, StringComparer.OrdinalIgnoreCase)];
        if (taken.SequenceEqual(_chosen))
        {
            return;
        }

        _chosen = taken;
        RaisePropertyChanged(nameof(Chosen));
        RaisePropertyChanged(nameof(HasAny));
        RaisePropertyChanged(nameof(IsOutOfReach));
        RaisePropertyChanged(nameof(Titles));
    }
}
