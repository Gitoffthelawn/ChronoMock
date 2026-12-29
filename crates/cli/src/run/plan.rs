//! `chrono run --dry-run`: what the session would be, worked out without starting anything.
//!
//! The tool's ordinary act is to launch someone else's application and inject a library into it.
//! There was no way to see what that session would be without performing it, and for a preset there
//! still is no other way to learn which date it lands on - `trial-first-day-after` counts from the
//! target's own file date, so the answer is not in the command line.
//!
//! Everything here is read off values that were already decided: the `TimeSpec` that would have gone
//! on the wire, the `TimeOrigin` the resolver produced beside it, and the same two functions the core
//! itself uses to pick a mechanism and to fingerprint a target. Nothing is resolved a second time,
//! because a second resolution is free to disagree with the one that would have run.
//!
//! What it refuses to claim is as much of the point as what it prints. A dry run has no verdict and
//! says so. It names the core that would run, chosen from the target's file the way the run chooses it
//! (`core_choice`), and leaves the last word on bitness to that core, which asks the started process.
//!
//! Where it does answer, the answer is measured. The first draft of this file assumed Windows would
//! resolve a bare target name through PATH and so declined to judge one. It does not: the target
//! goes to `CreateProcessW` as `lpApplicationName`, which never searches PATH, and the canary in
//! `tests/dry_run.rs` failed on `cmd.exe` until this said so.

use std::path::{Path, PathBuf};

use chrono_mech::services::{self, Member, Why};
use chrono_proto::{PowerShellChoice, TargetSpec, TimeModeKind, TimeSpec};

use super::args::{target_spec_for, RunArgs};
use super::core_choice::CoreChoice;
use super::moment::TimeOrigin;
use crate::cdp;
use crate::cli::Bitness;
use crate::output::{diag, out, outln};
use crate::policy_session::value_name_for;
use crate::powershell::{ChosenBy, Host, Refusal};
use crate::describe::describe_warning;
use crate::fingerprint::detect_runtime_warnings;
use crate::report::mode_label;
use crate::zone::format_bias;

pub(crate) const PLAN_SCHEMA: &str = "chronomock.plan/1";

/// Width of the label column in the human plan. One place, so the block stays a block.
const LABEL: usize = 12;

/// What the filesystem says about the target, and nothing beyond it.
///
/// The states follow the way each mechanism actually resolves a target, which was measured rather
/// than assumed - the first draft of this file had it backwards.
///
/// The native mechanism hands the target to `CreateProcessW` as `lpApplicationName`, and Microsoft
/// documents that parameter as resolving against the current drive and directory only: "The function
/// will not use the search path. This parameter must include the file name extension - no default
/// extension is assumed."
/// (<https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw>)
/// Measured to match on this machine: `chrono run notepad` exits 2 with `target.launch_failed`,
/// though notepad.exe is on PATH twice over. So a name that is not a file here is not a file for the
/// session either, whether or not it looks like a path.
///
/// The Chromium path is the one exception, and only for a bare name. It launches through Rust's
/// `Command`, which is documented to search PATH in an OS-defined way when the program is not an
/// absolute path, so a bare name there is a question this cannot answer and does not try to.
#[derive(Debug, PartialEq, Eq)]
enum TargetPath {
    /// A file is there, at the absolute path the session would use.
    Found(PathBuf),
    /// A file is there, and Windows will not start it: its header is missing, cut short or a
    /// library's, and it is not a script. Measured: the real run exits 2 with `CreateProcessW`
    /// failing on a text file, an empty `.exe`, two bytes of `MZ` and this tool's own hook library,
    /// while this plan used to call all four sound and exit 0.
    NotAProgram(PathBuf),
    /// No file of that name, and the mechanism that would run it does not search anywhere else.
    Missing,
    /// A bare name on the Chromium path, which resolves it through PATH itself.
    Unchecked,
    /// There is no target: the session is of Windows services alone (ADR-40).
    ServicesAlone,
}

impl TargetPath {
    /// The stable token the machine surface carries.
    fn key(&self) -> &'static str {
        match self {
            TargetPath::Found(_) => "found",
            TargetPath::NotAProgram(_) => "not_a_program",
            TargetPath::Missing => "missing",
            TargetPath::Unchecked => "unchecked",
            TargetPath::ServicesAlone => "none",
        }
    }
}

/// Whether the target names a directory as well as a file, which decides nothing about existence and
/// everything about who resolves it.
fn is_bare_name(target: &str) -> bool {
    !target.contains('\\') && !target.contains('/')
}

/// Look at the target without touching it. `chromium` is the mechanism the core would choose, which
/// is what decides who resolves the name.
fn inspect_target(target: &str, chromium: bool) -> TargetPath {
    let path = Path::new(target);
    if path.is_file() {
        // The absolute path, so the plan names the file the session would open rather than whatever
        // the shell's current directory made of it.
        let canonical = readable(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        return if windows_would_start(path) { TargetPath::Found(canonical) } else { TargetPath::NotAProgram(canonical) };
    }
    if chromium && is_bare_name(target) {
        TargetPath::Unchecked
    } else {
        TargetPath::Missing
    }
}

/// Whether the session can start this file: a program's PE image, or a script, which is started through
/// its interpreter (`chrono_mech::is_batch_script` and `is_powershell_script`, the same tests the launch
/// makes). A file that could not be read gets the benefit of the doubt - the plan does not
/// know, so it does not refuse (untouchable rule 4).
///
/// Only WHETHER it is a program, never its bitness - see `mechanism_text` for why the header's
/// machine field is not trusted here.
fn windows_would_start(path: &Path) -> bool {
    chrono_mech::is_batch_script(path) || chrono_mech::is_powershell_script(path) || crate::pe::is_pe_image(path) != Some(false)
}

/// The canonical path without the extended-length prefix Windows answers `canonicalize` with. That
/// prefix is correct and unreadable, and this line is read by a person first - `\\?\C:\app.exe` names
/// the same file as `C:\app.exe`.
///
/// Only a plain drive path is unwrapped. The same prefix also introduces a UNC path as `\\?\UNC\host\
/// share`, where dropping four characters would leave a path that names nothing, so that one is left
/// exactly as Windows gave it.
fn readable(path: PathBuf) -> PathBuf {
    let Some(rest) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) else {
        return path;
    };
    let mut chars = rest.chars();
    let drive_path = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), Some('\\')) if letter.is_ascii_alphabetic()
    );
    if drive_path { PathBuf::from(rest) } else { path }
}

/// A path that is there, as the plan shows it: absolute and in one spelling, like the target above it.
fn shown(path: &Path) -> String {
    readable(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())).display().to_string()
}

/// Everything a dry run says, held by reference to the values that decided it.
struct Plan<'a> {
    ra: &'a RunArgs,
    spec: &'a TimeSpec,
    origin: &'a TimeOrigin,
    target: TargetPath,
    /// The program a Squirrel starter would start, which the core starts in the target's place
    /// (`crate::squirrel`), when the target is one.
    program: Option<PathBuf>,
    /// Whether the core would take the Chromium path, from the same function the core calls (ADR-9),
    /// asked about the program the core would start.
    chromium: bool,
    /// The PowerShell the target would run in, when it is a PowerShell script (ADR-32), and why it would
    /// not be started, from the functions the core calls.
    script: Option<Host>,
    refusal: Option<Refusal>,
    /// The core that would run the session, chosen as the run chooses it.
    core: CoreChoice,
    /// The services the session would restart, or the exit code and the words of a run that would not
    /// start for them. `None` without `--service`.
    services: PlannedServices,
    /// The warning keys the core would emit for this target and these flags, from the same detector.
    warning_keys: Vec<String>,
    /// The zone the session would actually run in, whether or not `--zone` named it.
    zone_bias_min: i32,
}

