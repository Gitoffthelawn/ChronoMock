using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>How a session starts a script, as it was asked for (ADR-32). <see cref="None"/> for a program.</summary>
/// <param name="PowerShell">The wire word for the PowerShell that runs a <c>.ps1</c>.</param>
/// <param name="Allow">Start a script that Windows does not let run.</param>
/// <param name="KeepWindow">Leave the script's window open once the script has ended.</param>
internal sealed record ScriptStart(string PowerShell, bool Allow, bool KeepWindow)
{
    internal static ScriptStart None { get; } = new(TargetSpec.PowerShellAuto, Allow: false, KeepWindow: false);
}

/// <summary>One choice of the PowerShell a script runs in, named by a translation key.</summary>
public sealed record PowerShellOption(string LabelKey, string Wire)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>
/// The part of the setup form that is about a script. It is on the screen only while the target is one, and
/// what it holds counts only then, so a session on a program never carries, records or shows an option of a
/// script (rule 6).
/// </summary>
public sealed class ScriptOptions : ObservableObject
{
    private string? _targetPath;
    private PowerShellOption _selected = Choices[0];
    private bool _allow;
    private bool _keepWindow;

    /// <summary>The versions on offer, the automatic choice first. A closed list, like the modes.</summary>
    private static IReadOnlyList<PowerShellOption> Choices { get; } =
    [
        new("powershell.auto", TargetSpec.PowerShellAuto),
        new("powershell.five", TargetSpec.PowerShellFive),
        new("powershell.seven", TargetSpec.PowerShellSeven),
    ];

    public IReadOnlyList<PowerShellOption> Versions => Choices;

    /// <summary>Whether the target is a script of either kind.</summary>
    public bool IsScript => ScriptTarget.IsScript(_targetPath);

    /// <summary>Whether the target is a PowerShell script, which has two options of its own.</summary>
    public bool IsPowerShell => ScriptTarget.IsPowerShell(_targetPath);

    /// <summary>Which PowerShell runs the script. Maps to the wire <c>target.powershell</c>. A null write is
    /// the list being rebuilt, never a choice.</summary>
    public PowerShellOption SelectedVersion
    {
        get => _selected;
        set { if (value is not null && Set(ref _selected, value)) { RaisePropertyChanged(nameof(ChoosesVersion)); } }
    }

    /// <summary>Start the script even when Windows does not let it run, for this session only. Off by default,
    /// and off again when another file is chosen: the tick is about the script it was given for. Maps to the
    /// wire <c>target.allow_script</c>.</summary>
    public bool AllowBlocked
    {
        get => _allow;
        set { if (Set(ref _allow, value)) { RaisePropertyChanged(nameof(LiftsBlock)); } }
    }

    /// <summary>Leave the script's window open once the script has ended, so what it wrote can be read. The
    /// session then lasts until that window is closed. Maps to the wire <c>target.keep_window</c>.</summary>
    public bool KeepWindow
    {
        get => _keepWindow;
        set { if (Set(ref _keepWindow, value)) { RaisePropertyChanged(nameof(LeavesWindow)); } }
    }

    /// <summary>The chips of the folded header: an option shows there only while it is on and counts.</summary>
    public bool ChoosesVersion => IsPowerShell && _selected != Choices[0];

    /// <summary>See <see cref="ChoosesVersion"/>.</summary>
    public bool LiftsBlock => IsPowerShell && _allow;

    /// <summary>See <see cref="ChoosesVersion"/>.</summary>
    public bool LeavesWindow => IsScript && _keepWindow;

    /// <summary>What Start asks for: the options that count for this target.</summary>
    internal ScriptStart Start => new(
        ChoosesVersion ? _selected.Wire : TargetSpec.PowerShellAuto, LiftsBlock, LeavesWindow);

    /// <summary>The target changed, so which options are offered may have too.</summary>
    internal void Follow(string? targetPath)
    {
        _targetPath = targetPath;
        AllowBlocked = false;
        foreach (var name in new[] { nameof(IsScript), nameof(IsPowerShell), nameof(ChoosesVersion), nameof(LiftsBlock), nameof(LeavesWindow) })
        {
            RaisePropertyChanged(name);
        }
    }

    /// <summary>Fill the options of a past session in. A version this window does not know reads as the
    /// automatic choice, which the list then shows.</summary>
    internal void Load(SessionRecord record)
    {
        SelectedVersion = Choices.FirstOrDefault(choice => choice.Wire == record.PowerShell) ?? Choices[0];
        AllowBlocked = record.AllowScript;
        KeepWindow = record.KeepWindow;
    }
}
