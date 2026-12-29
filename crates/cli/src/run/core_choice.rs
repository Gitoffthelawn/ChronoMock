//! Which core runs a session: this one, or the core of the other bitness that ships beside it.
//!
//! A hook cannot cross bitness, so a 32-bit target needs the 32-bit core and a 64-bit target the 64-bit
//! one. Both cores ship together - the command-line package keeps the x86 core in `x86\` beside the x64
//! one, and the window's package keeps `core\x64\` beside `core\x86\` - so `chrono run` starts the one
//! the target needs, and whoever calls it (a person, a script, the JavaScript and Python packages) does
//! not have to know which that is (docs/08 section 9).
//!
//! The target's bitness is read from its file (`pe::starts_as`), by the rule the window applies before it
//! picks a core. The core stays the gate: it asks the started process itself (`IsWow64Process2`, R2-S1),
//! so a file read wrong here, or a target with no core of its bitness beside this one, ends in the
//! refusal `target.bitness_mismatch` a core of the wrong bitness gives, and in nothing worse.

use std::path::{Path, PathBuf};

use crate::cli::Bitness;
use crate::own_path::folder_named;
use crate::pe::{StartsAs, MACHINE_AMD64, MACHINE_I386};

/// The name every package gives the program.
const CORE_EXE: &str = "chrono.exe";

/// The core a session runs on, and what it was chosen by.
#[derive(Clone)]
pub(super) struct CoreChoice {
    /// The executable started as the core.
    pub(super) exe: PathBuf,
    /// Its bitness, by the folder it ships in. The core states its own in `ready`.
    pub(super) bitness: Bitness,
    /// The bitness the target starts at, as its file gives it. `None` for a Chromium target, which gets
    /// no hook, for a batch script and for a script Windows PowerShell runs, whose interpreter starts at
    /// the core's own bitness, and for a file this could not read.
    pub(super) target: Option<Bitness>,
}

/// The core for a session that starts `program`, with this executable at `own_exe`. `chromium` is the
/// core's own choice of the CDP path for that program (`cdp::is_chromium_target`). For a script PowerShell
/// 7 runs, `program` is that PowerShell (`powershell::image_of`), which is installed at one bitness.
pub(super) fn choose(own_exe: &Path, program: &Path, chromium: bool) -> CoreChoice {
    let native = chrono_mech::native_machine();
    let target = if chromium || chrono_mech::is_batch_script(program) || chrono_mech::is_powershell_script(program) {
        None
    } else {
        target_bitness(crate::pe::starts_as(program), native)
    };
    with_target(own_exe, target, native)
}

/// The core for a session on the running program `pid`, by what the process runs as, which its file need not
/// say.
pub(super) fn choose_for_running(own_exe: &Path, pid: u32) -> CoreChoice {
    choose_for_machine(own_exe, chrono_mech::machine_of(pid))
}

/// The core for a session on something that runs as `machine`, where that is known.
pub(super) fn choose_for_machine(own_exe: &Path, machine: Option<u16>) -> CoreChoice {
    let target = machine.and_then(|machine| match machine {
        MACHINE_I386 => Some(Bitness::X86),
        MACHINE_AMD64 => Some(Bitness::X64),
        _ => None,
    });
    with_target(own_exe, target, chrono_mech::native_machine())
}

fn with_target(own_exe: &Path, target: Option<Bitness>, native: Option<u16>) -> CoreChoice {
    let (exe, bitness) = core_for(own_exe, Bitness::this(), target, native != Some(MACHINE_I386));
    CoreChoice { exe, bitness, target }
}

/// The bitness a program starts at, from what its file says and the machine the system runs natively. A
/// .NET program built for any processor starts at the system's, and on a processor neither core is built
/// for that is no bitness of ours.
fn target_bitness(starts: Option<StartsAs>, native: Option<u16>) -> Option<Bitness> {
    match starts? {
        StartsAs::X86 => Some(Bitness::X86),
        StartsAs::X64 => Some(Bitness::X64),
        StartsAs::System => match native? {
            MACHINE_I386 => Some(Bitness::X86),
            MACHINE_AMD64 => Some(Bitness::X64),
            _ => None,
        },
    }
}

/// The executable and bitness of the core for a target of bitness `target`: the other core when the
/// target needs it, it is there, and the system runs it, otherwise this one. A 64-bit core would not even
/// start on a 32-bit system, while this one at least gives the refusal that names the fault.
fn core_for(own_exe: &Path, own: Bitness, target: Option<Bitness>, system_runs_64_bit: bool) -> (PathBuf, Bitness) {
    target
        .filter(|&wanted| wanted != own && (wanted == Bitness::X86 || system_runs_64_bit))
        .and_then(|wanted| Some((sibling_core(own_exe.parent()?, own)?, wanted)))
        .filter(|(exe, _)| exe.is_file())
        .unwrap_or_else(|| (own_exe.to_path_buf(), own))
}

