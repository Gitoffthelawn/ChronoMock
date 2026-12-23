using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Text.RegularExpressions;
using ChronoMock.App;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// A script as the target of the window (ADR-15, ADR-32): which files it takes, that a plan is built for a
/// file with no program header, and that the options of a script are asked for, recorded and shown only for a
/// script.
/// </summary>
public class ScriptTargetTests
{
    private static TimeSpec AnyTime() => new()
    {
        Moment = new MomentSpec { Kind = "absolute", Local = "2038-01-19T03:14:07", TzBiasMin = 0 },
        Mode = "flow",
    };

    [Theory]
    [InlineData(@"C:\apps\app.exe", true, false, false)]
    [InlineData(@"C:\tools\run.bat", true, true, false)]
    [InlineData(@"C:\tools\RUN.CMD", true, true, false)]
    [InlineData(@"C:\tools\run.ps1", true, true, true)]
    [InlineData(@"C:\tools\run.PS1", true, true, true)]
    [InlineData(@"C:\tools\module.psm1", false, false, false)]
    [InlineData(@"C:\tools\ps1", false, false, false)]
    [InlineData(@"C:\docs\notes.txt", false, false, false)]
    [InlineData("", false, false, false)]
    [InlineData(null, false, false, false)]
    public void A_file_is_judged_by_its_name(string? path, bool startable, bool script, bool powerShell)
        => Assert.Equal(
            (startable, script, powerShell),
            (ScriptTarget.IsStartable(path), ScriptTarget.IsScript(path), ScriptTarget.IsPowerShell(path)));

    /// <summary>The core decides what starts as a script, so the names it judges by are read from its source.</summary>
    [Fact]
    public void The_window_knows_the_scripts_the_core_knows()
    {
        var known = Extensions("batch.rs", "is_batch_script").Concat(Extensions("powershell.rs", "is_powershell_script")).ToList();

        Assert.Equal(["bat", "cmd", "ps1"], known.Order(StringComparer.Ordinal));
        Assert.All(known, extension => Assert.True(ScriptTarget.IsScript(@"C:\run." + extension), extension));
    }

    private static List<string> Extensions(string file, string function)
    {
        var source = File.ReadAllText(Path.Combine(DevPaths.RepoRoot(), "crates", "mech", "src", file));
        var body = Regex.Match(source, $@"pub fn {function}\(.*?\n\}}", RegexOptions.Singleline);
        Assert.True(body.Success, $"could not find {function} in {file}");
        return [.. Regex.Matches(body.Value, @"eq_ignore_ascii_case\(""([^""]+)""\)").Select(m => m.Groups[1].Value)];
    }

    /// <summary>A script has no program header to read the bitness from, and a plan for one used to fail over
    /// it. It is started by the core of the system's own bitness, and its options go on the wire.</summary>
    [Theory]
    [InlineData(".bat")]
    [InlineData(".ps1")]
    public void A_plan_is_built_for_a_script_which_has_no_bitness(string extension)
    {
        var script = Path.Combine(Path.GetTempPath(), $"chrono-script-{Guid.NewGuid():N}{extension}");
        File.WriteAllText(script, "exit 0");
        try
        {
            var plan = SessionPlan.Build(script, AnyTime(), script: new ScriptStart(TargetSpec.PowerShellSeven, true, true));

            Assert.Equal(PeReader.Machine.X64, plan.Machine); // the tests run on a 64-bit Windows, as the window does
            Assert.Equal(AppPaths.SubstitutionCores.CoreFor(PeReader.Machine.X64), plan.CorePath);
            Assert.Contains(
                "\"powershell\":\"7\",\"allow_script\":true,\"keep_window\":true", plan.Start.ToNdjson(), StringComparison.Ordinal);

            var plain = SessionPlan.Build(script, AnyTime()).Start.Target;
            Assert.Equal((TargetSpec.PowerShellAuto, false, false), (plain.PowerShell, plain.AllowScript, plain.KeepWindow));
        }
        finally
        {
            File.Delete(script);
        }
    }

