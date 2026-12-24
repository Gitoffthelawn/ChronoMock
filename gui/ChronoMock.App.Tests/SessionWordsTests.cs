using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.Protocol;
using ChronoMock.Tests;
using CsCheck;

namespace ChronoMock.App.Tests;

/// <summary>
/// The words a session shortcut holds (ADR-35): what the form writes, how a line keeps the words apart, and what
/// the window reads out of its own command line. The file they are kept in is ShortcutFileTests.
/// </summary>
public sealed class SessionWordsTests
{
    // ---- the line ------------------------------------------------------------------------------------------

    [Theory]
    [InlineData("a b", "\"a b\"")]
    [InlineData("", "\"\"")]
    [InlineData("plain", "plain")]
    [InlineData(@"C:\tools\app.exe", @"C:\tools\app.exe")]
    [InlineData(@"C:\my tools\", @"""C:\my tools\\""")]
    [InlineData("say \"hi\"", @"""say \""hi\""""")]
    [InlineData("100%", "\"100\"%")]
    [InlineData("%TEMP%", "%\"TEMP\"%")]
    [InlineData("a %TEMP% b", "\"a \"%\"TEMP\"%\" b\"")]
    public void A_word_is_written_so_that_a_program_reads_it_back(string word, string written)
    {
        Assert.Equal(written, WindowsCommandLine.Join([word]));
        Assert.Equal([word], WindowsCommandLine.Split(written));
    }

    [Fact]
    public void An_empty_line_holds_no_words() => Assert.Empty(WindowsCommandLine.Split(string.Empty));

    /// <summary>Words made of what a line gets wrong: quotes, backslashes before them, blanks and the names of
    /// variables this process has.</summary>
    private static readonly Gen<string[]> Words = Gen.OneOf(
            "\"", "\\", "\\\\", "%", "%TEMP%", "%PATH%", "TEMP", " ", "\t", "a", "app.exe", "--args", "\u017c", "\u65e5", "^", "&", "|", "'")
        .Array[0, 7].Select(string.Concat).Array[0, 6];

    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Any_words_come_back_from_their_line_and_no_variable_is_filled_in() => Words.MustHold(words =>
    {
        var line = WindowsCommandLine.Join(words);
        return WindowsCommandLine.Split(line).SequenceEqual(words)
               && Environment.ExpandEnvironmentVariables(line) == line;
    });

    /// <summary>The check above can fail: the plain way to quote a word leaves a variable's name whole, and
    /// Windows then hands the program the variable's value.</summary>
    [Fact]
    public void A_variable_quoted_the_plain_way_would_be_filled_in()
        => Assert.NotEqual("\"a %TEMP% b\"", Environment.ExpandEnvironmentVariables("\"a %TEMP% b\""));

    // ---- the window's own command line ---------------------------------------------------------------------

    private const string Start = @"C:\work";

    [Theory]
    [InlineData(@"C:\app.exe")]
    [InlineData("")]
    [InlineData("--catalogue")]
    [InlineData("app.exe run")]
    [InlineData("RUN app.exe")]
    public void A_command_line_without_run_asks_for_no_session(string line)
        => Assert.Null(LaunchRequest.Parse(WindowsCommandLine.Split(line), Start));

    [Fact]
    public void A_session_is_read_with_the_windows_own_options()
    {
        var request = LaunchRequest.Parse(["--background", "--keep-script-window", "run", "tools\\app.exe", "--cwd", "data", "--args", "--cwd x"], Start)!;

        Assert.True(request.Background);
        Assert.True(request.KeepScriptWindow);
        Assert.Null(request.Unknown);
        Assert.Equal([@"C:\work\tools\app.exe", "--cwd", @"C:\work\data", "--args", "--cwd x"], request.Words);
    }

    /// <summary>The engine takes its options in any order, so the application is found wherever it stands, and what
    /// another option took is left alone.</summary>
    [Theory]
    [InlineData(@"run --at +1d tools\app.exe", @"--at +1d C:\work\tools\app.exe")]
    [InlineData(@"run --force --cwd data --mode x60 app.exe", @"--force --cwd C:\work\data --mode x60 C:\work\app.exe")]
    [InlineData(@"run --args --cwd app.exe", @"--args --cwd C:\work\app.exe")]
    [InlineData(@"run --args app.exe", @"--args app.exe")]
    [InlineData(@"run app.exe other.exe", @"C:\work\app.exe other.exe")]
    public void A_relative_application_is_read_from_the_start_folder_wherever_it_stands(string line, string words)
        => Assert.Equal(WindowsCommandLine.Split(words), LaunchRequest.Parse(WindowsCommandLine.Split(line), Start)!.Words);

    [Theory]
    [InlineData("--in-background", "--in-background run app.exe")]
    [InlineData("--dry-run", "run app.exe --dry-run")]
    [InlineData("--json", "run app.exe --args --args --json")]
    [InlineData(null, "run app.exe --args --json")]
    [InlineData(null, "run app.exe --args x --force")]
    public void An_option_this_window_does_not_take_is_named(string? unknown, string line)
        => Assert.Equal(unknown, LaunchRequest.Parse(WindowsCommandLine.Split(line), Start)!.Unknown);

    private static readonly Gen<string[]> CommandLine = Gen.OneOf(
            "run", "--background", "--keep-script-window", "--args", "--cwd", "--json", "--dry-run", "--at", "+1d", "", " ",
            "app.exe", @"\\?\", @"C:\a<b>.exe", "a\0b", ":", "|", "..\\..", "\u017c.exe")
        .Array[0, 9];

    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Any_command_line_is_read_or_left_alone_and_a_request_says_itself_again() => CommandLine.MustHold(args =>
    {
        var first = LaunchRequest.Parse(args, Start);
        if (first is null)
        {
            return !args.Contains("run") || args.TakeWhile(a => a != "run").Any(a => !a.StartsWith("--", StringComparison.Ordinal));
        }

        // Read from another folder the second time: the paths are whole by then, so it must not matter.
        var again = LaunchRequest.Parse(first.ToWords(), @"D:\elsewhere")!;
        return (again.Background, again.KeepScriptWindow) == (first.Background, first.KeepScriptWindow)
               && again.Words.SequenceEqual(first.Words);
    });

    // ---- the form as words ---------------------------------------------------------------------------------

    private static SessionSetup Setup() => new(
        @"C:\tools\app.exe", "2038-01-19T03:14:07",
        TimeInputs.Zones.First(z => z.BiasMinutes == -120), TimeInputs.Modes.First(m => m.Mode == "flow"),
        TargetArgs: "", WorkingFolder: "", ScaleDuration: false, ScaleQpc: false, ScaleWaits: false,
        KeepBackgroundTimers: false, GeckoSandboxOff: false, Force: false, ReachEmbedded: true, ReachElevated: false,
        Script: new ScriptStart(TargetSpec.PowerShellAuto, Allow: false, KeepWindow: false));

    /// <summary>The zone and the speed are always said: without them the engine takes the computer's zone and a
    /// scenario's own speed.</summary>
    [Fact]
    public void A_plain_form_says_its_date_its_zone_and_its_speed()
    {
        Assert.Equal(
            [@"C:\tools\app.exe", "--at", "2038-01-19T03:14:07", "--zone", "+02:00", "--mode", "flow"],
            SessionWords.For(Setup(), StartMoment.Fixed("2038-01-19T03:14:07")));
        Assert.Equal(["--at", "+30d"], SessionWords.For(Setup(), StartMoment.FromNow("+30d")).Skip(1).Take(2));
        Assert.Equal(["--preset", "y2038"], SessionWords.For(Setup(), StartMoment.Scenario("y2038")).Skip(1).Take(2));
    }

    /// <summary>A form with nothing left as it is in <see cref="Setup"/>.</summary>
    private static SessionSetup Everything() => new(
        @"C:\tools\job.ps1", "2030-06-01T12:00:00",
        TimeInputs.Zones.First(z => z.BiasMinutes == 300), TimeInputs.Modes.First(m => m.Rate == 60),
        TargetArgs: "--level \"3 and 4\"", WorkingFolder: @"C:\data", ScaleDuration: true, ScaleQpc: true, ScaleWaits: true,
        KeepBackgroundTimers: true, GeckoSandboxOff: true, Force: true, ReachEmbedded: false, ReachElevated: true,
        Script: new ScriptStart(TargetSpec.PowerShellSeven, Allow: true, KeepWindow: true));

    [Fact]
    public void Every_option_of_the_form_is_said()
        => Assert.Equal(
            [
                @"C:\tools\job.ps1", "--at", "+1d", "--zone", "-05:00", "--mode", "x60", "--scale-duration", "--scale-qpc",
                "--scale-waits", "--keep-background-timers", "--no-gecko-sandbox", "--force", "--no-embedded", "--elevated-embedded",
                "--allow-script", "--powershell", "7", "--cwd", @"C:\data", "--args", "--level \"3 and 4\"",
            ],
            SessionWords.For(Everything(), StartMoment.FromNow("+1d")));

    /// <summary>Each field of the form changed alone changes the words. An option added to the form and left out
    /// of them would be missing from every shortcut, and nobody would be told.</summary>
    [Fact]
    public void No_field_of_the_form_is_left_out_of_the_words()
    {
        // The date is said by the StartMoment beside the form, and the script's window by a switch of this
        // program's own, because `chrono run` has no word for it (LaunchRequest).
        Assert.Equal([nameof(SessionSetup.Moment)], Unsaid(Setup, Everything(), setup => setup));
        Assert.Equal(
            [nameof(ScriptStart.KeepWindow)],
            Unsaid(() => ScriptStart.None with { }, Everything().Script, script => Setup() with { Script = script }));

        static IEnumerable<string> Unsaid<T>(Func<T> plain, T changed, Func<T, SessionSetup> form)
            => typeof(T).GetProperties().Where(field =>
            {
                var one = plain();
                field.SetValue(one, field.GetValue(changed));
                return Said(form(one)).SequenceEqual(Said(form(plain())));
            }).Select(field => field.Name);

        static IReadOnlyList<string> Said(SessionSetup setup) => SessionWords.For(setup, StartMoment.FromNow("+1d"));
    }

    /// <summary>The words, read by the engine itself, come to the same session. Every option at once, so a flag
    /// the engine renames shows here.</summary>
    [Fact]
    [Trait("Category", "Integration")] // runs the real engine
    public async Task The_engine_reads_the_forms_words_as_the_forms_session()
    {
        var folder = Path.TrimEndingDirectorySeparator(Path.GetTempPath());
        var setup = Setup() with
        {
            TargetPath = Path.Combine(folder, "no-such-job.ps1"),
            Mode = TimeInputs.Modes.First(m => m.Rate == 60),
            TargetArgs = "one \"two words\" \"\" 100%",
            WorkingFolder = folder,
            ScaleDuration = true,
            ScaleWaits = true,
            Force = true,
            Script = new ScriptStart(TargetSpec.PowerShellFive, Allow: true, KeepWindow: true),
        };

        var plan = await AppPaths.RunPlanner.PlanAsync(
            SessionWords.For(setup, StartMoment.Fixed(setup.Moment)), TestContext.Current.CancellationToken);

        Assert.Equal((setup.TargetPath, folder), (plan.Target.Path, plan.Target.Cwd));
        Assert.Equal(["one", "two words", "", "100%"], plan.Target.Args);
        Assert.Equal((setup.Moment, -120, "multiplier", 60L), (plan.Time.Moment, plan.Time.ZoneBiasMin, plan.Time.Mode, plan.Time.Multiplier));
        Assert.Equal(
            (true, false, true, true), (plan.Time.ScaleDuration, plan.Time.ScaleQpc, plan.Time.ScaleWaits, plan.Session.Force));
        Assert.Equal(new PlannedScript(TargetSpec.PowerShellFive, AllowScript: true), plan.Target.Script);
    }

    [Theory]
    [InlineData("")]
    [InlineData("one two")]
    [InlineData("\"two words\" \"\" three")]
    public void The_arguments_field_comes_back_from_its_words(string typed)
        => Assert.Equal(typed, TargetArguments.Join(TargetArguments.Split(typed)));
}
