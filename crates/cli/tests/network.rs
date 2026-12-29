//! The product promises it never reaches the network, and until this file nothing checked it.
//!
//! Three places SAY it - the README ("no telemetry, and it never talks to the internet"),
//! `SECURITY.md` ("it makes no connections off the machine"), and the product document. All three
//! are claims. This is the first thing that looks at the code, and here that matters more than
//! usual: this tool injects a library into a program somebody else wrote and then reports on what
//! that program did. "It sends nothing anywhere" is the one promise where being wrong is not a bug
//! but a betrayal.
//!
//! # Two questions, two registers
//!
//! **Forbidden** names have no legitimate place in this workspace at all. An HTTP client, a
//! download helper, a name lookup: their presence is the finding, and there is no file that may
//! carry one.
//!
//! **Watched** names are legitimate somewhere and nowhere else. A TCP socket is how the Chromium
//! mode talks to a debug port on this machine, and spawning a process is how every session starts
//! its target. Each use is registered below with the reason, and a use outside that register fails.
//!
//! Opening an address through the shell sits in the second register rather than the first, and that
//! is worth stating plainly because this file used to offer it as an example of the first. It lives in
//! one file and nowhere else: the support and repository links in the title bar, and the licence text
//! the About window falls back to. Each is a handover rather than a connection - the shell starts the
//! browser the user already chose, and this application opens no socket either way - and it happens
//! only when somebody presses the button.
//!
//! # What this canNOT prove, said plainly
//!
//! * **It reads source, not binaries.** A dependency that links WinHTTP would not appear here, and
//!   two other things answer that rather than this scan. The dependency register below holds
//!   because the tree is 51 packages of serde, toml, tracing, minhook and `windows`, with the
//!   `windows` features enumerated one by one in the manifests. The second layer is
//!   `gui/ChronoMock.Protocol.Tests/BinaryImportsTests.cs`, which reads the import table of the
//!   built binaries - the list of DLLs the loader resolves before a binary runs, written by the
//!   linker from what the code actually calls - and pins every module each of the six links, with
//!   the reason. That is where a networking dependency shows up whether or not our source spells
//!   it. It lives on the C# side because only there are those binaries certainly the ones the same
//!   run just built: `cargo test` goes BEFORE the two release builds in CI and in
//!   `tools/gates.ps1`, and `dotnet test` after them.
//! * **It reads what is written, not what runs.** A name assembled at runtime defeats it. There is
//!   no equivalent of a Python audit hook here, so the static half stands alone.
//! * **Data can leave a machine without a socket** - a file written into a synced folder, a report
//!   pasted into an issue. Nothing here looks at that.
//! * **The observed connections are somebody else's traffic, not ours.** `chrono-hook` counts the
//!   target's connection attempts where they reach the socket driver, in ntdll, so the audit can
//!   report that the target application asked the network for something, which is a suspected
//!   server time source. It also resolves `ws2_32.dll` to observe the target's socket waits.
//!   Counting a call is the opposite of making one, and the register says so where it grants that.
//!   The binary layer says the half this one cannot: `chrono_hook.dll` LINKS no networking DLL at
//!   all, `ws2_32` included, because it looks that module up only when the target has already
//!   loaded it.
//!
//! So this is not a proof of silence. It is a lock on the surface: nobody adds a way out by
//! accident, and adding one on purpose means editing a register here and writing down why.
//!
//! # The canary is not decoration
//!
//! Every check is pointed at code it must reject, and at clean code it must not. A guard nobody has
//! watched fail is indistinguishable from a guard that reads nothing.

#[path = "support/lexer.rs"]
mod lexer;
#[path = "support/repo_files.rs"]
mod repo_files;
#[path = "support/repo_path.rs"]
mod repo_path;
#[path = "support/repo_root.rs"]
mod repo_root;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use repo_files::files_under;
use repo_path::rel;
use repo_root::repo_root;

// ---------------------------------------------------------------------------------------------
// What the scan reads
// ---------------------------------------------------------------------------------------------

/// Committed trees that ship or build the product. Written out rather than discovered, for the
/// same reason `hygiene.rs` writes its list: `tools/` and `docs/` exist on the maintainer's
/// machine and in no checkout, so a scan that walked the root would be green in CI and red here.
const SCANNED_TREES: &[&str] = &["crates", "gui"];

const SCANNED_EXTENSIONS: &[&str] = &["rs", "cs"];

// ---------------------------------------------------------------------------------------------
// Register 1: names with no legitimate place here
// ---------------------------------------------------------------------------------------------

