using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Runtime.InteropServices;
using ChronoMock.Tests;
using CsCheck;

namespace ChronoMock.App.Tests;

/// <summary>
/// A session shortcut as a file (ADR-35): written, read back, replaced, damaged, and offered to the window.
/// </summary>
public sealed class ShortcutFileTests : IDisposable
{
    private readonly string _folder = Directory.CreateTempSubdirectory("chrono-shortcut-").FullName;

    public void Dispose() => Directory.Delete(_folder, recursive: true);

    private string InFolder(string name) => Path.Combine(_folder, name);

    private string Program()
    {
        var program = InFolder("ChronoMock.exe");
        File.WriteAllText(program, string.Empty);
        return program;
    }

    private static readonly ShortcutLook Look = new("Starts app.exe - \u017c\u00f3\u0142w \u65e5", @"C:\tools\app.exe", AsAdministrator: false);

    /// <summary>
    /// Read by Windows Script Host, a reader that is not ours, so a writer that misplaced a field does not
    /// agree with itself and pass. In ASCII throughout: that reader takes the file's name through the code page
    /// of the computer, and on an English one opens nothing by a Polish name (measured 2026-12-24, code page 1252).
    /// </summary>
    [Fact]
    public void A_shortcut_is_written_as_windows_reads_it()
    {
        var target = new ShortcutTarget(Program(), WindowsCommandLine.Join(["--background", "run", @"C:\my tools\app.exe", "--at", "+30d"]), _folder);
        var lnk = InFolder("App.lnk");
        var look = Look with { Description = "Starts app.exe" };
        ShortcutFile.Save(lnk, target, look);

        var (program, arguments, folder, description, icon) = WpfTestHost.Invoke(() =>
        {
            dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell", throwOnError: true)!)!;
            dynamic link = shell.CreateShortcut(lnk);
            var read = ((string)link.TargetPath, (string)link.Arguments, (string)link.WorkingDirectory, (string)link.Description, (string)link.IconLocation);
            Marshal.FinalReleaseComObject(link);
            Marshal.FinalReleaseComObject(shell);
            return read;
        });

        Assert.Equal(target.Program, program, ignoreCase: true);
        Assert.Equal((target.Arguments, _folder, look.Description), (arguments, folder, description));
        Assert.Equal(look.IconFile + ",0", icon, ignoreCase: true);
        Assert.Equal([lnk, target.Program], Directory.GetFiles(_folder).Order(StringComparer.Ordinal)); // nothing left beside it
    }

    /// <summary>Letters no single code page holds together, in the name of the file and in every text in it. The
    /// line Explorer shows is looked for in the bytes, since nothing of ours reads it.</summary>
    [Fact]
    public void A_shortcut_keeps_letters_of_every_alphabet()
    {
        var target = new ShortcutTarget(Program(), "run \u017c\u00f3\u0142w-\u65e5.exe", _folder);
        var lnk = InFolder("App \u017c\u00f3\u0142w \u65e5.lnk");

        ShortcutFile.Save(lnk, target, Look);

        Assert.Equal(target, ShellShortcut.Read(lnk));
        Assert.True(File.ReadAllBytes(lnk).AsSpan().IndexOf(System.Text.Encoding.Unicode.GetBytes(Look.Description)) > 0);
    }

    /// <summary>A shortcut meant for a free place never takes one that has been filled meanwhile (rule 33).</summary>
    [Fact]
    public void A_new_shortcut_does_not_take_the_place_of_another()
    {
        var program = Program();
        var lnk = InFolder("app.lnk");
        Assert.True(ShortcutFile.TryCreate(lnk, new ShortcutTarget(program, "run first", _folder), Look));
        var before = File.ReadAllBytes(lnk);

        Assert.False(ShortcutFile.TryCreate(lnk, new ShortcutTarget(program, "run second", _folder), Look));

        Assert.Equal(before, File.ReadAllBytes(lnk));
        Assert.Equal(2, Directory.GetFiles(_folder).Length); // nothing left beside them
    }

    /// <summary>Bit 13 of LinkFlags, twenty bytes into the file ([MS-SHLLINK] 2.1.1).</summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Only_a_shortcut_from_an_administrators_window_starts_as_administrator(bool elevated)
    {
        var lnk = InFolder("app.lnk");
        ShortcutFile.Save(lnk, new ShortcutTarget(Program(), "run", _folder), Look with { AsAdministrator = elevated });

        Assert.Equal(elevated, (BitConverter.ToUInt32(File.ReadAllBytes(lnk), 20) & 0x2000) != 0);
    }

    /// <summary>The longest arguments a shortcut is given come back whole, with a variable's name left alone.</summary>
    [Fact]
    public void The_longest_arguments_are_kept_whole()
    {
        var line = WindowsCommandLine.Join(["run", "%TEMP%", new string('x', ShortcutFile.LongestArguments - 30)]);
        Assert.InRange(line.Length, ShortcutFile.LongestArguments - 30, ShortcutFile.LongestArguments);
        var lnk = InFolder("long.lnk");

        ShortcutFile.Save(lnk, new ShortcutTarget(Program(), line, _folder), Look);

        Assert.Equal(line, ShellShortcut.Read(lnk)!.Arguments);
    }

