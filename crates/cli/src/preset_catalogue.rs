//! `chrono presets` - the preset catalogue, read by the engine for every surface (R4/18, ADR-22).
//!
//! The catalogue itself - one shape for every surface, a file listed exactly when `--preset` accepts
//! it - is the date library's (`chronomock::preset_catalogue`). What stays here is the program's: the
//! folder read off disk, the words after the command, and the text for a person.

use std::path::{Path, PathBuf};

use chronomock::preset_catalogue::{preset_entry, CatalogueJson, RefusedJson};

use crate::calendar::{find_catalogue_dir, parse_catalogue_args};
use crate::output::{diag, out, outln};

/// Read every preset file in `dir`. `Err` only when the folder itself cannot be read - a file that
/// cannot be used is a refusal inside the answer, not a failure of it.
pub(crate) fn read_catalogue(dir: &Path) -> Result<CatalogueJson, String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot read the preset folder {}: {e}", dir.display()))?;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut refused = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                let is_json = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
                if is_json && path.is_file() {
                    files.push(path);
                }
            }
            // Said, not skipped: a folder whose listing broke half way is not a folder with fewer files.
            Err(e) => refused.push(RefusedJson {
                file: String::new(),
                id: None,
                reason: format!("an entry of {} could not be read: {e}", dir.display()),
                exit_code: 1,
            }),
        }
    }
    // By file name without case, the way Windows orders and finds them - stable on every machine.
    files.sort_by_key(|path| file_name(path).to_lowercase());

    let mut presets = Vec::new();
    for path in files {
        match preset_entry(file_name(&path), path.display(), || crate::calendar::read_catalogue_file(&path)) {
            Ok(entry) => presets.push(entry),
            Err(refusal) => refused.push(refusal),
        }
    }
    Ok(CatalogueJson::new(dir.display().to_string(), presets, refused))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `chrono presets [--dir <folder>] [--json]`. Exit 0 when the folder was read, whatever it held - a
/// refused file is part of the answer. Exit 1 for a bad argument or a folder that is missing or cannot
/// be read.
pub(crate) fn presets_run(args: &[String]) -> i32 {
    let parsed = match parse_catalogue_args("presets", args) {
        Ok(parsed) => parsed,
        Err(e) => {
            diag!("chrono presets: {e}");
            crate::cli::print_presets_usage(crate::output::Stream::Err);
            return 1;
        }
    };
    let Some(dir) = parsed.dir.or_else(|| find_catalogue_dir("presets")) else {
        diag!(
            "chrono presets: no preset folder ({}) (presets.folder_missing)",
            crate::calendar::catalogue_search_places("presets")
        );
        return 1;
    };
    let catalogue = match read_catalogue(&dir) {
        Ok(catalogue) => catalogue,
        Err(e) => {
            // Two keys, because the two need different hands: a folder that is not there is an install
            // to repair, a folder that is there and refuses to be read is a permission to look at. One
            // key for both told a reader with "Access is denied" that the folder was missing.
            // Written out in full, so the translation guard (wire_keys.rs) sees both.
            if dir.exists() {
                diag!("chrono presets: {e} (presets.folder_unreadable)");
            } else {
                diag!("chrono presets: {e} (presets.folder_missing)");
            }
            return 1;
        }
    };
    if parsed.json {
        match serde_json::to_string(&catalogue) {
            Ok(json) => outln!("{json}"),
            Err(e) => {
                diag!("chrono presets: cannot write the catalogue: {e}");
                return 1;
            }
        }
    } else {
        out!("{}", render_catalogue(&catalogue));
    }
    0
}