/// Clients and helpers that exist to talk to a network. There is no file in this workspace that
/// may carry one, so the name itself is the finding.
///
/// The Windows entries matter more than the crate names: a Rust HTTP client would also show up as
/// a new dependency, but `WinHttpOpen` through the `windows` crate would not, because that crate
/// is already a dependency. It would only need a new feature in the root manifest, which is
/// exactly what the feature check below refuses.
const FORBIDDEN: &[(&str, &str)] = &[
    ("reqwest", "HTTP client"),
    ("ureq", "HTTP client"),
    ("isahc", "HTTP client"),
    ("attohttpc", "HTTP client"),
    ("hyper::", "HTTP library"),
    ("WinHttp", "WinHTTP, the Windows HTTP stack"),
    ("InternetOpen", "WinINet, the other Windows HTTP stack"),
    ("URLDownloadToFile", "a one-call downloader"),
    ("HttpClient", "the .NET HTTP client"),
    ("WebClient", "the older .NET HTTP client"),
    ("WebRequest", "the oldest .NET HTTP client"),
    ("System.Net.Http", "the .NET HTTP namespace"),
    ("System.Net.Sockets", "the .NET socket namespace"),
    ("Dns.", "a name lookup, which is a network round trip"),
    ("Win32_Networking", "a networking feature of the windows crate"),
];

// ---------------------------------------------------------------------------------------------
// Register 2: names that are legitimate in named places and nowhere else
// ---------------------------------------------------------------------------------------------

/// Reaching outside this process. Legitimate somewhere, and the register below says where.
const WATCHED: &[(&str, &str)] = &[
    ("TcpStream", "socket"),
    ("TcpListener", "socket"),
    ("UdpSocket", "socket"),
    ("std::net", "socket"),
    ("Command::new", "spawn"),
    ("Process.Start", "spawn"),
    ("ProcessStartInfo", "spawn"),
    ("UseShellExecute = true", "shell-open"),
    ("ws2_32", "winsock"),
];