/// The warnings the core would give before the launch, from the functions it calls, about the program it
/// would start: what that program's file says, that it is started in place of a Squirrel starter, and for
/// a native session what the session does about the Gecko sandbox (ADR-28) and whether a Gecko launcher
/// would leave a session with administrator rights (ADR-31). The core runs under this process's token, so
/// whether the session would have those rights is asked of this process. A Chromium session sets no
/// variables of the target's, so `--no-gecko-sandbox` does nothing there and the plan says so among the
/// session's lines instead.
fn plan_warnings(ra: &RunArgs, spec: &TimeSpec, program: &Path, starter_skipped: bool, chromium: bool) -> Vec<String> {
    let mut keys = detect_runtime_warnings(program, ra.scale_qpc);
    keys.extend(crate::powershell::warning(program, spec.scale_duration, spec.scale_waits).map(str::to_string));
    if starter_skipped {
        keys.push(crate::squirrel::KEY_STARTER_SKIPPED.to_string());
    }
    if !chromium {
        let gecko = crate::gecko::warning(program, ra.gecko_sandbox, crate::gecko::pages_unsandboxed_by_tester());
        keys.extend(gecko.map(str::to_string));
        let elevated = chrono_mech::process_elevated(std::process::id()) == Some(true);
        if crate::gecko::restarts_without_admin(program, &ra.args, elevated) {
            keys.push(crate::gecko::KEY_RESTARTS_WITHOUT_ADMIN.to_string());
        }
    }
    keys
}

/// The path of the file a session would start: the program behind a Squirrel starter, else the target.
fn started<'p>(target: &'p str, program: Option<&'p Path>) -> &'p str {
    program.and_then(Path::to_str).unwrap_or(target)
}

