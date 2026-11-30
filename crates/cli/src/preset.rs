//! Presets read off disk: finding a preset file in the catalogue and reading it, the calendar of a
//! preset's market, and the date a target file was created, which a `target_file_creation` hint fills a
//! parameter with. The preset itself - its schema, its checks and how it resolves to a moment - is the
//! date library's (`chronomock::preset`).

use chronomock::calendar::Calendar;
use chronomock::catalogue_file::is_valid_catalogue_id;
use chronomock::filetime_utc_to_wall;
use chronomock::preset::{calendar_for_market, read_preset, Preset, PresetError, PresetRefusal, PresetTimeMode, Surface};
use chrono_proto::TimeModeKind;

use crate::calendar::{catalogue_search_places, find_catalogue_file};

/// Load a preset for one surface (R5-A2): read and validated, and refused when its `applies_to` names
/// the other surface. The calculator and `run` each did these two steps on their own.
pub(crate) fn load_for(id: &str, surface: Surface) -> Result<Preset, PresetRefusal> {
    load_preset(id).map_err(PresetRefusal::Unreadable)?.for_surface(surface)
}

/// The time flow a session runs a preset at, on the wire: `flow` at real speed, `multiplier` above it.
/// Presets do not express frozen.
pub(crate) fn session_mode(time_mode: &PresetTimeMode) -> TimeModeKind {
    if time_mode.multiplier.is_some() { TimeModeKind::Multiplier } else { TimeModeKind::Flow }
}


/// The calendar of a preset's market, loaded, or `None` when its market names none. `chrono run` has
/// no `--calendar`, and the panel counts a scenario's business days in its market's calendar, so the
/// run does the same rather than refuse a preset the panel runs (R4-S12).
pub(crate) fn load_market_calendar(preset_id: &str, market: Option<&str>) -> Option<Result<Calendar, String>> {
    calendar_for_market(market).map(|id| {
        crate::calendar::load_calendar(id).map_err(|e| format!("preset '{preset_id}' counts in the {id} calendar: {e}"))
    })
}

/// Read the target executable's creation date, expressed in the session zone, for a
/// `target_file_creation` hint (docs/04 4.2). `None` if the file's metadata cannot be read (the
/// launch will then fail plainly on its own), so a hint falls back to the honest "pass --param".
pub(crate) fn read_target_creation_date(
    target: &str,
    tz_bias_min: Option<i32>,
) -> Option<chronomock::calc::CivilDateTime> {
    use std::os::windows::fs::MetadataExt;
    let meta = std::fs::metadata(target).ok()?;
    // creation_time() is a Windows FILETIME (100ns since 1601-01-01 UTC) - the same shape the
    // wall-clock conversion speaks - so express it in the session zone as a civil date.
    //
    // Zero means the file system does not record a creation time (some network and non-NTFS
    // volumes), and it is not a date: taken literally it hands the preset 1601-01-01 and the trial
    // computes from there without a word (R2-N13). None instead, which the caller already knows how
    // to report - "this preset needs a start date" beats a confident wrong one (rule 6).
    let created = meta.creation_time();
    if created == 0 {
        return None;
    }
    let wall = filetime_utc_to_wall(created as i64, tz_bias_min.unwrap_or(0));
    // The DATE, at midnight. A `date` parameter is a bare date (docs/04 4.2), and the calculator's
    // `--param install_date=...` is one. The time of day the file was written leaked through here into
    // every preset without a `set_time` step: `date-before-install` put the session at 23:00:35 the
    // day before, where the same preset with the same date given by hand gives midnight.
    chronomock::calc::parse_civil_datetime(&wall)
        .ok()
        .map(|d| chronomock::calc::CivilDateTime { hour: 0, minute: 0, second: 0, ..d })
}

/// Locate a preset file: next to the executable (portable layout), else in ./presets.
pub(crate) fn find_preset_file(id: &str) -> Result<std::path::PathBuf, PresetError> {
    if !is_valid_catalogue_id(id) {
        return Err(PresetError::NotFound(format!(
            "invalid preset id '{id}' (use letters, digits, '-' or '_')"
        )));
    }
    find_catalogue_file("presets", id)
        .ok_or_else(|| PresetError::NotFound(format!("preset '{id}' not found ({})", catalogue_search_places("presets"))))
}