/// Where the core of the other bitness ships, for a core of bitness `own` in the folder `own_dir`. The
/// layouts are matched by their exact folder names, as the catalogue lookup matches the window's
/// (`calendar.rs`), so no other folder near an executable is ever taken for a core:
///
/// - the window's package: `core\x64\` and `core\x86\` side by side,
/// - the command-line package and the program packages: x64 at the root, x86 in `x86\`.
fn sibling_core(own_dir: &Path, own: Bitness) -> Option<PathBuf> {
    let parent = own_dir.parent();
    let in_window_package = folder_named(own_dir, &[own.label()]) && parent.is_some_and(|core| folder_named(core, &["core"]));
    let dir = match own {
        _ if in_window_package => parent?.join(own.other().label()),
        Bitness::X64 => own_dir.join("x86"),
        Bitness::X86 if folder_named(own_dir, &["x86"]) => parent?.to_path_buf(),
        Bitness::X86 => return None,
    };
    Some(dir.join(CORE_EXE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program built for any processor starts at the system's bitness, and on a processor neither
    /// core is built for it has none of ours. A file that pins its bitness keeps it on every system.
    #[test]
    fn a_target_starts_at_the_bitness_its_file_and_the_system_give_it() {
        const ARM64: u16 = 0xAA64;
        let x86 = Some(Bitness::X86);
        let x64 = Some(Bitness::X64);
        let cases = [
            (Some(StartsAs::X86), Some(MACHINE_AMD64), x86),
            (Some(StartsAs::X64), Some(MACHINE_AMD64), x64),
            (Some(StartsAs::X64), None, x64),
            (Some(StartsAs::System), Some(MACHINE_AMD64), x64),
            (Some(StartsAs::System), Some(MACHINE_I386), x86),
            (Some(StartsAs::System), Some(ARM64), None),
            (Some(StartsAs::System), None, None),
            (None, Some(MACHINE_AMD64), None),
        ];
        for (starts, native, expected) in cases {
            assert_eq!(target_bitness(starts, native), expected, "{starts:?} on {native:?}");
        }
    }

    /// The other core is looked for only where a package puts it, folder names compared as Windows
    /// compares them, and a 32-bit core outside both layouts has no other core to look for.
    #[test]
    fn the_other_core_is_looked_for_where_a_package_puts_it() {
        let at = |dir: &str, own| sibling_core(Path::new(dir), own);
        let path = |p: &str| Some(PathBuf::from(p));
        assert_eq!(at(r"C:\tools\chrono-cli", Bitness::X64), path(r"C:\tools\chrono-cli\x86\chrono.exe"));
        assert_eq!(at(r"C:\tools\chrono-cli\x86", Bitness::X86), path(r"C:\tools\chrono-cli\chrono.exe"));
        assert_eq!(at(r"C:\apps\ChronoMock\core\x64", Bitness::X64), path(r"C:\apps\ChronoMock\core\x86\chrono.exe"));
        assert_eq!(at(r"C:\apps\ChronoMock\core\x86", Bitness::X86), path(r"C:\apps\ChronoMock\core\x64\chrono.exe"));
        assert_eq!(at(r"C:\apps\ChronoMock\CORE\X64", Bitness::X64), path(r"C:\apps\ChronoMock\CORE\x86\chrono.exe"));
        // A folder named x64 that no `core` folder holds is the command-line layout's root.
        assert_eq!(at(r"C:\tools\x64", Bitness::X64), path(r"C:\tools\x64\x86\chrono.exe"));
        assert_eq!(at(r"C:\tools", Bitness::X86), None);
        assert_eq!(at(r"C:\", Bitness::X64), path(r"C:\x86\chrono.exe"));
    }

    /// The other core is started only when the target needs it, it is there and the system runs it.
    /// Every other case keeps this core, whose refusal names the fault: the control is the same target
    /// with the other core gone.
    #[test]
    fn the_other_core_runs_a_target_only_when_it_is_needed_and_there() {
        let dir = crate::testutil::unique_temp_dir("chrono-core-choice");
        std::fs::create_dir_all(dir.join("x86")).expect("scratch layout");
        let own = dir.join(CORE_EXE);
        let other = dir.join("x86").join(CORE_EXE);
        std::fs::write(&own, b"MZ").expect("this core");
        std::fs::write(&other, b"MZ").expect("the other core");

        let x64 = Bitness::X64;
        let x86 = Bitness::X86;
        assert_eq!(core_for(&own, x64, Some(x86), true), (other.clone(), x86), "a 32-bit target, the other core there");
        assert_eq!(core_for(&own, x64, Some(x64), true), (own.clone(), x64), "a target of this core's bitness");
        assert_eq!(core_for(&own, x64, None, true), (own.clone(), x64), "a target whose bitness is not known");
        let x86_own = other.clone();
        assert_eq!(core_for(&x86_own, x86, Some(x64), false), (x86_own.clone(), x86), "a 32-bit system runs no 64-bit core");
        assert_eq!(core_for(&x86_own, x86, Some(x64), true), (own.clone(), x64), "from the 32-bit core to the 64-bit one");

        std::fs::remove_file(&other).expect("the other core taken away");
        assert_eq!(core_for(&own, x64, Some(x86), true), (own.clone(), x64), "without the other core, this one and its refusal");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