impl<'a> Plan<'a> {
    /// The plan for a command line, from the same pure functions the core calls, so it names the program
    /// and the mechanism the core would choose and not ones worked out a second way (ADR-9). Whether a run
    /// could start is asked of the file the core would start, so a starter whose newest version holds a
    /// file Windows will not start is planned as the failed launch the run would be.
    fn new(ra: &'a RunArgs, spec: &'a TimeSpec, origin: &'a TimeOrigin, zone_bias_min: i32) -> Plan<'a> {
        let program = if ra.running.is_none() { crate::squirrel::program_behind(Path::new(&ra.target)) } else { None };
        let runs = started(&ra.target, program.as_deref());
        let chromium = cdp::is_chromium_target(runs);
        // An executable that cannot be located has no other core beside it, and the run itself stops
        // there (exit 3), so the plan just names this one.
        let own_exe = crate::own_path::own_exe().unwrap_or_default();
        let launch = TargetSpec { path: runs.to_string(), ..target_spec_for(ra) };
        let script = crate::powershell::host(&launch);
        let core = match ra.running {
            Some(running) => super::core_choice::choose_for_running(&own_exe, running.pid),
            None => super::core_choice::choose(&own_exe, &crate::powershell::image_of(&launch, script.as_ref()), chromium),
        };
        let (core, services) = planned_services(ra, &own_exe, core, chromium);
        let alone = runs.is_empty();
        Plan {
            ra,
            spec,
            origin,
            target: if alone { TargetPath::ServicesAlone } else { inspect_target(runs, chromium) },
            warning_keys: if alone { Vec::new() } else { plan_warnings(ra, spec, Path::new(runs), program.is_some(), chromium) },
            refusal: crate::powershell::refusal(&launch),
            core,
            services,
            script,
            program,
            chromium,
            zone_bias_min,
        }
    }

    /// The path of the file the session would start.
    fn runs(&self) -> &str {
        started(&self.ra.target, self.program.as_deref())
    }
}

type PlannedServices = Option<Result<services::Plan, super::services::Refused>>;

/// The services the run would restart, with the core that would lead it.
fn planned_services(ra: &RunArgs, own_exe: &Path, core: CoreChoice, chromium: bool) -> (CoreChoice, PlannedServices) {
    if ra.services.is_empty() {
        return (core, None);
    }
    match super::services::work_out(ra, own_exe, core.clone(), chromium) {
        Ok(worked) => (worked.core, Some(Ok(worked.plan))),
        Err(why) => (core, Some(Err(why))),
    }
}

/// Print the plan and start nothing. Exit 0, except for a path that definitely leads to no file, to a
/// file Windows will not start, to a script its launch would refuse, or for services that cannot be in one
/// session, which exits 2 - the code a real run gives for the same fact (docs/08 section 8).
pub(super) fn dry_run(ra: &RunArgs, spec: &TimeSpec, origin: &TimeOrigin, now_bias: i32) -> i32 {
    let plan = Plan::new(ra, spec, origin, ra.zone_bias_min.unwrap_or(now_bias));

    if ra.json {
        outln!("{}", render_json(&plan));
    } else {
        out!("{}", render_plan(&plan));
    }

    if let Some(Err(refused)) = &plan.services {
        diag!("chrono: a real run would not start (exit {}) - {}", refused.code, refused.said);
        return refused.code;
    }
    if ra.running.is_some() {
        // The file is that of a program that runs, so nothing about starting it is asked.
        if plan.chromium {
            diag!("chrono: a real run would refuse this program (exit 2) - {}", crate::describe::describe_error(crate::attached::KEY_CHROMIUM));
            return 2;
        }
        return 0;
    }
    if plan.target == TargetPath::Missing {
        // On stderr, where the rest of the driver's diagnostics go, so the plan on stdout stays one
        // clean document even when the run it describes could not happen.
        diag!(
            "chrono: there is no file named '{}' here, so this command would not start anything - a target is resolved as a path, never through PATH",
            ra.target
        );
        return 2;
    }
    if let TargetPath::NotAProgram(path) = &plan.target {
        diag!(
            "chrono: '{}' is not a program Windows can start - its header is missing, cut short or a library's, and it is not a batch or PowerShell script - so a real run would fail to launch it (exit 2)",
            path.display()
        );
        return 2;
    }
    // The launch refuses some batch launches (a line break in an argument, a line longer than the
    // interpreter runs), so the plan does too, through the same checks and with the same code.
    if matches!(plan.target, TargetPath::Found(_))
        && chrono_mech::is_batch_script(Path::new(plan.runs()))
        && let Some(problem) = chrono_mech::batch_launch_problem(plan.runs(), &ra.args)
    {
        diag!("chrono: {problem}, so a real run would refuse to start it (exit 2)");
        return 2;
    }
    if let Some(refusal) = &plan.refusal {
        diag!("chrono: a real run would not start this script (exit 2) - {}", refusal.said);
        return 2;
    }
    0
}

fn line(label: &str, value: &str) -> String {
    format!("  {label:<LABEL$}{value}\n")
}

/// A continuation under a label, for a second thing to say about the same row.
fn note(value: &str) -> String {
    format!("  {:<LABEL$}{value}\n", "")
}

/// What the plan says about a program that is running already.
fn running_block(p: &Plan, pid: u32) -> String {
    let mut out = line("target", &p.ra.target);
    out.push_str(&note(&format!("running already, as process {pid} - the session would join it and start nothing")));
    out.push_str(&note("what it read or began before that stays on the real clock, so the verdict is at most PARTIAL"));
    out.push_str(&line(
        "mechanism",
        &if p.chromium {
            "none - a browser or an Electron application has to be started by the session".to_string()
        } else {
            format!("native injection into the running process, from the {} core", p.core.bitness.label())
        },
    ));
    out
}

/// What the plan says about the target itself.
fn target_block(p: &Plan) -> String {
    if let Some(running) = p.ra.running {
        return running_block(p, running.pid);
    }
    let mut out = String::new();
    if p.target == TargetPath::ServicesAlone {
        out.push_str(&line("target", "none - the session is of Windows services alone"));
        out.push_str(&line("mechanism", &format!("native injection into each service as it starts, from the {} core", p.core.bitness.label())));
        return out;
    }
    // A starter is named as given, and what follows is said of the program the session would start in its
    // place, which is the file `p.target` looked at.
    let named = match (&p.program, &p.target) {
        (Some(_), _) => shown(Path::new(&p.ra.target)),
        (None, TargetPath::Found(path) | TargetPath::NotAProgram(path)) => path.display().to_string(),
        (None, TargetPath::Missing | TargetPath::Unchecked | TargetPath::ServicesAlone) => p.ra.target.clone(),
    };
    out.push_str(&line("target", &named));
    if let Some(program) = &p.program {
        out.push_str(&note("an installer's starter, which only starts the newest version of the application"));
        out.push_str(&line("starts", &shown(program)));
        out.push_str(&note("in the starter's place, as the program the session runs"));
    }
    match &p.target {
        TargetPath::Found(_) | TargetPath::ServicesAlone => {}
        TargetPath::NotAProgram(_) => {
            out.push_str(&note("not a program Windows can start - its header is missing, cut short or a library's, and it is not a batch or PowerShell script"));
        }
        TargetPath::Missing => {
            out.push_str(&note("there is no file here by that name"));
            if is_bare_name(&p.ra.target) {
                // Worth spelling out, because this is the case a reader expects to work: a target is
                // resolved as a path and never through PATH, so a bare name means "in this folder".
                out.push_str(&note("a target is resolved as a path, never through PATH - give the full path"));
            }
        }
        TargetPath::Unchecked => {
            out.push_str(&note("a bare name on the Chromium path, which resolves it through PATH itself - not checked here"));
        }
    }
    if let Some(host) = &p.script {
        out.push_str(&script_block(host, p));
    }
    out.push_str(&line(
        "arguments",
        &if p.ra.args.is_empty() { "(none)".to_string() } else { p.ra.args.join(" | ") },
    ));
    out.push_str(&line("directory", &directory_text(p)));
    out.push_str(&line("mechanism", &mechanism_text(p)));
    out
}

/// Which PowerShell the script would run in, who chose it, and whether it would be started at all.
fn script_block(host: &Host, p: &Plan) -> String {
    let program = host.program.as_deref().map(|program| format!(" - {}", program.display())).unwrap_or_default();
    let mut out = line("runs in", &format!("{}{program}", host.name()));
    out.push_str(&note(match host.chosen_by {
        ChosenBy::Default => "what Windows itself runs a script in - --powershell 7 runs it in PowerShell 7",
        ChosenBy::Script => "as the script asks in its #requires line",
        ChosenBy::Tester => "as --powershell says",
    }));
    if let (TargetPath::Found(_), Some(refusal)) = (&p.target, &p.refusal) {
        out.push_str(&note(&format!("would not be started: {}", refusal.said)));
    } else if p.ra.allow_script {
        out.push_str(&note("--allow-script: starts even where the execution policy of Windows would stop it, for this session only"));
    }
    out
}

/// The working folder the program would get: the one named, else the folder of the program a starter
/// would start, as the starter gives it, else this shell's.
fn directory_text(p: &Plan) -> String {
    match (&p.ra.cwd, p.program.as_deref().and_then(Path::parent)) {
        (Some(cwd), _) => cwd.clone(),
        (None, Some(folder)) => format!("{} - the program's own folder, as the starter would give it", shown(folder)),
        (None, None) => "inherited from this shell".to_string(),
    }
}

/// Which of the two mechanisms the core would take, and why.
fn mechanism_text(p: &Plan) -> String {
    if p.target == TargetPath::Missing {
        return "not decided - a mechanism is chosen from the target's own folder".to_string();
    }
    if matches!(p.target, TargetPath::NotAProgram(_)) {
        return "none - neither mechanism can start this file".to_string();
    }
    if p.refusal.is_some() {
        return "none - the script would not be started".to_string();
    }
    if p.chromium {
        return "Chromium or Electron over CDP - the folder carries the Chromium runtime".to_string();
    }
    let core = p.core.bitness.label();
    // The process started is the command interpreter from the system folder, whose bitness is the
    // core's, and what the audit then reports is that interpreter and whatever the script starts.
    if chrono_mech::is_batch_script(Path::new(p.runs())) {
        return format!("native injection into the command interpreter that runs the script, from the {core} core");
    }
    if let Some(host) = p.script.as_ref().filter(|_| p.core.target.is_none_or(|target| target == p.core.bitness)) {
        return format!("native injection into {}, which runs the script, from the {core} core", host.name());
    }
    // The target's bitness is read from its file as the run reads it (`core_choice`), and the core asks
    // the started process again, so a target of the other bitness with no core of it here is said as the
    // refusal it would get rather than as a plan that cannot start.
    match p.core.target {
        Some(target) if target != p.core.bitness => format!(
            "native injection, from the {core} core - the target starts as a {} process and there is no {} core beside this one, so the core would refuse it once started, since a hook cannot cross bitness",
            target.width(),
            target.label()
        ),
        Some(target) if p.core.bitness != Bitness::this() => format!(
            "native injection, from the {core} core beside this one, {} - the target starts as a {} process",
            shown(&p.core.exe),
            target.width()
        ),
        Some(target) => format!("native injection, from the {core} core - the target starts as a {} process", target.width()),
        None => format!("native injection, from the {core} core - the target's file does not say which bitness it starts at, so the core checks the process it starts"),
    }
}

/// What the plan says about time: the moment, the zone it is read in, where it came from, the mode.
fn time_block(p: &Plan) -> String {
    let mut out = String::new();
    let zone = match p.ra.zone_bias_min {
        Some(bias) => format_bias(bias),
        None => format!("{} (host default)", format_bias(p.zone_bias_min)),
    };
    let moment = p.spec.moment.local.as_deref().unwrap_or("(none)");
    out.push_str(&line("moment", &format!("{moment} in {zone}")));
    out.push_str(&origin_block(p.origin));

    let mut mode = mode_label(p.spec.mode, p.spec.multiplier);
    if p.spec.scale_duration {
        mode.push_str(", duration clocks scaled");
    }
    if p.spec.scale_qpc {
        mode.push_str(", high-resolution counter scaled");
    }
    if p.spec.scale_waits {
        mode.push_str(", time limits of waits scaled");
    }
    out.push_str(&line("mode", &mode));
    out
}

/// Where that moment came from. For a preset this is the half the resolved moment cannot show.
fn origin_block(origin: &TimeOrigin) -> String {
    match origin {
        TimeOrigin::At(raw) => note(&format!("from --at {raw}")),
        TimeOrigin::Now => note("from the real current time, since neither --at nor --preset was given"),
        TimeOrigin::Preset { id, parameters } => {
            let mut out = note(&format!("from preset {id}"));
            for (param, value, source) in parameters {
                out.push_str(&note(&format!("  {param} = {value}, from {source}")));
            }
            out
        }
    }
}

/// What the plan says about the Windows services of the session, in the words of the question a run asks.
fn services_block(p: &Plan) -> String {
    let Some(Ok(plan)) = &p.services else { return String::new() };
    let lines = super::services::restart_lines(plan);
    let agreed = if p.ra.restart_services { "--restart-services: a run would not ask before that" } else { "a run would ask before that" };
    let mut said = lines.iter().map(String::as_str).chain([agreed]);
    let first = said.next().map_or_else(String::new, |first| line("services", first));
    said.fold(first, |out, next| out + &note(next))
}

/// What the plan says about the shape of the session: how it would end, and what would happen along
/// the way.
fn session_block(p: &Plan) -> String {
    let mut out = String::new();
    out.push_str(&line(
        "session",
        &match p.ra.ticks {
            // The caller steers the session and ends it, but cannot keep it past the application:
            // the same two ends as below still close it.
            _ if p.ra.commands => format!(
                "takes its commands from standard input and runs until an end command, the end of that input, or {}",
                if p.chromium {
                    "the application closing"
                } else {
                    "the target, and whatever it started on the session clock, exiting"
                }
            ),
            // A Chromium session lives on its debugging connection, so it ends when the browser does,
            // and a launcher that hands the application over and exits does not end it (R4-S18). The
            // ADR-16 line below is the native rule, which the Chromium path does not follow.
            0 if p.chromium => {
                "runs until the application closes - a target that hands the application over to another program and exits does not end it".to_string()
            }
            // The target and whatever it started on the session clock (ADR-16): a launcher that ends
            // at once does not end the session.
            0 if p.target == TargetPath::ServicesAlone => "runs until Ctrl+C, or until none of the services has run for a while".to_string(),
            0 => "runs until the target, and whatever it started on the session clock, has exited".to_string(),
            n => format!("ends after {n} state heartbeats, about {n} real seconds"),
        },
    ));
    if let Some(secs) = p.ra.timeout_secs {
        out.push_str(&note(&format!("gives up after {secs}s and exits 6, with no verdict")));
    }
    if let Some((tick, m)) = p.ra.set_after {
        out.push_str(&note(&format!("at heartbeat {tick}, changes the rate to x{m}")));
    }
    if let Some((tick, moment)) = &p.ra.jump_after {
        out.push_str(&note(&format!("at heartbeat {tick}, jumps the clock to {moment}")));
    }
    if p.ra.force {
        out.push_str(&note("--force: carries on even if the opening verdict says the substitution did not take effect"));
    }
    // The embedded-engine channel (docs/09) is part of what a native session does, so a plan that
    // kept quiet about it would describe a different session than the one that would run. A
    // Chromium target is driven over its own debug port either way, so there the line says nothing.
    if !p.chromium {
        out.push_str(&note(if p.ra.embedded {
            "web pages inside the app: the session will try to reach them through the app's own web engine, if it has one - only the session report can say whether it did (--no-embedded turns this off)"
        } else {
            "--no-embedded: the session does not reach web pages through the debugging port of a web engine built into the app (WebView2, Qt WebEngine), so those pages are left on the real clock"
        }));
    }
    out.push_str(&elevated_embedded_note(p));
    if p.chromium && !p.ra.gecko_sandbox {
        out.push_str(&note("--no-gecko-sandbox: does not apply - this target is Chromium, which has no Gecko sandbox"));
    }
    if p.ra.keep_background_timers {
        out.push_str(&note("--keep-background-timers: the web engine starts with its slowdown of timers in hidden windows switched off - a minimised window keeps the session speed, and the app works at full pace while hidden"));
    }
    if let Some(path) = &p.ra.report {
        out.push_str(&line("evidence", &format!("would be written to {path}")));
    }
    out
}

/// What `--elevated-embedded` would do, said before anything does it: the value it would write and where,
/// or why it would write nothing. Empty without the flag. A dry run never writes it.
fn elevated_embedded_note(p: &Plan) -> String {
    if !p.ra.elevated_embedded {
        return String::new();
    }
    if p.chromium {
        return note("--elevated-embedded: does not apply - this target is Chromium and is reached through its own debugging port");
    }
    match elevated_value_name(p) {
        Some(name) => note(&format!(
            "--elevated-embedded: for an application that runs as administrator, the session would write one WebView2 value named {name} under HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments for its duration and remove it at the end - any program on this computer could then reach the application's pages through the debugging port it opens"
        )),
        None => note("--elevated-embedded: nothing would be written - the value is named after the .exe the application is started from, and a script is started through its interpreter"),
    }
}

/// The name the registry value would be written under, when the flag is given and it would be written at
/// all: not for a Chromium target and not for anything but an `.exe`.
fn elevated_value_name(p: &Plan) -> Option<String> {
    if p.ra.elevated_embedded && !p.chromium { value_name_for(&p.ra.target) } else { None }
}

/// The whole plan as a person reads it.
fn render_plan(p: &Plan) -> String {
    let mut out = String::from("chrono run - dry run. Nothing was started and nothing was written.\n\n");
    out.push_str(&target_block(p));
    out.push_str(&services_block(p));
    out.push_str(&time_block(p));
    out.push_str(&session_block(p));

    if !p.warning_keys.is_empty() {
        out.push_str("\nWhat is already known about this target:\n");
        for key in &p.warning_keys {
            out.push_str(&format!("  - {}\n", describe_warning(key)));
        }
    }

    // The last word, and the one that keeps this from reading like a result. A plan is a description
    // of a command line - the verdict is a fact about a target, and only a real session has one
    // (untouchable rule 4).
    out.push_str(
        "\nA dry run resolves the command line and stops there. It started no process, wrote no file,\n\
         and proves nothing about the target - only a real session carries a verdict.\n",
    );
    out
}

// ---------------------------------------------------------------------------------------------
// The machine surface: chronomock.plan/1
// ---------------------------------------------------------------------------------------------
//
// Same envelope shape as chronomock.calc/1 next door - a schema field first, then the document. The
// keys are public names (rule 17), so a change to their meaning needs a schema version.

#[derive(serde::Serialize)]
struct PlanJson<'a> {
    schema: &'static str,
    /// Always false. The one field a pipeline needs in order not to read this as a result.
    started: bool,
    target: TargetJson<'a>,
    mechanism: &'static str,
    /// The bitness of the core that would run the session: the other bitness's beside this one when the
    /// target needs it and it is there (`core_choice`), else this one's.
    core_bitness: &'static str,
    /// The bitness the target starts at, as its file gives it, or null where that is not read: a
    /// Chromium target, a script, a file whose bitness cannot be read. The core asks the started
    /// process again, so this is what the choice was made by, not a measurement of the run.
    target_bitness: Option<&'static str>,
    /// The Windows services the session would restart, or null without `--service`.
    services: Option<ServicesJson<'a>>,
    time: TimeJson<'a>,
    origin: OriginJson<'a>,
    session: SessionJson<'a>,
    /// Warning keys, not prose. The core emits keys and each consumer renders its own language
    /// (rule 15), and this surface has consumers that are not people.
    warnings: &'a [String],
}

