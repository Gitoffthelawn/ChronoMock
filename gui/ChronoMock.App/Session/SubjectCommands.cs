using System.Windows.Input;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// What a session can be about beside a program it starts (ADR-40): one that runs already, and Windows services.
/// Every one of these fills the form and nothing more (untouchable rule 7).
/// </summary>
public sealed class SubjectCommands
{
    private readonly SetupViewModel _setup;
    private readonly TargetIntake _targets;
    private readonly Func<IMachineCatalogue> _machine;
    private readonly RelayCommand[] _all;
    private IShellInteraction? _shell;

    internal SubjectCommands(SetupViewModel setup, TargetIntake targets, Func<IMachineCatalogue> machine, Func<bool> idle)
    {
        _setup = setup;
        _targets = targets;
        _machine = machine;
        var join = new RelayCommand(OnJoinRunning, idle);
        var startAnew = new RelayCommand(() => targets.Decide(() => setup.StartInstead()), idle);
        var choose = new RelayCommand(OnChooseServices, idle);
        var without = new RelayCommand(() => setup.Services.Take([]), idle);
        var alone = new RelayCommand(() => targets.Decide(setup.LeaveTarget), idle);
        (JoinRunning, StartAnew, ChooseServices, WithoutServices, ServicesAlone) = (join, startAnew, choose, without, alone);
        _all = [join, startAnew, choose, without, alone];
    }

    /// <summary>Choose a program that runs now. The session joins it instead of starting it.</summary>
    public ICommand JoinRunning { get; }

    /// <summary>Start the chosen program anew after all, instead of joining the one that runs.</summary>
    public ICommand StartAnew { get; }

    /// <summary>Choose the Windows services that go on the session's clock.</summary>
    public ICommand ChooseServices { get; }

    public ICommand WithoutServices { get; }

    /// <summary>Take the application off the form, for a session of the chosen services alone.</summary>
    public ICommand ServicesAlone { get; }

    internal void AttachShell(IShellInteraction shell) => _shell = shell;

    internal void RaiseCanExecuteChanged()
    {
        foreach (var command in _all)
        {
            command.RaiseCanExecuteChanged();
        }
    }

    private void OnJoinRunning()
    {
        var running = MachineChoices.Running(_machine());
        if (_shell?.Choose(running) == true && running.Taken<JoinedProgram>() is [var program])
        {
            _targets.Decide(() => _setup.Join(program));
        }
    }

    /// <summary>In a window that cannot restart a service the button says how to get one that can. A list that
    /// Start would refuse in the end would be work done for nothing.</summary>
    private void OnChooseServices()
    {
        if (!_setup.Services.CanChoose)
        {
            _shell?.Tell("services.needs_admin_title", "services.needs_admin");
            return;
        }

        var services = MachineChoices.Services(_machine(), _setup.Services.Chosen);
        if (_shell?.Choose(services) == true)
        {
            _setup.Services.Take(services.Taken<ChosenService>());
        }
    }
}