/// The catalogue for a person: one line per preset, then every file left out with its reason.
fn render_catalogue(catalogue: &CatalogueJson) -> String {
    let mut out = String::from("Chrono Mock - preset catalogue\n");
    out.push_str(&format!("  folder:  {}\n", catalogue.dir.as_deref().unwrap_or(crate::calendar_catalogue::BUILT_IN)));
    out.push_str(&format!(
        "  presets: {} listed, {} left out\n",
        catalogue.presets.len(),
        catalogue.refused.len()
    ));
    let id_width = catalogue.presets.iter().map(|p| p.id.len()).max().unwrap_or(0);
    if !catalogue.presets.is_empty() {
        out.push('\n');
    }
    for p in &catalogue.presets {
        let name = p.name.get("en").map(String::as_str).unwrap_or_default();
        let mut extras = Vec::new();
        if let Some(market) = &p.market {
            extras.push(format!("market {market}"));
        }
        if !p.parameters.is_empty() {
            let ids = p.parameters.iter().map(|q| q.id.as_str()).collect::<Vec<_>>().join(", ");
            extras.push(format!("parameters: {ids}"));
        }
        let extras = if extras.is_empty() { String::new() } else { format!("   ({})", extras.join(", ")) };
        out.push_str(&format!("  {:<id_width$}  {:<12}  {name}{extras}\n", p.id, p.applies_to));
    }
    if !catalogue.refused.is_empty() {
        out.push_str("\n  left out - `--preset` refuses these too:\n");
        for r in &catalogue.refused {
            out.push_str(&format!("    {}  {}\n", r.file, r.reason));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| (*w).to_string()).collect()
    }

    /// Relative to the crate, where cargo runs its tests, so the folder and every reason that names a
    /// file read the same on every machine - the recorded answer below holds them.
    const TEST_CATALOGUE: &str = "tests/data/preset-catalogue";
    const RECORDED_ANSWER: &str = "tests/data/preset-catalogue.json";

    fn shipped_catalogue() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../dates/catalogue/presets")
    }

    /// The answer for `dir`, compared with the one recorded in `recorded` - or recorded there when
    /// `CHRONO_BLESS` is set, to be read as a diff before it is kept.
    fn gives_its_recorded_answer(dir: &str, recorded: &str) {
        let catalogue = read_catalogue(Path::new(dir)).expect("the catalogue is readable");
        let got = serde_json::to_string_pretty(&catalogue).expect("the catalogue serialises") + "\n";
        if std::env::var_os("CHRONO_BLESS").is_some() {
            std::fs::write(recorded, &got).expect("the recorded answer is writable");
            return;
        }
        let want = std::fs::read_to_string(recorded).expect("the recorded answer exists").replace("\r\n", "\n");
        if got != want {
            let line = got.lines().zip(want.lines()).position(|(g, w)| g != w).unwrap_or(got.lines().count().min(want.lines().count()));
            panic!(
                "{dir} no longer gives the answer recorded in {recorded}, first difference at line {} - got {:?}, recorded {:?}. \
                 Record a deliberate change with CHRONO_BLESS=1 and read the diff.",
                line + 1,
                got.lines().nth(line),
                want.lines().nth(line)
            );
        }
    }

    /// The test catalogue gives exactly the answer recorded beside it. That file is also what the
    /// window's tests read (`PresetCatalogueTests`), so this is one end of a bridge: a change to what the
    /// engine hands on turns this red, and a change to what the window makes of it turns that red.
    #[test]
    fn the_test_catalogue_gives_its_recorded_answer() {
        gives_its_recorded_answer(TEST_CATALOGUE, RECORDED_ANSWER);
    }

    /// The same for the SHIPPED catalogue, which the window's tests read as the real list - the panel's
    /// scenarios, the calculator's presets. A shipped preset changed without this answer recorded again
    /// turns this red, so the window's tests never run against a catalogue that no longer ships.
    #[test]
    fn the_shipped_catalogue_gives_its_recorded_answer() {
        gives_its_recorded_answer("../dates/catalogue/presets", "tests/data/presets-shipped.json");
    }

    /// Every shipped preset is listed and none is refused - a shipped file the catalogue leaves out is a
    /// preset nobody can pick in the window.
    #[test]
    fn every_shipped_preset_is_listed() {
        let dir = shipped_catalogue();
        let catalogue = read_catalogue(&dir).expect("the shipped catalogue is readable");
        let files = std::fs::read_dir(&dir).unwrap().filter(|e| {
            e.as_ref().unwrap().path().extension().is_some_and(|x| x == "json")
        }).count();
        assert!(catalogue.refused.is_empty(), "refused: {:?}", catalogue.refused);
        assert_eq!(catalogue.presets.len(), files);
        assert!(files >= 10, "the shipped catalogue looks empty: {files}");
    }

    #[test]
    fn a_missing_folder_is_an_error_not_an_empty_catalogue() {
        let missing = crate::testutil::unique_temp_dir("chrono-no-presets");
        let err = read_catalogue(&missing).unwrap_err();
        assert!(err.contains("cannot read the preset folder"), "{err}");
    }

    #[test]
    fn the_text_names_the_folder_counts_and_every_file_left_out() {
        let catalogue = read_catalogue(Path::new(TEST_CATALOGUE)).unwrap();
        let text = render_catalogue(&catalogue);
        assert!(text.contains(&format!("presets: {} listed, {} left out", catalogue.presets.len(), catalogue.refused.len())), "{text}");
        assert!(text.contains("left out - `--preset` refuses these too:"), "{text}");
        for refused in &catalogue.refused {
            assert!(text.contains(&refused.file), "{} is not named:\n{text}", refused.file);
        }
    }

    #[test]
    fn presets_takes_a_folder_and_json_once_each() {
        use crate::calendar::CatalogueArgs;
        let parse = |list: &[&str]| parse_catalogue_args("presets", &words(list));
        assert_eq!(parse(&[]).unwrap(), CatalogueArgs { dir: None, json: false });
        assert_eq!(parse(&["--dir", "x", "--json"]).unwrap(), CatalogueArgs { dir: Some(PathBuf::from("x")), json: true });
        assert!(parse(&["--dir"]).is_err());
        assert!(parse(&["--dir", "--json"]).is_err(), "a flag is not a folder");
        assert!(parse(&["--json", "--json"]).is_err());
        assert!(parse(&["--dir", "a", "--dir", "b"]).is_err());
        assert_eq!(parse(&["--preset"]).unwrap_err(), "unknown argument '--preset' for presets");
    }
}