#[derive(serde::Serialize)]
struct TargetJson<'a> {
    path: &'a str,
    /// The process `--attach` came to, or null for a program the session would start.
    running_pid: Option<u32>,
    /// The absolute path of the file the session would start, when there is one to point at: the program
    /// behind a Squirrel starter, else the target.
    resolved: Option<String>,
    /// `found` / `not_a_program` / `missing` / `unchecked`, of that file.
    state: &'static str,
    /// The program the session would start in the target's place, when the target is a Squirrel starter.
    /// With no `cwd`, it would run in that program's own folder, as the starter runs it.
    program: Option<String>,
    args: &'a [String],
    cwd: Option<&'a str>,
    /// How a PowerShell script would be started, or null for any other target.
    script: Option<ScriptJson>,
}

#[derive(serde::Serialize)]
struct ServicesJson<'a> {
    /// The names `--service` gave, as they were given.
    asked: &'a [String],
    /// Whether `--restart-services` was given. A run asks without it.
    agreed: bool,
    /// Every service that would be restarted, in the order they would start in. Empty when a run would
    /// not start.
    restarted: Vec<RestartedJson<'a>>,
    /// What they need and nobody named, so it stays on the real clock.
    left_out: Vec<LeftOutJson<'a>>,
    /// Why the services make no session, or null when they do.
    refusal: Option<ServicesRefusalJson<'a>>,
}

#[derive(serde::Serialize)]
struct LeftOutJson<'a> {
    name: &'a str,
    title: &'a str,
    /// The restarted service that needs it.
    needed_by: &'a str,
}

#[derive(serde::Serialize)]
struct ServicesRefusalJson<'a> {
    key: &'a str,
    /// The service it is about, or what Windows said.
    detail: Option<&'a str>,
    /// The service it goes in with, when nobody named the one it is about.
    goes_in_with: Option<&'a str>,
}

#[derive(serde::Serialize)]
struct RestartedJson<'a> {
    name: &'a str,
    title: &'a str,
    /// The other restarted service it is there for, or null for one that was named: it runs and needs that
    /// one, so it cannot stay up without it.
    needs: Option<&'a str>,
    /// The same the other way round: that one needs it, so Windows would start it.
    needed_by: Option<&'a str>,
    was_running: bool,
    /// Whether it would run after the session.
    runs_after: bool,
}

