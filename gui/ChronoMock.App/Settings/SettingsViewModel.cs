using System.ComponentModel;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;

namespace ChronoMock.App.Settings;

/// <summary>A language the window can speak, or "same as Windows" when <paramref name="Tag"/> is null. The
/// label of a language is its own name for itself, which is no translation key and so shows as written.</summary>
public sealed record LanguageOption(string? Tag, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>
/// The settings window: every choice in force the moment it is made, with no "Save" to forget. What a choice
/// means to the rest of the window is not known here - it is the keeper's to hand on, and the language's to
/// whoever holds the open windows (<c>speak</c>).
/// </summary>
/// <remarks>
/// A choice equal to its default is kept as no choice at all, so "Restore defaults" is offered exactly while
/// there is something to restore.
/// </remarks>
public sealed class SettingsViewModel : ObservableObject
{
    private readonly SettingsKeeper _keeper;
    private readonly CalendarChoices _calendars;
    private readonly Func<string?, string?> _speak;
    private string _languageRefusal = string.Empty;

    /// <param name="keeper">The settings in force.</param>
    /// <param name="calendars">The calendars to offer - a list of this window's own, so reading it here does
    /// not make a calculator nobody has opened yet compute anything.</param>
    /// <param name="speak">Changes the language of every open window to the chosen one, or to Windows' own for
    /// null. Answers why it could not, or null when it did.</param>
    internal SettingsViewModel(SettingsKeeper keeper, CalendarChoices calendars, Func<string?, string?> speak)
    {
        _keeper = keeper;
        _calendars = calendars;
        _speak = speak;
        _calendars.PropertyChanged += OnCalendarsChanged;
        _keeper.Changed += OnKeeperChanged;
        Languages =
        [
            new LanguageOption(null, "settings.language_windows"),
            .. LocalizationService.AvailableCultures()
                .Select(tag => new LanguageOption(tag, LanguageChoice.NativeName(tag)))
                .OrderBy(l => l.LabelKey, StringComparer.InvariantCulture),
        ];
        RestoreDefaults = new RelayCommand(Restore, () => !_keeper.Current.HasDefaultChoices);
    }

    /// <summary>"Same as Windows", then the languages there is a strings file for.</summary>
    public IReadOnlyList<LanguageOption> Languages { get; }

    /// <summary>The language chosen, "same as Windows" also when the file of the chosen one is gone - that is
    /// what the window then speaks. A language that cannot be read leaves the choice where it was.</summary>
    public LanguageOption SelectedLanguage
    {
        get => Languages.FirstOrDefault(l => l.Tag is not null && string.Equals(l.Tag, _keeper.Current.Language, StringComparison.OrdinalIgnoreCase))
            ?? Languages[0];
        set
        {
            if (value is null || value == SelectedLanguage)
            {
                return;
            }

            if (Speaks(value.Tag))
            {
                Keep(s => s with { Language = value.Tag });
            }
            else
            {
                RaisePropertyChanged(nameof(SelectedLanguage)); // the list goes back to the language spoken
            }
        }
    }

    /// <summary>The session zones the setup form offers.</summary>
    public IReadOnlyList<ZoneOption> Zones => TimeInputs.Zones;

    /// <summary>The zone the setup form opens with.</summary>
    public ZoneOption SelectedZone
    {
        get => Zones.FirstOrDefault(z => z.BiasMinutes == _keeper.Current.StartZoneBiasMin) ?? Zones.First(IsDefault);
        set
        {
            if (value is not null && value != SelectedZone)
            {
                Keep(s => s with { StartZoneBiasMin = IsDefault(value) ? null : value.BiasMinutes });
            }
        }
    }

    private static bool IsDefault(ZoneOption zone) => zone.BiasMinutes == 0;

    /// <summary>No calendar, then the engine's list.</summary>
    public IReadOnlyList<CalendarOption> Calendars => _calendars.Options;

    /// <summary>The calendar the calculator opens with. The list loses its selection when its rows arrive from
    /// the engine, which says nothing about the choice, so an empty selection is not one.</summary>
    public CalendarOption SelectedCalendar
    {
        get => _calendars.Find(_keeper.Current.StartCalendar);
        set
        {
            if (value is not null && value != SelectedCalendar)
            {
                Keep(s => s with { StartCalendar = value.Id });
            }
        }
    }

    /// <summary>What is wrong with the calendar: the list could not be read, or the chosen one is not on it
    /// any more. Empty when nothing is.</summary>
    public string CalendarProblem
    {
        get
        {
            if (_calendars.HasError)
            {
                return _calendars.Error;
            }

            return _keeper.Current.StartCalendar is { } chosen && !_calendars.Lists(chosen)
                ? TextFormat.Translate(TranslationKeyConverter.Resolve, "settings.calendar_missing", chosen)
                : string.Empty;
        }
    }

    public bool HasCalendarProblem => CalendarProblem.Length > 0;

    /// <summary>Whether finished sessions go to the history.</summary>
    public bool KeepsHistory
    {
        get => _keeper.Current.KeepHistory ?? true;
        set
        {
            if (value != KeepsHistory)
            {
                Keep(s => s with { KeepHistory = value ? null : false });
            }
        }
    }

    /// <summary>What failed, in the window's language: the language that could not be read, or a choice that
    /// could not be written. Empty when nothing did.</summary>
    public string Problem => _languageRefusal.Length > 0
        ? TextFormat.Translate(TranslationKeyConverter.Resolve, "settings.language_failed", _languageRefusal)
        : Said("settings.save_failed", TranslationKeyConverter.Resolve(_keeper.SaveError));

    public bool HasProblem => Problem.Length > 0;

    /// <summary>What the reader should know about the settings file: that it could not be read, until a choice
    /// has moved it aside, and then where it went. A line of its own about the sessions, while they are not
    /// saved for that reason alone.</summary>
    public string FileNote
    {
        get
        {
            var file = _keeper.SetAside.Length > 0 || _keeper.Readable
                ? Said("settings.set_aside", _keeper.SetAside)
                : TranslationKeyConverter.Resolve("settings.unreadable");
            return _keeper.IsHistoryOffUnread
                ? file + Environment.NewLine + TranslationKeyConverter.Resolve("settings.unreadable_history")
                : file;
        }
    }

    public bool HasFileNote => FileNote.Length > 0;

    /// <summary>Put every choice of this window back at its default.</summary>
    public RelayCommand RestoreDefaults { get; }

    /// <summary>Read the calendars, as the window opens.</summary>
    internal Task LoadCalendarsAsync() => _calendars.LoadAsync();

    /// <summary>The window is closing: a list still being read has nobody to show it to, and neither has what
    /// the keeper says from here on. It lives longer than this window.</summary>
    internal void Abandon()
    {
        _keeper.Changed -= OnKeeperChanged;
        _calendars.Abandon();
    }

    private void Restore()
    {
        // A language that cannot be read stays as it is, and the other choices still go back.
        if (_keeper.Current.Language is null || Speaks(null))
        {
            Keep(s => s.WithDefaultChoices());
        }
        else
        {
            Keep(s => s.WithDefaultChoices() with { Language = s.Language });
        }
    }

    /// <summary>Whether every window speaks the chosen language now. What this window keeps as text is said
    /// again in it, together with the rest.</summary>
    private bool Speaks(string? tag)
    {
        _languageRefusal = _speak(tag) ?? string.Empty;
        _calendars.Reword();
        RaiseEverything();
        return _languageRefusal.Length == 0;
    }

    private void Keep(Func<AppSettings, AppSettings> change) => _ = _keeper.ChangeAsync(change);

    private void OnKeeperChanged(object? sender, EventArgs e) => RaiseEverything();

    private void OnCalendarsChanged(object? sender, PropertyChangedEventArgs e) => RaiseEverything();

    // Six choices and what is said about them, all read from the same settings: naming which of them each
    // change touches would be a second copy of the rules above.
    private void RaiseEverything()
    {
        RaisePropertyChanged(string.Empty);
        RestoreDefaults.RaiseCanExecuteChanged();
    }

    private static string Said(string key, string detail) => detail.Length == 0
        ? string.Empty
        : TextFormat.Translate(TranslationKeyConverter.Resolve, key, detail);
}