    /// <summary>A new shortcut that cannot take its place leaves the old one as it was, byte for byte, and
    /// nothing beside it (rule 33). The old one is read-only here, which refuses the replacing itself.</summary>
    [Fact]
    public void A_shortcut_that_cannot_be_replaced_stays_as_it_was()
    {
        var program = Program();
        var lnk = InFolder("app.lnk");
        ShortcutFile.Save(lnk, new ShortcutTarget(program, "run first", _folder), Look);
        var before = File.ReadAllBytes(lnk);
        File.SetAttributes(lnk, FileAttributes.ReadOnly);
        try
        {
            Assert.ThrowsAny<UnauthorizedAccessException>(() => ShortcutFile.Save(lnk, new ShortcutTarget(program, "run second", _folder), Look));

            Assert.Equal(before, File.ReadAllBytes(lnk));
            Assert.Equal(2, Directory.GetFiles(_folder).Length);
        }
        finally
        {
            File.SetAttributes(lnk, FileAttributes.Normal);
        }

        ShortcutFile.Save(lnk, new ShortcutTarget(program, "run second", _folder), Look);
        Assert.Equal("run second", ShellShortcut.Read(lnk)!.Arguments);
    }

    /// <summary>A program that is not there is one thing a shortcut must not be written for: read back, it names
    /// nothing. The other is a folder that is gone.</summary>
    [Fact]
    public void A_shortcut_that_would_start_nothing_is_not_written()
    {
        var lnk = InFolder("app.lnk");
        Assert.Throws<ShortcutNotKeptException>(() => ShortcutFile.Save(lnk, new ShortcutTarget(InFolder("gone.exe"), "run", _folder), Look));
        Assert.Empty(Directory.GetFiles(_folder));

        Assert.ThrowsAny<IOException>(
            () => ShortcutFile.Save(InFolder(@"no such folder\app.lnk"), new ShortcutTarget(Program(), "run", _folder), Look));
    }

    /// <summary>Windows fills in a variable's name in a shortcut's arguments before it starts the program, so
    /// what is read into the form has it filled in as well. One of ours never does: see the line above.</summary>
    [Fact]
    public void Arguments_are_read_as_the_program_would_get_them()
    {
        var lnk = InFolder("app.lnk");
        ShellShortcut.Write(lnk, new ShortcutTarget(Program(), "--log \"%TEMP%\\a.log\"", _folder), Look);

        Assert.Equal(Environment.ExpandEnvironmentVariables("--log \"%TEMP%\\a.log\""), ShellShortcut.Read(lnk)!.Arguments);
    }

    /// <summary>A shortcut cut short, or with bytes of it changed, is read or refused. It never takes the window
    /// down, and what is read out of it never starts anything by itself (rule 34).</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void A_damaged_shortcut_is_read_or_refused()
    {
        var lnk = InFolder("app.lnk");
        ShortcutFile.Save(lnk, new ShortcutTarget(Program(), "--background run app.exe --at +1d", _folder), Look);
        var whole = File.ReadAllBytes(lnk);
        var damaged = Gen.Frequency(
            (1, Gen.Int[0, whole.Length].Select(length => whole[..length])),
            (3, Gen.Select(Gen.Int[0, whole.Length - 1], Gen.Byte).Array[1, 6].Select(changes =>
            {
                var bytes = (byte[])whole.Clone();
                foreach (var (at, value) in changes)
                {
                    bytes[at] = value;
                }

                return bytes;
            })));

        var intake = new TargetIntake(new SessionViewModel().Setup);
        damaged.MustHold(
            bytes =>
            {
                File.WriteAllBytes(lnk, bytes);
                var offer = intake.Look(lnk);
                return offer.Answer is TargetTaken.Taken or TargetTaken.Missing or TargetTaken.NotAProgram;
            },
            bytes => Convert.ToHexString(bytes),
            cases: 120);
    }

    // ---- offered to the window -----------------------------------------------------------------------------

    /// <summary>A session shortcut fills the form with its session, and one to any other program its target - also
    /// when the copy of Chrono Mock it was made with is gone.</summary>
    [Fact]
    public async Task A_session_shortcut_fills_the_whole_form_and_starts_nothing()
    {
        var program = Program();
        var lnk = InFolder("app.lnk");
        ShortcutFile.Save(lnk, new ShortcutTarget(program, WindowsCommandLine.Join(["--background", "run", @"C:\nowhere\app.exe", "--at", "2038-01-19T03:14:07"]), _folder), Look);
        File.Delete(program);
        var planner = FakePlanner.Answering(FakePlanner.Application);
        var vm = new SessionViewModel { Planner = planner };

        Assert.Null(await vm.Commands.OfferAsync(lnk));

        Assert.Equal([@"C:\nowhere\app.exe", "--at", "2038-01-19T03:14:07"], Assert.Single(planner.Asked));
        Assert.Equal((@"C:\nowhere\app.exe", "--level \"3 and 4\""), (vm.Setup.TargetPath, vm.Setup.TargetArgs));
        Assert.Equal("setup.from_session_shortcut", vm.Setup.TargetNoteKey);
        Assert.Equal(SessionStatusKind.Idle, vm.StatusKind);
    }

    [Fact]
    public async Task A_shortcut_to_chrono_mock_itself_is_a_program_like_any_other()
    {
        var program = Program();
        var lnk = InFolder("app.lnk");
        ShortcutFile.Save(lnk, new ShortcutTarget(program, "--help", _folder), Look);
        var vm = new SessionViewModel { Planner = FakePlanner.Refusing("never asked") };

        Assert.Null(await vm.Commands.OfferAsync(lnk));

        Assert.Equal((program, "--help"), (vm.Setup.TargetPath, vm.Setup.TargetArgs));
    }
}