fn restarted_json(member: &Member) -> RestartedJson<'_> {
    let (needs, needed_by) = match &member.why {
        Why::Chosen => (None, None),
        Why::Needs(other) => (Some(other.as_str()), None),
        Why::NeededBy(other) => (None, Some(other.as_str())),
    };
    RestartedJson {
        name: &member.name,
        title: &member.title,
        needs,
        needed_by,
        was_running: member.was_running,
        runs_after: member.runs_after,
    }
}

fn services_json<'a>(ra: &'a RunArgs, planned: &'a PlannedServices) -> Option<ServicesJson<'a>> {
    let planned = planned.as_ref()?;
    let plan = planned.as_ref().ok();
    Some(ServicesJson {
        asked: &ra.services,
        agreed: ra.restart_services,
        restarted: plan.into_iter().flat_map(services::Plan::starting).map(restarted_json).collect(),
        left_out: plan
            .into_iter()
            .flat_map(|plan| plan.left_out())
            .map(|left| LeftOutJson { name: &left.name, title: &left.title, needed_by: &left.needed_by })
            .collect(),
        refusal: planned.as_ref().err().map(|refused| ServicesRefusalJson {
            key: refused.key,
            detail: refused.detail.as_deref(),
            goes_in_with: refused.goes_in_with.as_deref(),
        }),
    })
}

#[derive(serde::Serialize)]
struct ScriptJson {
    /// `5` for Windows PowerShell 5.1, `7` for PowerShell 7.
    powershell: &'static str,
    /// What `--powershell` asked for: `5`, `7`, or `auto` without it. Beside `powershell`, which is the one
    /// that would run the script, so a reader can tell a choice from its outcome.
    asked: PowerShellChoice,
    /// Whether `--allow-script` was given. A setting, not an outcome: `refusal` says what comes of it.
    allow_script: bool,
    /// Its program, or null when this computer has none.
    program: Option<String>,
    /// The error key a real run would answer with in place of starting the script, or null.
    refusal: Option<&'static str>,
}

#[derive(serde::Serialize)]
struct TimeJson<'a> {
    moment: Option<&'a str>,
    /// Session-zone bias in minutes, on the protocol's convention: UTC = local + bias, so UTC+02:00
    /// is -120. The same sign the wire and `chronomock.calc/1` use, which is the point of repeating
    /// it here - the human line beside it reads "+02:00" and the two must not be taken for one value.
    zone_bias_min: i32,
    /// Whether `--zone` named that bias, as against it being this machine's.
    zone_from_flag: bool,
    mode: TimeModeKind,
    multiplier: Option<i64>,
    scale_duration: bool,
    scale_qpc: bool,
    scale_waits: bool,
}

#[derive(serde::Serialize)]
struct OriginJson<'a> {
    /// `at` / `now` / `preset`.
    kind: &'static str,
    /// The `--at` value as typed, for the `at` kind.
    at: Option<&'a str>,
    preset: Option<&'a str>,
    parameters: Vec<ParameterJson<'a>>,
}

#[derive(serde::Serialize)]
struct ParameterJson<'a> {
    id: &'a str,
    value: &'a str,
    source: &'a str,
}

#[derive(serde::Serialize)]
struct SessionJson<'a> {
    ticks: u64,
    timeout_secs: Option<u64>,
    /// `[tick, multiplier]`, each at its own width - one array of `i64` printed a tick past
    /// `i64::MAX` as a negative number (R4-N22).
    set_after: Option<(u64, i64)>,
    jump_after: Option<(u64, &'a str)>,
    /// Whether `--commands` was given: the session would take its commands from standard input and end
    /// with that input.
    commands: bool,
    force: bool,
    /// Whether the session is asked to reach the web pages inside the application through its
    /// embedded web engine (docs/09) - a setting, like `force` beside it, not an outcome: whether an
    /// engine exists and whether its pages were reached is what the finished session's report says.
    /// Always false for a Chromium target, which is driven over its own port.
    embedded: bool,
    /// Whether `--elevated-embedded` was given (docs/09 section 12.19). Always false for a Chromium target.
    elevated_embedded: bool,
    /// The name the session would write the registry value under, when it would write one: the flag is
    /// given and the target is an `.exe` that is not Chromium. A dry run writes nothing either way.
    elevated_embedded_value: Option<String>,
    /// Whether `--keep-background-timers` was given (R4-N28): the web engine would start with its
    /// slowdown of timers in hidden windows switched off. A setting, not an outcome.
    keep_background_timers: bool,
    /// Whether the sandbox of a Gecko application would be left on (ADR-28): false under
    /// `--no-gecko-sandbox` for a native session. Always true for a Chromium target, which it does not
    /// apply to. A setting, not an outcome.
    gecko_sandbox: bool,
    /// The path `--report` named. A dry run does not write it.
    report: Option<&'a str>,
}

fn origin_json(origin: &TimeOrigin) -> OriginJson<'_> {
    match origin {
        TimeOrigin::At(raw) => {
            OriginJson { kind: "at", at: Some(raw), preset: None, parameters: Vec::new() }
        }
        TimeOrigin::Now => OriginJson { kind: "now", at: None, preset: None, parameters: Vec::new() },
        TimeOrigin::Preset { id, parameters } => OriginJson {
            kind: "preset",
            at: None,
            preset: Some(id),
            parameters: parameters
                .iter()
                .map(|(param, value, source)| ParameterJson { id: param, value, source })
                .collect(),
        },
    }
}

