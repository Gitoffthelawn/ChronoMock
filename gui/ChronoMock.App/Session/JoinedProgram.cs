using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// A program that runs already and joins the next session instead of being started by it (ADR-40): which process
/// it is, and what the form shows of it.
/// </summary>
/// <param name="Process">The process, told from a later one that gets the same number.</param>
/// <param name="Machine">What it runs as, which picks the core.</param>
/// <param name="Path">Its file, or its name alone when Windows does not say where the file is.</param>
public sealed record JoinedProgram(RunningTarget Process, PeReader.Machine Machine, string Path)
{
    /// <summary>The number its process has, for the line that says which one is meant.</summary>
    public uint Pid => Process.Pid;

    internal static JoinedProgram Of(RunningProgram program) => new(
        program.Target(),
        program.Bitness switch
        {
            "x64" => PeReader.Machine.X64,
            "x86" => PeReader.Machine.X86,
            _ => PeReader.Machine.Unknown,
        },
        string.IsNullOrEmpty(program.Path) ? program.Name : program.Path);
}