/// Every place a watched name is allowed, and why. A use anywhere else fails, and an entry naming
/// code that is gone fails too - a register that keeps a dead permission is a register nobody has
/// read since the code moved.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "crates/cli/src/cdp/mod.rs",
        "socket",
        "the Chromium debug port on this machine: the tool checks the endpoint is the loopback \
         host and the port it was given before it speaks to it",
    ),
    (
        "crates/cli/src/cdp/ws.rs",
        "socket",
        "the WebSocket client for that same local debug port",
    ),
    (
        "crates/cli/src/run/mod.rs",
        "spawn",
        "launching the core process the driver speaks the protocol to",
    ),
    (
        "crates/cli/src/service_guard.rs",
        "spawn",
        "starts this program itself a second time, as the process that puts the Windows services of a session \
         back when the core is gone (ADR-40). They speak through a pipe, and it asks the service manager of \
         this machine and nothing else",
    ),
    (
        "crates/cli/tests/cdp_conformance.rs",
        "spawn",
        "the conformance test runs the built binary. Test files are scanned rather than excluded, \
         because a test can reach the network in CI as easily as the product can on a desktop",
    ),
    (
        "crates/cli/src/cdp_discover.rs",
        "socket",
        "a unit test binds a loopback listener in its own process, to see the engine discovery leave \
         the application's own server alone and still ask on the port reserved for Qt. Nothing \
         connects past this machine, and the listener closes with the test",
    ),
    (
        "crates/cli/tests/listeners.rs",
        "socket",
        "binds a loopback listener on a port the system picks, so the mechanism's read of the          local TCP table can be seen to name this process and that port. Nothing connects to it          and it is closed before the test ends",
    ),
    (
        "crates/cli/src/cdp/shim_exec.rs",
        "spawn",
        "the time shim's execution tests (R5-A10) run Node on a scenario file the test wrote, a JS scope \
         whose clocks and timers the scenario drives itself. The scenario opens nothing and reaches \
         nothing past this machine",
    ),
    (
        "crates/cli/tests/services.rs",
        "spawn",
        "runs the built binary where it refuses a Windows service, lists the ones there are, or is the process \
         that puts them back and has no plan to follow. It asks the service manager of this machine and \
         reaches nothing past it",
    ),
    (
        "crates/cli/tests/dry_run.rs",
        "spawn",
        "the dry-run guard runs the built binary: with --dry-run, which must start nothing and must \
         refuse what a real run refuses, and without it, which must start the target or fail to \
         launch a file Windows will not start - the real runs are what prove the plans can fail. \
         None reaches past this machine",
    ),
    (
        "crates/cli/tests/run_commands.rs",
        "spawn",
        "runs the built binary on a session steered from its standard input, with the test binary \
         itself as the target: it waits for a file in the temporary folder and reads the clock. The \
         commands and their answers go through pipes, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/core_choice.rs",
        "spawn",
        "runs copies of the built 64-bit and 32-bit binaries from a temporary folder, on the system's \
         32-bit command interpreter told to exit at once, to see which core runs the session. Nothing \
         reaches past this machine",
    ),
    (
        "crates/cli/tests/batch_script.rs",
        "spawn",
        "runs the built binary on a batch script in a scratch folder, to see the arguments reach the \
         script as they were given, a launch the interpreter would not run refused before anything \
         starts, and a script that starts a program and ends leave the session to that program. The \
         scripts only write files beside themselves and wait by pinging the loopback address, and \
         nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/powershell_script.rs",
        "spawn",
        "runs the built binary on a PowerShell script in a scratch folder, to see the date and the arguments \
         the script reads, and a script Windows blocks refused before anything starts. The scripts only \
         write files beside themselves, and nothing reaches past this machine",
    ),
    (
        "crates/cli/src/requires.rs",
        "spawn",
        "a test asks the PowerShell of this Windows to read random scripts, never to run them, and compares \
         what it says they require with what this crate reads. They go through a file in the temporary \
         folder, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/usage.rs",
        "spawn",
        "runs the built binary to ask it for help and to give it a flag without a value, and reads \
         what it answers. It starts no target and reaches nothing past this machine",
    ),
    (
        "crates/cli/tests/site_reference.rs",
        "spawn",
        "runs the built binary to read its help, the presets and calendars it loads, and what calc, \
         presets, calendars and a dry run write with --json, so the documentation pages can be held \
         to it. The dry run starts nothing, the files it reads are the repository's and one the test \
         writes, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/calc_cli.rs",
        "spawn",
        "runs the built binary's calculator, which starts nothing and reads only this machine's \
         clock and the catalogue files the test writes, to read how it refuses an argument, which \
         zone it counts today in and how it loads or refuses a calendar and a preset",
    ),
    (
        "crates/cli/tests/components.rs",
        "spawn",
        "runs `cargo metadata --locked` to read which dependency edges are normal, so that nothing \
         excused as build-time or test-only is found in what ships. Cargo reads its local registry \
         and fetches from crates.io only a package the lockfile pins and the cache lacks, as the \
         build before it does. The product's binary is not involved",
    ),
    (
        "crates/cli/tests/closed_output.rs",
        "spawn",
        "runs the built binary with its output or its error stream closed, to see it keep the exit \
         code it would give with somebody reading. One case drives a session on the command \
         interpreter, which pings the loopback address, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/evidence_file.rs",
        "spawn",
        "runs the built binary on the command interpreter, which pings the loopback address, with \
         the old evidence file held open, to see a verdict whose evidence could not take its path \
         end with exit code 8. Nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/target_console.rs",
        "spawn",
        "runs the built binary on the command interpreter, which prints a line, reads its input and \
         pings the loopback address, to see the target stay off the protocol: its line on stderr, \
         none of it among the events, and the end of the session reaching the core. Nothing reaches \
         past this machine",
    ),
    (
        "crates/cli/tests/session_clock.rs",
        "spawn",
        "runs the command interpreter twice, once alone as the control and once under a session \
         through the built binary, and reads the date it wrote to a scratch file. Neither reaches \
         past this machine",
    ),
    (
        "crates/cli/tests/session_zone.rs",
        "spawn",
        "runs Windows PowerShell twice, once alone as the control and once under a session through \
         the built binary, with a probe script that compiles its one declaration using the C# \
         compiler the .NET Framework ships with and writes the zone it read to a scratch file. \
         It also runs its own test binary under a session to read the TZ it was given. Nothing \
         reaches past this machine",
    ),
    (
        "crates/cli/tests/quick_exit.rs",
        "spawn",
        "runs the built binary with programs that end at once: three from the system folder (the \
         command interpreter told to exit, the same interpreter starting its 32-bit copy told to exit, \
         and rundll32 with nothing to run) and three the test writes to a scratch folder, a few bytes \
         each that end at once and import one function from KERNEL32.dll. None reaches past this machine",
    ),
    (
        "crates/cli/tests/hand_off.rs",
        "spawn",
        "runs the built binary four times over the Windows Script Host from the system folder, with \
         scripts this test writes that wait, or show a message box that closes itself, and end - plus a \
         second copy of the same host waiting outside the session, and taskkill by pid for the one a \
         cut-off session left running. None reaches past this machine",
    ),
    (
        "crates/cli/tests/web_engine_start.rs",
        "spawn",
        "runs the built binary five times over a script that starts copies of the command interpreter \
         under the browser's file name, which print their own command line, with two more copies waiting \
         outside the session for input. No web engine runs and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/started_outside.rs",
        "spawn",
        "runs the built binary twice over a script that has WMI on this machine start a copy of the \
         command interpreter, which pings the loopback address. Neither reaches past this machine",
    ),
    (
        "crates/cli/tests/duration_axis.rs",
        "spawn",
        "runs this test binary's own ignored probe twice, once alone as the control and once under a \
         session through the built binary, and reads the tick rate it wrote to a scratch file. \
         Neither reaches past this machine",
    ),
    (
        "crates/cli/tests/running_timers.rs",
        "spawn",
        "runs this test binary's own ignored probe twice, under a session through the built binary, and \
         reads which of its timers fired from a scratch file. Neither reaches past this machine",
    ),
    (
        "crates/cli/tests/time_limits.rs",
        "spawn",
        "runs this test binary's own ignored probe twice, under a session through the built binary, and \
         reads which of its waits ran out from a scratch file. Neither reaches past this machine",
    ),
    (
        "crates/cli/tests/session_end.rs",
        "spawn",
        "runs this test binary's own ignored probe twice, once alone as the control and once under a \
         session that ends before the probe does, and reads the rates and steps it wrote to a scratch \
         file. Neither reaches past this machine",
    ),
    (
        "crates/cli/tests/attach.rs",
        "spawn",
        "runs this test binary's own ignored probe, which reads its clocks and writes a scratch file, and the \
         built binary twice to join it while it runs, and twice more for a program that is not there. None \
         reaches past this machine",
    ),
    (
        "crates/cli/tests/network_observer.rs",
        "spawn",
        "runs this test binary's own ignored probe twice, once alone as the control and once under a \
         session through the built binary. Neither reaches past this machine",
    ),
    (
        "crates/cli/tests/session_identity.rs",
        "spawn",
        "runs this test binary's own ignored probe under a session through the built binary, and the \
         probe starts itself once more as its child after the session has ended - in one test while a \
         second session runs the same probe, which only waits. All of them only write a scratch file, \
         and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/core_lost.rs",
        "spawn",
        "runs this test binary's own ignored probe under a session through the built binary, and the \
         probe ends the core that started it, which is a process of that same session. It only writes \
         a scratch file, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/loader_failure.rs",
        "spawn",
        "runs three sessions through the built binary: one on a copy of this test binary whose imported \
         library was renamed, which ends while Windows loads it, one on this test binary's own ignored \
         probe, which writes the error mode it runs with to a scratch file, and one on a probe that starts \
         that broken copy as its child and writes how it ended. Nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/debugged_child.rs",
        "spawn",
        "runs one session through the built binary on this test binary's own ignored probe, which starts \
         the same binary twice under its own debugger and answers the children's debug events until they \
         exit. Each child only writes the clock it reads to a scratch file, and nothing reaches past this \
         machine",
    ),
    (
        "crates/cli/tests/held_exit.rs",
        "spawn",
        "runs five sessions through the built binary, each on a copy of this test binary whose header names \
         it a windowed program, written to a scratch directory. One copy starts a second copy from the same \
         directory, and one more runs outside the session until the test ends it. Each copy only waits and \
         ends, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/injection_budget.rs",
        "spawn",
        "runs two sessions through the built binary on this test binary's own ignored probe: one that holds \
         its own start and the hook's load, and one that starts such a copy of itself as its child. Each copy \
         only waits and ends with a code, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/process_start.rs",
        "spawn",
        "runs this test binary's own ignored probe under a session through the built binary, and the probe \
         starts itself three times more as its children, twice held suspended and resumed. Each copy only reads \
         the clock and which thread started its process, and ends with a code. Nothing reaches past this \
         machine",
    ),
    (
        "crates/cli/tests/crt_zone.rs",
        "spawn",
        "runs this test binary's own ignored probe twice, once alone as the control and once under a session \
         through the built binary. The probe loads two C runtimes of the system, reads the local time from \
         each and writes it to a file. Nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/squirrel_starter.rs",
        "spawn",
        "runs the built binary on a copy of this test binary laid out as an installer's starter in a scratch \
         folder, beside copies in two version folders. Each copy runs only its ignored probe, which writes \
         the path it runs from and its working folder to a file. Nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/gecko_sandbox.rs",
        "spawn",
        "runs this test binary's own ignored probe alone as the control and under sessions through the \
         built binary, itself and a copy of it in a scratch folder. The probe only reads its environment \
         and writes which of the sandbox variables it was given to a file. Nothing reaches past this \
         machine",
    ),
    (
        "crates/cli/tests/target_exit.rs",
        "spawn",
        "runs this test binary's own ignored probe under a session through the built binary, and the probe \
         only reads the clock, waits and ends with a chosen code. Nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/starter_exit.rs",
        "spawn",
        "runs this test binary's own ignored probe under a session through the built binary. The probe starts \
         the same binary's second probe and ends while it is starting, and that one writes the clock it read \
         to a scratch file. Nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/launch_job.rs",
        "spawn",
        "runs this test binary under a session through the built binary, and a callback in it ends the \
         core that started it while the core is still starting it. It only writes a scratch file, and \
         nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/hook_integrity.rs",
        "spawn",
        "runs this test binary's own ignored probe twice per case, once alone as the control and once \
         under a session through the built binary, and the probe starts itself once more as its child \
         through CreateProcessW. They only call clock and timer functions, free the hook library and \
         write a scratch file, and nothing reaches past this machine",
    ),
    (
        "crates/cli/tests/network_observer.rs",
        "socket",
        "binds a loopback listener on a port the system picks, and the probe connects to that port \
         alone, which is the one thing the connection observer can be seen to count. Nothing is \
         sent, and the listener is closed before the test ends",
    ),
    (
        "crates/cli/tests/network_observer.rs",
        "winsock",
        "declares the Winsock functions the probe connects through - WSAConnect and ConnectEx, the \
         two ways to connect that never call the connect export - against the same loopback \
         listener",
    ),
    (
        "crates/ctl/src/lib.rs",
        "winsock",
        "the channel table names ws2_32 as the module of the socket wait (ChannelModule::late_dll, \
         R5-A11), so the injected library can look it up to OBSERVE the target's own socket waits, \
         never to load it. The library counts the target's own connection attempts in ntdll. \
         Counting somebody else's call is the opposite of making one, and the audit reports a \
         connection as a suspected server time source",
    ),
    (
        "gui/ChronoMock.Protocol.Tests/BinaryImportsTests.cs",
        "winsock",
        "the binary layer of this same guard, which names the module in order to REFUSE it. It reads \
         the import table of every release binary and asserts that ws2_32 is linked by chrono.exe \
         and by nothing else - least of all by chrono_hook.dll, which observes connections without \
         linking it. Naming a module in a register is the opposite of opening one",
    ),
    (
        "crates/cli/tests/msi.rs",
        "spawn",
        "the installer guard runs packaging/build-msi.ps1 under PowerShell 7 to render the installer source \
         and to ask its refusals, with arguments it chose and on a fixture package in a scratch folder. \
         Nothing is built, installed or downloaded, and WiX is kept out of its reach",
    ),
    (
        "crates/cli/tests/feeds.rs",
        "spawn",
        "the packages guard runs packaging/build-feeds.ps1 under PowerShell 7 to ask its refusals, and \
         PowerShell to build the release folders it asks them of, in a scratch folder: this build's \
         chrono.exe packed into two archives and a copy of pwsh.exe as the installer. Nothing is \
         downloaded, installed or submitted",
    ),
    (
        "crates/cli/tests/linked_start.rs",
        "spawn",
        "the link test runs this build's chrono.exe through a symbolic link to a scratch copy of the package, \
         once for its calendars and once for a session on this test binary as the target. Nothing is \
         downloaded or installed",
    ),
    (
        "gui/ChronoMock.Protocol/CoreClient.cs",
        "spawn",
        "the window launches the core process, exactly as the command line does",
    ),
    (
        "gui/ChronoMock.Protocol/OneShotEngine.cs",
        "spawn",
        "the same launch for a one-shot question to the core: a calculation, the preset catalogue \
         (`chrono presets`) and the About window's component register (`chrono license --components`). \
         One place since R4/18 - the calculator and the licence query each wrote it out, and the copies \
         had already parted once (R4-N50)",
    ),
    (
        "gui/ChronoMock.App/ExternalLinks.cs",
        "spawn",
        "the support and repository links in the title bar and the About window's licence fallback, \
         handed to the shell so that the browser the user already chose is what opens them. Every \
         destination is a constant in that file and no caller supplies one, which is what stops a \
         shell-open from being a way to start anything: the argument cannot come from a dropped file, \
         a recent target or a preset",
    ),
    (
        "gui/ChronoMock.App/ExternalLinks.cs",
        "shell-open",
        "the same links, and the only shell-open in the product. They are the only controls that lead \
         off this machine, and they lead there only when somebody presses one. The application still \
         opens no connection of its own, nothing it measured about the target goes anywhere, and each \
         title-bar button names its address in its tooltip before it is pressed - a tool that promises \
         to stay offline has to be the one to raise this, rather than let a user discover it",
    ),
];