/// Load and validate a preset by id.
pub(crate) fn load_preset(id: &str) -> Result<Preset, PresetError> {
    load_preset_at(&find_preset_file(id)?, id)
}

/// Load and check the preset file at `path`, found by the id `id`: read off disk, then read the one way
/// a preset file is read ([`chronomock::preset::read_preset`]), the way the catalogue reads every file
/// it lists.
pub(crate) fn load_preset_at(path: &std::path::Path, id: &str) -> Result<Preset, PresetError> {
    // Same ceiling as a calendar, for the same reason: a catalogue file is outside input, and this was
    // an unbounded read.
    let text = crate::calendar::read_catalogue_file(path).map_err(PresetError::BadFile)?;
    read_preset(&text, id, path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chronomock::catalogue_file::check_declared_id;
    use chronomock::preset::parse_preset;

    /// A preset at real speed runs as `flow`, and one with a multiplier as `multiplier` - the session's
    /// half of what `time_mode_from` reads in the library.
    #[test]
    fn a_preset_runs_at_flow_or_at_its_multiplier() {
        let mode = |time_mode: &str| {
            let json = format!(
                r#"{{"schema":"chronomock.preset/1","id":"m","name":{{"en":"n"}},"explains":{{"en":"e"}},"applies_to":"both","moment":{{"base":"today","steps":[]}}{time_mode}}}"#
            );
            session_mode(&parse_preset(&json).expect("a preset").time_mode)
        };
        assert_eq!(mode(""), TimeModeKind::Flow, "no time_mode is real speed");
        assert_eq!(mode(r#","time_mode":{"multiplier":1}"#), TimeModeKind::Flow);
        assert_eq!(mode(r#","time_mode":{"multiplier":60}"#), TimeModeKind::Multiplier);
    }

    /// Every preset in `presets/` loads the way `--preset` loads it, found by its own id (R4-D14).
    /// The golden test above names fourteen files, so a fifteenth was read by nothing.
    #[test]
    fn every_shipped_preset_loads_under_its_own_name() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../dates/catalogue/presets");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).expect("the presets folder") {
            let path = entry.expect("an entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).expect("a file name").to_string();
            let text = crate::calendar::read_catalogue_file(&path).unwrap_or_else(|e| panic!("{stem}: {e}"));
            let preset = parse_preset(&text).unwrap_or_else(|e| panic!("{stem}: {}", e.message()));
            check_declared_id("preset", path.display(), &preset.id, &stem).unwrap_or_else(|e| panic!("{e}"));
            seen += 1;
        }
        assert!(seen >= 14, "the fourteen shipped presets at least, found {seen}");
    }

    /// The file date is a DATE: midnight of the day the file was created, in the session zone, the
    /// same value `--param install_date=YYYY-MM-DD` gives. It used to carry the time of day too.
    ///
    /// The file is given a creation time half an hour from midnight UTC on either side, so the day
    /// itself moves with the zone: a date that ignored the zone, or read its sign backwards, lands on
    /// the wrong day for at least one of the three.
    #[test]
    fn the_target_file_date_is_midnight_of_the_day_it_was_created() {
        use std::os::windows::fs::FileTimesExt;
        use std::time::{Duration, UNIX_EPOCH};
        let dir = crate::testutil::unique_temp_dir("chrono-preset-file-date");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let file = dir.join("app.exe");
        std::fs::write(&file, b"MZ").expect("file");
        // 2030-06-15T23:30:00Z and 2030-06-15T00:30:00Z. Bias is UTC minus local: -330 is UTC+05:30,
        // 480 is UTC-08:00.
        let late = 1_907_796_600;
        for (created, days) in [(late, [(0, 15), (-330, 16), (480, 15)]), (late - 23 * 3600, [(0, 15), (-330, 15), (480, 14)])] {
            let times = std::fs::FileTimes::new().set_created(UNIX_EPOCH + Duration::from_secs(created));
            std::fs::File::options().write(true).open(&file).expect("open").set_times(times).expect("set the creation time");
            for (bias, day) in days {
                let d = read_target_creation_date(&file.display().to_string(), Some(bias)).expect("a creation date");
                assert_eq!((d.year, d.month, d.day, d.hour, d.minute, d.second), (2030, 6, day, 0, 0, 0), "created {created}, bias {bias}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