    /// <summary>A PowerShell script beside a Chromium runtime is a script, not the browser: the core starts it
    /// natively, and the window has to expect that. A batch script there stays the browser's starter.</summary>
    [Fact]
    public void A_powershell_script_beside_a_chromium_runtime_is_not_the_browser()
    {
        var dir = Directory.CreateTempSubdirectory("chrono-script-chromium");
        try
        {
            foreach (var file in new[] { "icudtl.dat", "snapshot_blob.bin" })
            {
                File.WriteAllText(Path.Combine(dir.FullName, file), string.Empty);
            }

            Assert.False(ChromiumTarget.IsChromium(Path.Combine(dir.FullName, "run.ps1")));
            Assert.True(ChromiumTarget.IsChromium(Path.Combine(dir.FullName, "run.bat")));
        }
        finally
        {
            dir.Delete(recursive: true);
        }
    }

    /// <summary>What is ticked counts only for a target it is about, so a session on a program is neither
    /// started nor recorded with an option of a script.</summary>
    [Fact]
    public void The_options_count_only_for_the_target_they_are_about()
    {
        var setup = new SessionViewModel().Setup;
        setup.Script.SelectedVersion = setup.Script.Versions[2];
        setup.Script.KeepWindow = true;

        Assert.Equal(ScriptStart.None, StartOf(@"C:\apps\app.exe"));
        Assert.Equal(new ScriptStart(TargetSpec.PowerShellAuto, false, true), StartOf(@"C:\tools\run.bat"));
        Assert.Equal(new ScriptStart(TargetSpec.PowerShellSeven, true, true), StartOf(@"C:\tools\run.ps1"));

        ScriptStart StartOf(string target)
        {
            setup.SetTarget(target);
            setup.Script.AllowBlocked = true;
            var start = setup.Current.Script;
            Assert.Equal(
                (start.PowerShell != TargetSpec.PowerShellAuto, start.Allow, start.KeepWindow),
                (setup.Script.ChoosesVersion, setup.Script.LiftsBlock, setup.Script.LeavesWindow));
            return start;
        }
    }

    /// <summary>Starting a script Windows blocks is agreed to for one script. Another file does not inherit it.</summary>
    [Fact]
    public void The_consent_to_start_a_blocked_script_does_not_pass_to_another_script()
    {
        var setup = new SessionViewModel().Setup;
        setup.SetTarget(@"C:\tools\trusted.ps1");
        setup.Script.AllowBlocked = true;
        Assert.True(setup.Current.Script.Allow);

        setup.SetTarget(@"C:\downloads\other.ps1");

        Assert.False(setup.Script.AllowBlocked);
        Assert.False(setup.Current.Script.Allow);
    }

    /// <summary>A past session on a script comes back whole, and what it was started with is what is recorded.</summary>
    [Fact]
    public void A_past_session_on_a_script_comes_back_with_its_options()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\tools\run.ps1");
        vm.Setup.Script.SelectedVersion = vm.Setup.Script.Versions[1];
        vm.Setup.Script.AllowBlocked = true;
        vm.Setup.Script.KeepWindow = true;
        var record = vm.BuildRecord();
        Assert.Equal((TargetSpec.PowerShellFive, true, true), (record.PowerShell, record.AllowScript, record.KeepWindow));

        var again = new SessionViewModel();
        again.LoadFromHistory(record);

        Assert.Equal(vm.Setup.Current.Script, again.Setup.Current.Script);
        again.LoadFromHistory(record with { PowerShell = "8", AllowScript = false, KeepWindow = false });
        Assert.Equal(ScriptStart.None, again.Setup.Current.Script);
        Assert.Same(again.Setup.Script.Versions[0], again.Setup.Script.SelectedVersion);
    }
}
