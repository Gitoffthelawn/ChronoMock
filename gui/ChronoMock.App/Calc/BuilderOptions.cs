using ChronoMock.App.Localization;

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