fn render_json(p: &Plan) -> String {
    let doc = PlanJson {
        schema: PLAN_SCHEMA,
        started: false,
        target: TargetJson {
            path: &p.ra.target,
            running_pid: p.ra.running.map(|running| running.pid),
            resolved: match &p.target {
                TargetPath::Found(path) | TargetPath::NotAProgram(path) => Some(path.display().to_string()),
                _ => None,
            },
            state: p.target.key(),
            program: p.program.as_deref().map(shown),
            args: &p.ra.args,
            cwd: p.ra.cwd.as_deref(),
            script: p.script.as_ref().map(|host| ScriptJson {
                powershell: host.version(),
                asked: p.ra.powershell,
                allow_script: p.ra.allow_script,
                program: host.program.as_deref().map(|program| program.display().to_string()),
                refusal: p.refusal.as_ref().map(|refusal| refusal.key),
            }),
        },
        mechanism: if p.chromium { "chromium-cdp" } else { "native" },
        core_bitness: p.core.bitness.label(),
        target_bitness: p.core.target.map(Bitness::label),
        services: services_json(p.ra, &p.services),
        time: TimeJson {
            moment: p.spec.moment.local.as_deref(),
            zone_bias_min: p.zone_bias_min,
            zone_from_flag: p.ra.zone_bias_min.is_some(),
            mode: p.spec.mode,
            multiplier: p.spec.multiplier,
            scale_duration: p.spec.scale_duration,
            scale_qpc: p.spec.scale_qpc,
            scale_waits: p.spec.scale_waits,
        },
        origin: origin_json(p.origin),
        session: SessionJson {
            ticks: p.ra.ticks,
            timeout_secs: p.ra.timeout_secs,
            set_after: p.ra.set_after,
            jump_after: p.ra.jump_after.as_ref().map(|(tick, moment)| (*tick, moment.as_str())),
            commands: p.ra.commands,
            force: p.ra.force,
            embedded: p.ra.embedded && !p.chromium,
            elevated_embedded: p.ra.elevated_embedded && !p.chromium,
            elevated_embedded_value: elevated_value_name(p),
            keep_background_timers: p.ra.keep_background_timers,
            gecko_sandbox: p.ra.gecko_sandbox || p.chromium,
            report: p.ra.report.as_deref(),
        },
        warnings: &p.warning_keys,
    };
    serde_json::to_string(&doc).unwrap_or_else(|_| format!("{{\"schema\":\"{PLAN_SCHEMA}\"}}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::args::parse_run_args;
    use crate::run::moment::resolve_time_spec;

    /// Build a plan the way `dry_run` does, from a real command line, so the tests exercise the same
    /// path the flag takes rather than a hand-built struct that could describe nothing.
    fn plan_for(argv: &[&str], f: impl FnOnce(&Plan)) {
        let owned: Vec<String> = argv.iter().map(|a| (*a).to_string()).collect();
        let ra = parse_run_args(&owned).expect("the command line must parse");
        let resolved = resolve_time_spec(&ra, 120).expect("an absolute moment needs no catalogue");
        let plan = Plan::new(&ra, &resolved.spec, &resolved.origin, ra.zone_bias_min.unwrap_or(120));
        f(&plan);
    }

    /// The sentence the whole flag answers to. A plan that read like a result would be the tool
    /// claiming an outcome it never measured (untouchable rule 4), and this is the line that stops
    /// it - in both renderings, since a pipeline reads only one of them.
    #[test]
    fn the_plan_says_in_both_renderings_that_nothing_ran() {
        plan_for(&["app.exe", "--at", "2038-01-19T03:14:07"], |plan| {
            let text = render_plan(plan);
            assert!(text.contains("Nothing was started and nothing was written"), "{text}");
            assert!(text.contains("proves nothing about the target"), "{text}");
            assert!(!text.to_lowercase().contains("verdict:"), "a plan must not print a verdict: {text}");

            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["schema"], "chronomock.plan/1");
            assert_eq!(json["started"], false, "the machine surface must say nothing ran");
        });
    }

    /// The moment and the mode are read off the very `TimeSpec` the core would have received, so the
    /// plan cannot describe a session other than the one the same command line would run.
    #[test]
    fn the_plan_describes_the_spec_that_would_have_gone_on_the_wire() {
        plan_for(
            &["app.exe", "--at", "2038-01-19T03:14:07", "--mode", "x60", "--scale-duration", "--zone", "+02:00"],
            |plan| {
                let text = render_plan(plan);
                assert!(text.contains("2038-01-19T03:14:07"), "{text}");
                assert!(text.contains("+02:00"), "{text}");
                assert!(text.contains("x60"), "{text}");
                assert!(text.contains("duration clocks scaled"), "{text}");
                assert!(text.contains("from --at 2038-01-19T03:14:07"), "{text}");

                let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
                assert_eq!(json["time"]["moment"], "2038-01-19T03:14:07");
                assert_eq!(json["time"]["mode"], "multiplier");
                assert_eq!(json["time"]["multiplier"], 60);
                assert_eq!(json["time"]["scale_duration"], true);
                assert_eq!(json["time"]["zone_from_flag"], true);
                assert_eq!(json["origin"]["kind"], "at");
            },
        );
    }

    /// `--elevated-embedded` is described before anything does it: the value and the place it would be
    /// written, in both renderings - and for the targets it does not apply to, why nothing would be.
    /// Without the flag the plan says nothing about it.
    #[test]
    fn the_plan_says_what_elevated_embedded_would_write_and_for_whom_it_would_not() {
        plan_for(&["C:/apps/app.exe", "--at", "2038-01-19T03:14:07", "--elevated-embedded"], |plan| {
            let text = render_plan(plan);
            assert!(text.contains("one WebView2 value named app.exe"), "{text}");
            assert!(text.contains("HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments"), "{text}");
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["session"]["elevated_embedded"], true);
            assert_eq!(json["session"]["elevated_embedded_value"], "app.exe");
        });
        plan_for(&["C:/apps/run.bat", "--at", "2038-01-19T03:14:07", "--elevated-embedded"], |plan| {
            assert!(render_plan(plan).contains("nothing would be written"), "{}", render_plan(plan));
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["session"]["elevated_embedded"], true);
            assert!(json["session"]["elevated_embedded_value"].is_null());
        });
        plan_for(&["app.exe", "--at", "2038-01-19T03:14:07"], |plan| {
            assert!(!render_plan(plan).contains("--elevated-embedded"), "{}", render_plan(plan));
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["session"]["elevated_embedded"], false);
            assert!(json["session"]["elevated_embedded_value"].is_null());
        });
    }

    /// A heartbeat number is a `u64` on the command line and stays one in the plan: squeezed into an
    /// array of `i64` beside the multiplier, a tick past `i64::MAX` came out negative (R4-N22).
    #[test]
    fn a_set_after_tick_is_printed_as_it_was_given() {
        let tick = u64::MAX.to_string();
        plan_for(&["app.exe", "--at", "2038-01-19T03:14:07", "--set-after", &format!("{tick}:60")], |plan| {
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["session"]["set_after"], serde_json::json!([u64::MAX, 60]));
            assert!(render_plan(plan).contains(&format!("at heartbeat {tick},")), "{}", render_plan(plan));
        });
    }

    /// A session steered from standard input is described as one: how it takes its commands and every
    /// way it can end, in both renderings - and a session without the flag says nothing of the kind.
    #[test]
    fn a_session_steered_from_standard_input_says_how_it_ends() {
        plan_for(&["app.exe", "--json", "--commands", "--timeout", "30"], |plan| {
            let text = render_plan(plan);
            assert!(text.contains("takes its commands from standard input"), "{text}");
            assert!(text.contains("an end command, the end of that input, or the target"), "{text}");
            assert!(text.contains("gives up after 30s"), "{text}");
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["session"]["commands"], true);
        });
        plan_for(&["app.exe"], |plan| {
            assert!(!render_plan(plan).contains("standard input"), "{}", render_plan(plan));
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["session"]["commands"], false);
        });
    }

    /// With no moment flag at all the session starts at the real current time, and the plan says which
    /// of the three sources it was - a resolved absolute moment looks identical in all three.
    #[test]
    fn a_session_with_no_moment_flag_names_the_clock_as_its_source() {
        plan_for(&["app.exe"], |plan| {
            assert!(render_plan(plan).contains("from the real current time"), "{}", render_plan(plan));
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["origin"]["kind"], "now");
        });
    }

    /// A name that is not a file here is not a file for the session either, path or no path.
    ///
    /// Measured against the first draft of this module, which assumed Windows would resolve a bare
    /// name through PATH and so declined to judge one. It does not: the native mechanism passes the
    /// target to CreateProcessW as lpApplicationName, which Microsoft documents as never using the
    /// search path, and `chrono run notepad` exits 2 on this machine with notepad.exe on PATH twice.
    /// A file that is there but that Windows will not start is its own state, and a batch script is
    /// not one of them - `CreateProcessW` starts it through the command interpreter, measured.
    #[test]
    fn a_file_windows_will_not_start_is_not_a_program_and_a_batch_script_is() {
        let dir = crate::testutil::unique_temp_dir("chrono-plan-not-a-program");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let note = dir.join("note.txt");
        std::fs::write(&note, "not a program").expect("text file");
        assert!(matches!(inspect_target(&note.display().to_string(), false), TargetPath::NotAProgram(_)));
        assert!(matches!(inspect_target(&note.display().to_string(), true), TargetPath::NotAProgram(_)));
        for script in ["run.bat", "RUN.CMD"] {
            let path = dir.join(script);
            std::fs::write(&path, "@echo off\r\n").expect("batch file");
            assert!(
                matches!(inspect_target(&path.display().to_string(), false), TargetPath::Found(_)),
                "{script} is started by CreateProcessW, so the plan must not refuse it"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_that_is_not_a_file_here_is_missing_whether_or_not_it_looks_like_a_path() {
        assert_eq!(inspect_target(r"C:\definitely\not\here\nothing.exe", false), TargetPath::Missing);
        assert_eq!(inspect_target("./neither/is/this.exe", false), TargetPath::Missing);
        assert_eq!(
            inspect_target("notepad", false),
            TargetPath::Missing,
            "notepad.exe is on PATH, and the native mechanism does not look there"
        );

        // The one exception, and the reason the third state survives: the Chromium launcher goes
        // through Rust's Command, which does search PATH for a bare name. A path is still a path
        // there, so only the bare name is left unjudged.
        assert_eq!(inspect_target("some-electron-app.exe", true), TargetPath::Unchecked);
        assert_eq!(inspect_target(r"C:\nowhere\some-electron-app.exe", true), TargetPath::Missing);

        let exe = std::env::current_exe().expect("this test has an executable");
        let found = inspect_target(&exe.display().to_string(), false);
        let TargetPath::Found(path) = &found else {
            panic!("a file that is there must be found, got {found:?}");
        };
        // The extended-length prefix is stripped from a drive path, because the plan is read by a
        // person and `\\?\C:\...` is the same file spelled unreadably.
        assert!(!path.display().to_string().starts_with(r"\\?\"), "{}", path.display());

        // A UNC path keeps its prefix: four fewer characters there would name nothing at all.
        let unc = PathBuf::from(r"\\?\UNC\host\share\app.exe");
        assert_eq!(readable(unc.clone()), unc);

        plan_for(&["notepad"], |plan| {
            let text = render_plan(plan);
            assert!(text.contains("never through PATH"), "the plan must say why a bare name fails: {text}");
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["target"]["state"], "missing");
            assert_eq!(json["target"]["resolved"], serde_json::Value::Null);
        });
    }

    /// `--report` names a file the plan would write and does NOT write. The line says "would", because
    /// an evidence file for a session that never ran is the one artefact this tool must never produce.
    #[test]
    fn the_evidence_path_is_named_as_something_that_would_be_written() {
        let path = std::env::temp_dir().join("chrono-dry-run-must-not-write.txt");
        let _ = std::fs::remove_file(&path);
        let arg = path.display().to_string();

        plan_for(&["notepad", "--report", &arg, "--ticks", "5", "--timeout", "30"], |plan| {
            let text = render_plan(plan);
            assert!(text.contains("would be written to"), "{text}");
            assert!(text.contains("ends after 5 state heartbeats"), "{text}");
            assert!(text.contains("gives up after 30s"), "{text}");
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["session"]["report"], arg);
            assert_eq!(json["session"]["ticks"], 5);
            assert_eq!(json["session"]["timeout_secs"], 30);
        });

        assert!(!path.exists(), "a dry run must not write the evidence file it names");
    }

    /// The mechanism line names the core that would run and what it was chosen by: the bitness the
    /// target starts at, read from its file. The test binary has no other core beside it, so a target
    /// of the other bitness is said as the refusal it would get. The run with the other core beside it
    /// is `tests/core_choice.rs`.
    #[test]
    fn the_mechanism_line_names_the_core_that_would_run_and_why() {
        use crate::pe::{MACHINE_AMD64, MACHINE_I386};
        let own = Bitness::this();
        let dir = crate::testutil::unique_temp_dir("chrono-plan-bitness");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        for (machine, magic, bitness) in [(MACHINE_AMD64, 0x20B, Bitness::X64), (MACHINE_I386, 0x10B, Bitness::X86)] {
            let target = dir.join(format!("{}.exe", bitness.label()));
            std::fs::write(&target, crate::pe::tests::program_for(machine, magic)).expect("a program");
            plan_for(&[&target.display().to_string()], |plan| {
                let text = mechanism_text(plan);
                assert!(text.starts_with(&format!("native injection, from the {} core", own.label())), "{text}");
                assert!(text.contains(&format!("the target starts as a {} process", bitness.width())), "{text}");
                assert_eq!(text.contains("would refuse it once started"), bitness != own, "{text}");
                let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
                assert_eq!((json["core_bitness"].as_str(), json["target_bitness"].as_str()), (Some(own.label()), Some(bitness.label())));
            });
        }
        let _ = std::fs::remove_dir_all(&dir);

        // With no file to look at, the mechanism is not guessed either - it is chosen from what sits
        // beside the target, and there is nothing beside a target that is not there.
        plan_for(&["notepad"], |plan| {
            assert!(mechanism_text(plan).contains("not decided"), "{}", mechanism_text(plan));
        });
    }

    /// How the session would end is said for the mechanism that would run it. The native line is the
    /// ADR-16 rule, which the Chromium path does not follow - it ends with its browser, and a launcher
    /// that hands over and exits does not end it (R4-S18). The plan used to promise the native rule
    /// for both.
    #[test]
    fn the_session_line_is_the_rule_of_the_mechanism_that_would_run() {
        let dir = crate::testutil::unique_temp_dir("chrono-plan-chromium");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        for runtime in ["icudtl.dat", "snapshot_blob.bin"] {
            std::fs::write(dir.join(runtime), b"").expect("runtime marker");
        }
        let launcher = dir.join("launcher.cmd");
        std::fs::write(&launcher, "@echo off\r\n").expect("batch file");
        plan_for(&[&launcher.display().to_string()], |plan| {
            assert!(plan.chromium, "the folder carries the Chromium runtime");
            let text = render_plan(plan);
            assert!(text.contains("runs until the application closes - a target that hands the application over"), "{text}");
            assert!(!text.contains("whatever it started on the session clock"), "{text}");
        });
        let exe = std::env::current_exe().expect("this test has an executable").display().to_string();
        plan_for(&[&exe], |plan| {
            assert!(!plan.chromium);
            let text = render_plan(plan);
            assert!(text.contains("runs until the target, and whatever it started on the session clock, has exited"), "{text}");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Squirrel starter is planned as the program it would start: the plan names that program, asks its
    /// mechanism - an Electron application in the version folder takes the Chromium path the starter's
    /// own folder would not - and gives it its own folder to work in unless one is named.
    #[test]
    fn a_starter_is_planned_as_the_program_it_would_start() {
        let dir = crate::testutil::unique_temp_dir("chrono-plan-starter");
        let version = dir.join("app-1.2.3");
        std::fs::create_dir_all(version.join("resources")).expect("scratch dir");
        for file in ["Update.exe", "Tool.exe"] {
            std::fs::write(dir.join(file), b"MZ").expect("starter folder");
        }
        for file in ["Tool.exe", "icudtl.dat", "snapshot_blob.bin", "resources/app.asar"] {
            std::fs::write(version.join(file), b"").expect("version folder");
        }
        let starter = dir.join("Tool.exe").display().to_string();
        let program = shown(&version.join("Tool.exe"));
        plan_for(&[&starter], |plan| {
            assert!(plan.chromium, "the program behind the starter carries the Chromium runtime");
            let text = render_plan(plan);
            assert!(text.contains(&format!("  starts      {program}\n")), "{text}");
            assert!(text.contains(&format!("  directory   {} - the program's own folder", shown(&version))), "{text}");
            assert!(plan.warning_keys.iter().any(|key| key == crate::squirrel::KEY_STARTER_SKIPPED), "{:?}", plan.warning_keys);
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("the plan is JSON");
            assert_eq!((json["target"]["program"].as_str(), json["mechanism"].as_str()), (Some(program.as_str()), Some("chromium-cdp")));
        });
        plan_for(&[&starter, "--cwd", r"C:\work"], |plan| {
            let text = render_plan(plan);
            assert!(text.contains("  directory   C:\\work\n"), "the folder named stays: {text}");
        });
        std::fs::remove_file(dir.join("Update.exe")).expect("updater");
        plan_for(&[&starter], |plan| {
            assert!(plan.program.is_none() && !plan.chromium, "without the updater beside it, a program like any other");
            assert!(!render_plan(plan).contains("  starts  "), "nothing is said about a program it would start");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whether a run on a starter could start is a question about the program the core starts in its place,
    /// never about the starter: a sound starter in front of a newest version Windows will not start is
    /// planned as the failed launch the run would be, and the starter is still the target named.
    #[test]
    fn a_starter_is_planned_by_whether_windows_would_start_its_program() {
        let dir = crate::testutil::unique_temp_dir("chrono-plan-starter-program");
        let version = dir.join("app-2.0.0");
        std::fs::create_dir_all(&version).expect("scratch dir");
        std::fs::write(dir.join("Update.exe"), b"MZ").expect("updater");
        let exe = std::env::current_exe().expect("this test has an executable");
        for path in [dir.join("Tool.exe"), version.join("Tool.exe")] {
            std::fs::copy(&exe, &path).expect("a program Windows starts");
        }
        let starter = dir.join("Tool.exe").display().to_string();
        let program = shown(&version.join("Tool.exe"));
        let state = |plan: &Plan| {
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("the plan is JSON");
            (json["target"]["state"].as_str().map(str::to_string), json["target"]["resolved"].as_str().map(str::to_string))
        };
        plan_for(&[&starter], |plan| {
            assert_eq!(state(plan), (Some("found".into()), Some(program.clone())));
            assert!(render_plan(plan).contains(&format!("  target      {}\n", shown(Path::new(&starter)))), "{}", render_plan(plan));
        });
        std::fs::write(version.join("Tool.exe"), b"").expect("a program cut to nothing");
        plan_for(&[&starter], |plan| {
            assert_eq!(state(plan), (Some("not_a_program".into()), Some(program.clone())), "the starter is sound, the program is not");
            let text = render_plan(plan);
            assert!(text.contains(&format!("{}\n{}", note("in the starter's place, as the program the session runs").trim_end(), note("not a program Windows can start").trim_end())), "{text}");
            assert!(mechanism_text(plan).starts_with("none"), "{}", mechanism_text(plan));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A PowerShell script is planned as the PowerShell that would run it, in both renderings, with the one
    /// who chose it. `--allow-script` keeps this machine's own policy out of the answer.
    #[test]
    fn a_powershell_script_is_planned_as_the_powershell_that_runs_it() {
        let dir = crate::testutil::unique_temp_dir("chrono-plan-powershell");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let script = dir.join("run.ps1");
        std::fs::write(&script, "Get-Date\r\n").expect("a script");
        // A folder with the Chromium runtime in it: the script is still not the browser.
        for file in ["icudtl.dat", "snapshot_blob.bin"] {
            std::fs::write(dir.join(file), b"").expect("runtime file");
        }
        let script = script.display().to_string();
        plan_for(&[&script, "--at", "2030-01-01T00:00:00", "--allow-script"], |plan| {
            assert!(matches!(plan.target, TargetPath::Found(_)) && plan.refusal.is_none(), "{:?} {:?}", plan.target, plan.refusal);
            let text = render_plan(plan);
            assert!(text.contains("  runs in     Windows PowerShell 5.1 - ") && text.contains("powershell.exe\n"), "{text}");
            assert!(text.contains("what Windows itself runs a script in"), "{text}");
            let core = Bitness::this().label();
            assert_eq!(mechanism_text(plan), format!("native injection into Windows PowerShell 5.1, which runs the script, from the {core} core"));
            assert!(plan.warning_keys.iter().any(|key| key == "runtime.dotnet_stopwatch_qpc"), "{:?}", plan.warning_keys);
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!((json["target"]["script"]["powershell"].as_str(), json["mechanism"].as_str()), (Some("5"), Some("native")));
            assert!(json["target"]["script"]["refusal"].is_null() && json["target_bitness"].is_null(), "{json}");
            // What was asked, beside what comes of it: the window fills its form from these two.
            assert_eq!((json["target"]["script"]["asked"].as_str(), json["target"]["script"]["allow_script"].as_bool()), (Some("auto"), Some(true)));
        });
        plan_for(&[&script, "--at", "2030-01-01T00:00:00", "--powershell", "5"], |plan| {
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!((json["target"]["script"]["asked"].as_str(), json["target"]["script"]["allow_script"].as_bool()), (Some("5"), Some(false)));
        });
        plan_for(&["app.exe", "--at", "2030-01-01T00:00:00"], |plan| {
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert!(json["target"]["script"].is_null() && !render_plan(plan).contains("runs in"), "a program is no script");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A batch script is started through the command interpreter, so that is what the plan says the
    /// hook goes into, from this core - and no bitness is read from the script, which has none.
    #[test]
    fn a_batch_script_is_planned_as_the_command_interpreter_that_runs_it() {
        let dir = crate::testutil::unique_temp_dir("chrono-plan-batch");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let script = dir.join("run.cmd");
        std::fs::write(&script, "@echo off\r\n").expect("batch file");
        plan_for(&[&script.display().to_string(), "--at", "2030-01-01T00:00:00"], |plan| {
            let text = mechanism_text(plan);
            assert!(text.contains("command interpreter that runs the script"), "{text}");
            assert!(text.contains(Bitness::this().label()), "{text}");
            assert!(!text.contains("starts as"), "{text}");
            let json: serde_json::Value = serde_json::from_str(&render_json(plan)).expect("valid JSON");
            assert_eq!(json["target_bitness"], serde_json::Value::Null);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The plan warns about a Gecko launcher exactly when the core would: when this process, whose token the
    /// core would run under, has administrator rights, and the arguments do not keep them. Whether a session
    /// has those rights is this machine's, so the test asks it and checks both answers against it - an
    /// unelevated run checks that the warning stays away.
    #[test]
    fn a_gecko_launcher_is_planned_as_leaving_a_session_as_administrator() {
        let dir = crate::testutil::unique_temp_dir("chrono-plan-gecko-launcher");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        std::fs::write(dir.join("xul.dll"), b"").expect("the Gecko library");
        let launcher = dir.join("browser.exe");
        let strings = b"wait-for-browser\0no-deelevate\0force-launcher\0";
        std::fs::write(&launcher, crate::pe::tests::synthetic_pe(0x20B, b".rdata\0\0", strings, None)).expect("launcher");
        let elevated = chrono_mech::process_elevated(std::process::id()) == Some(true);
        let warns = |argv: &[&str]| {
            let mut warns = None;
            plan_for(argv, |plan| warns = Some(plan.warning_keys.iter().any(|k| k == crate::gecko::KEY_RESTARTS_WITHOUT_ADMIN)));
            warns.expect("planned")
        };
        let path = launcher.display().to_string();
        assert_eq!(warns(&[&path, "--at", "2030-01-01T00:00:00"]), elevated, "elevated: {elevated}");
        assert!(!warns(&[&path, "--at", "2030-01-01T00:00:00", "--args", "page.html --no-deelevate"]), "the arguments keep the rights");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The window builds its question from this alone, so it holds why each service is there, whose restart
    /// cuts off whom, and what stays out. Services that make no session leave the lists empty and say why.
    #[test]
    fn the_services_of_a_plan_say_why_each_one_is_there() {
        use chrono_mech::services::{Installed, Service, State};
        let service = |name: &str, needs: &[&str], state: State| Service {
            name: name.into(),
            title: format!("The {name}"),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            any_of: Vec::new(),
            state,
            machine: None,
            program: None,
            barred: None,
        };
        let installed = Installed::new([
            service("base", &[], State::Running),
            service("db", &["base"], State::Running),
            service("server", &["db"], State::Running),
        ]);
        plan_for(&["app.exe", "--at", "2030-01-01T00:00:00"], |plan| {
            let planned = services::Plan::for_services(&installed, &["db".into()], None).ok().map(Ok);
            let json = serde_json::to_value(services_json(plan.ra, &planned)).expect("valid JSON");
            assert_eq!(
                json["restarted"],
                serde_json::json!([
                    { "name": "db", "title": "The db", "needs": null, "needed_by": null, "was_running": true, "runs_after": true },
                    { "name": "server", "title": "The server", "needs": "db", "needed_by": null, "was_running": true, "runs_after": true },
                ])
            );
            assert_eq!(json["left_out"], serde_json::json!([{ "name": "base", "title": "The base", "needed_by": "db" }]));
            assert!(json["refusal"].is_null(), "{json}");
        });
    }
}