/// Crates that must never reach outside their own process at all, whatever the register says.
///
/// `chrono-hook` is loaded into a program somebody else wrote. `chrono-mech`, `chrono-ctl`,
/// `chrono-core`, the date library `chronomock` and `chrono-proto` are the layers beneath the
/// interface. A socket or a spawn in
/// any of them would be a different product. The winsock grant above is deliberately narrow: it
/// permits naming the module, never opening one.
const SILENT_CRATES: &[&str] = &[
    "crates/hook",
    "crates/mech",
    "crates/ctl",
    "crates/core",
    "crates/dates",
    "crates/proto",
    "crates/site",
];

// ---------------------------------------------------------------------------------------------
// The scan itself, as a pure function over one file's text
// ---------------------------------------------------------------------------------------------

/// One finding: what kind of rule was broken, the name that broke it, and the line.
type Finding = (&'static str, String, usize);

/// A source without its comments, line for line, so a rule can be WRITTEN ABOUT in prose without being
/// reported. `chrono-hook` explains ws2_32 at length in comments and must not fail for it. The literals
/// stay: a library loaded by its name is named in one.
fn without_comments(source: &str, rel: &str) -> String {
    lexer::code_mask(source, rel.ends_with(".cs"), true)
}

/// Every finding in one file. A pure function over text so the canary can point it at code that is
/// not in the repository at all.
fn findings(source: &str, rel: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    for (number, line) in without_comments(source, rel).lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        for (name, what) in FORBIDDEN.iter().copied() {
            if line.contains(name) {
                out.push(("forbidden", format!("{name} ({what})"), number + 1));
            }
        }
        for (name, kind) in WATCHED.iter().copied() {
            if !line.contains(name) {
                continue;
            }
            let permitted = ALLOWED
                .iter()
                .any(|(file, allowed_kind, _)| *file == rel && *allowed_kind == kind);
            if !permitted {
                out.push(("unregistered", format!("{name} ({kind})"), number + 1));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Reading the workspace
// ---------------------------------------------------------------------------------------------

fn scanned_files() -> Vec<PathBuf> {
    SCANNED_TREES.iter().flat_map(|tree| files_under(&repo_root().join(tree), SCANNED_EXTENSIONS)).collect()
}

/// This file names every rule it enforces, so it would report itself as the violation.
fn is_this_file(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()) == Some("network.rs")
}

// ---------------------------------------------------------------------------------------------
// N1. Nothing reaches the network outside the register
// ---------------------------------------------------------------------------------------------

#[test]
fn nothing_reaches_the_network_outside_the_named_exceptions() {
    let files = scanned_files();
    let mut offenders = Vec::new();
    for path in &files {
        if is_this_file(path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let name = rel(path);
        for (kind, detail, line) in findings(&text, &name) {
            offenders.push(format!("{name}:{line} {kind}: {detail}"));
        }
    }

    // The canary every scan here carries: one that reads nothing finds nothing and looks exactly
    // like one that works.
    assert!(
        files.len() >= 60,
        "the network scan read only {} files - it is looking in the wrong place",
        files.len()
    );
    assert!(
        offenders.is_empty(),
        "the product promises it never reaches the network. Either this is a mistake, or the \
         register at the top of this file needs an entry saying why it is not: {offenders:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// N2. The injected library and the layers beneath the interface are silent
// ---------------------------------------------------------------------------------------------

#[test]
fn the_injected_library_and_the_core_layers_open_nothing() {
    let mut offenders = Vec::new();
    let mut read = 0usize;
    for path in scanned_files() {
        if is_this_file(&path) {
            continue;
        }
        let name = rel(&path);
        if !SILENT_CRATES.iter().any(|c| name.starts_with(c)) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        read += 1;
        for (number, line) in without_comments(&text, &name).lines().enumerate() {
            // Naming ws2_32 is granted to the hook and the control section, because intercepting
            // the target's connect is what the audit is for. Opening one is not, and these are the
            // spellings that would do it.
            for name_to_ban in ["TcpStream", "TcpListener", "UdpSocket", "std::net", "Command::new"]
            {
                if line.contains(name_to_ban) {
                    offenders.push(format!("{name}:{} opens {name_to_ban}", number + 1));
                }
            }
        }
    }

    assert!(read >= 10, "the silent-crate scan read only {read} files");
    assert!(
        offenders.is_empty(),
        "chrono-hook runs inside a program somebody else wrote, and the layers beneath the \
         interface have no business outside their own process: {offenders:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// N3. No dependency is a network client
// ---------------------------------------------------------------------------------------------

#[test]
fn no_dependency_is_a_network_client() {
    let lock = std::fs::read_to_string(repo_root().join("Cargo.lock")).expect("Cargo.lock is read");
    let names: BTreeSet<&str> = lock
        .lines()
        .filter_map(|l| l.strip_prefix("name = "))
        .map(|n| n.trim_matches('"'))
        .collect();

    // Whole crates whose purpose is to speak to a network. A transitive one arrives the same way a
    // direct one does, and Cargo.lock is where both become visible.
    const NETWORK_CRATES: &[&str] = &[
        "reqwest", "hyper", "ureq", "isahc", "attohttpc", "surf", "awc", "curl", "curl-sys",
        "tokio", "async-std", "smol", "rustls", "native-tls", "openssl", "trust-dns-resolver",
        "hickory-resolver", "tungstenite", "tokio-tungstenite", "socket2", "mio",
    ];
    let found: Vec<&str> =
        NETWORK_CRATES.iter().copied().filter(|c| names.contains(c)).collect();

    assert!(
        names.len() >= 20,
        "the dependency scan read only {} package names from Cargo.lock",
        names.len()
    );
    assert!(
        found.is_empty(),
        "a dependency that can speak to a network arrived in the tree. The Chromium mode uses \
         std::net directly and deliberately, precisely so that no such crate is needed: {found:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// N4. The windows crate enables no networking feature
// ---------------------------------------------------------------------------------------------

/// The windows-crate features under the network prefix that ARE allowed: where each is enabled, its name and its
/// reason. `GetExtendedTcpTable` lists the sockets this machine's processes hold, with the owning pid -
/// the mechanism reads it to find the DevTools port an embedded web engine opened inside the
/// session's own process family. It reads a table and opens nothing: the connection to that port
/// is made by the registered socket code in `cdp/`, after the same loopback-and-port check every
/// other endpoint passes.
const ALLOWED_NETWORK_FEATURES: &[(&str, &str, &str)] = &[
    (
        "Cargo.toml/workspace/dependencies/windows/features",
        "Win32_NetworkManagement_IpHelper",
        "the local TCP table with owning pids, read to find an embedded engine's debug port",
    ),
    (
        "crates/cli/Cargo.toml/dev-dependencies/windows/features",
        "Win32_Networking_WinSock",
        "the wait on socket events, which `tests/time_limits.rs` calls inside a session - for the tests alone, so no \
         program anybody is given is built with it",
    ),
];

/// Every networking feature of the windows crate that is named anywhere under `value`, with the path to it. Any
/// text of the manifest and not only a dependency's own list, because a `[features]` section turns one on as well,
/// as `windows/Win32_...`.
///
/// The prefix covers both `Win32_Networking` (sockets, WinSock) and `Win32_NetworkManagement` (the IP helper API
/// among others). A feature that reads a kernel table is not a feature that opens a connection, and the register
/// says so rather than leaving the prefix check to guess.
fn networking_features(at: &str, value: &toml::Value, found: &mut BTreeSet<(String, String)>) {
    match value {
        toml::Value::String(text) => {
            let feature = text.rsplit('/').next().unwrap_or(text);
            if ["Win32_Network", "Win32_Web"].iter().any(|prefix| feature.starts_with(prefix)) {
                found.insert((at.to_string(), feature.to_string()));
            }
        }
        toml::Value::Array(items) => items.iter().for_each(|item| networking_features(at, item, found)),
        toml::Value::Table(table) => {
            table.iter().for_each(|(key, inner)| networking_features(&format!("{at}/{key}"), inner, found));
        }
        _ => {}
    }
}

/// The features are enumerated one by one in the manifests, which is what makes this cheap: reaching WinHTTP
/// through the windows crate needs a new line there, in the root or in any one crate, and this is what refuses it.
#[test]
fn the_windows_crate_enables_no_networking_feature() {
    let parsed = |text: &str| toml::Value::Table(toml::from_str(text).expect("a manifest is TOML"));
    let mut manifests = files_under(&repo_root().join("crates"), &["toml"]);
    manifests.retain(|path| path.file_name().is_some_and(|name| name == "Cargo.toml"));
    manifests.push(repo_root().join("Cargo.toml"));
    assert!(manifests.len() >= 8, "the scan found only {} manifests", manifests.len());

    let mut found = BTreeSet::new();
    for path in &manifests {
        let text = std::fs::read_to_string(path).expect("a manifest is read");
        networking_features(&rel(path), &parsed(&text), &mut found);
    }
    let allowed: BTreeSet<(String, String)> =
        ALLOWED_NETWORK_FEATURES.iter().map(|(at, feature, _)| (at.to_string(), feature.to_string())).collect();
    assert_eq!(
        found, allowed,
        "on the left the networking features of the windows crate that are enabled, on the right the ones the \
         register allows - enabling one is a decision, and an entry nothing needs any more goes"
    );

    // The places one could come in by, a crate's own list being the one this used to miss.
    let everywhere = parsed(
        "[dependencies]\nwindows = { version = \"1\", features = [\"Win32_Networking_WinHttp\", \"Win32_System_IO\"] }\n\
         [target.'cfg(windows)'.dependencies.windows]\nfeatures = [\"Win32_Web_InternetExplorer\"]\n\
         [features]\nextra = [\"windows/Win32_Networking_WinInet\"]\n",
    );
    let mut caught = BTreeSet::new();
    networking_features("canary", &everywhere, &mut caught);
    let caught: Vec<&str> = caught.iter().map(|(_, feature)| feature.as_str()).collect();
    assert_eq!(caught, ["Win32_Networking_WinHttp", "Win32_Networking_WinInet", "Win32_Web_InternetExplorer"]);
}

// ---------------------------------------------------------------------------------------------
// N5. The register describes code that exists
// ---------------------------------------------------------------------------------------------

#[test]
fn every_registered_exception_still_names_live_code() {
    let root = repo_root();
    let mut stale = Vec::new();
    for (file, kind, _reason) in ALLOWED.iter().copied() {
        let path = root.join(file);
        if !path.is_file() {
            stale.push(format!("{file} is gone but still holds a {kind} permission"));
            continue;
        }
        let code = without_comments(&std::fs::read_to_string(&path).expect("registered file is read"), file);
        let still_uses = WATCHED
            .iter()
            .filter(|(_, k)| *k == kind)
            .any(|(name, _)| code.contains(name));
        if !still_uses {
            stale.push(format!("{file} no longer uses anything of kind '{kind}'"));
        }
    }
    assert!(
        stale.is_empty(),
        "a permission outlived the code it was granted for. A register that keeps dead entries is \
         one nobody has read since the code moved: {stale:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// N6. The canary, in both directions
// ---------------------------------------------------------------------------------------------

/// Code this scanner exists to reject, one case per shape. A canary that only tries the spelling
/// the author had in mind proves nothing about the ones they did not.
const BAD_CODE: &[(&str, &str, &str)] = &[
    ("an HTTP client crate", "let c = reqwest::blocking::Client::new();", "forbidden"),
    ("the other one", "let r = ureq::get(\"x\").call();", "forbidden"),
    ("WinHTTP through the windows crate", "unsafe { WinHttpOpen(None) };", "forbidden"),
    ("WinINet, the other stack", "unsafe { InternetOpenW(None) };", "forbidden"),
    ("a one-call downloader", "URLDownloadToFileW(ptr, url, path);", "forbidden"),
    ("the .NET HTTP client", "var client = new HttpClient();", "forbidden"),
    ("its older form", "using var wc = new WebClient();", "forbidden"),
    ("a .NET name lookup", "var ip = Dns.GetHostAddresses(host);", "forbidden"),
    ("a socket in a file with no permission", "let s = TcpStream::connect(addr)?;", "unregistered"),
    ("a listener", "let l = TcpListener::bind(addr)?;", "unregistered"),
    ("a datagram socket", "let u = UdpSocket::bind(addr)?;", "unregistered"),
    ("the module path spelling", "use std::net::ToSocketAddrs;", "unregistered"),
    ("spawning a process", "Command::new(\"curl\").arg(url).spawn()?;", "unregistered"),
    ("spawning one from the window", "Process.Start(psi);", "unregistered"),
    ("handing a URL to the shell", "psi.UseShellExecute = true;", "unregistered"),
    // A line that begins with `*` is an assignment through a reference, not the inside of a comment.
    ("a socket stored through a reference", "*slot = TcpStream::connect(addr)?;", "unregistered"),
    ("a client after an address in the same line", "Get(\"https://a.example\", new HttpClient());", "forbidden"),
    ("a socket after a comment in the same line", "/* why */ let s = TcpStream::connect(addr)?;", "unregistered"),
];

#[test]
fn the_scanner_catches_every_shape_it_exists_to_catch() {
    let mut missed = Vec::new();
    for (label, source, want) in BAD_CODE.iter().copied() {
        let kinds: BTreeSet<&str> =
            findings(source, "crates/cli/src/nowhere.rs").iter().map(|(k, _, _)| *k).collect();
        if !kinds.contains(want) {
            missed.push(format!("{label} -> saw {kinds:?}, wanted {want}"));
        }
    }
    assert!(
        missed.is_empty(),
        "the scanner missed a shape it exists to catch. A guard that has only ever seen clean code \
         has been shown to run, not to look: {missed:?}"
    );
}

#[test]
fn ordinary_code_and_prose_raise_no_finding() {
    // The negative half of the same claim. A scanner that flagged everything would satisfy the
    // canary above and be useless - and the prose case is not hypothetical, because chrono-hook
    // discusses ws2_32 and the connect hook at length in comments.
    let clean = "\
        // The audit counts the target's own connect (ws2_32) so a server time source is visible.\n\
        /// Spawning is not done here - see crates/cli/src/run/mod.rs for Command::new.\n\
        let moment = zone.to_utc(local)?;\n\
        let count = coverage.calls_for(Channel::GetSystemTime);\n";
    let found = findings(clean, "crates/dates/src/calc.rs");
    assert!(found.is_empty(), "ordinary code and prose raised a finding: {found:?}");
}

#[test]
fn a_registered_file_may_use_what_it_was_granted_and_nothing_more() {
    // The register is per file AND per kind, which is the half most easily got wrong. The Chromium
    // socket file may open a socket, and may still not spawn a process.
    let socket_use = "let stream = TcpStream::connect((host, port))?;";
    assert!(
        findings(socket_use, "crates/cli/src/cdp/mod.rs").is_empty(),
        "the registered socket file was refused its own socket"
    );

    let spawn_use = "Command::new(browser).spawn()?;";
    let refused = findings(spawn_use, "crates/cli/src/cdp/mod.rs");
    assert!(
        refused.iter().any(|(kind, _, _)| *kind == "unregistered"),
        "a file granted a socket was also allowed to spawn, which the register does not say"
    );
}
