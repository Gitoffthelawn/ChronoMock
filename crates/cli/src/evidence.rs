//! The evidence file a tester hands on: the report with what the run was asked for, and a banner over it
//! whenever the session proves less than a clean WORKS.

use crate::report::{render_report, SessionReport};

/// Session parameters echoed into an evidence export so the file stands alone as proof (8.8).
#[derive(Default)]
pub(crate) struct EvidenceParams {
    pub(crate) moment: String,
    pub(crate) zone: String,
    pub(crate) mode: String,
    /// The run itself, which the file used to leave out (R5, D4-5).
    pub(crate) run: RunFacts,
}

/// What a reader of an evidence file needs to know about the run besides the time it ran at: which
/// build ran what, when, where and with which switches (R5, D4-5). The file is the one a tester hands
/// on, and before this it named the moment and the mode but not the program it ran. Every field is
/// text the driver composed, rendered as it is.
#[derive(Default)]
pub(crate) struct RunFacts {
    /// The version and the core's bitness, "0.4.0, 64-bit core".
    pub(crate) build: String,
    /// When the run started, in UTC from the real clock - the driver is not hooked.
    pub(crate) started_utc: String,
    pub(crate) target: String,
    /// The folder the target started in, and whether it was asked for or inherited.
    pub(crate) folder: String,
    /// See [`arguments_line`].
    pub(crate) arguments: String,
    /// The switches the run was given beyond its moment, zone and mode, or "none".
    pub(crate) flags: String,
}

/// The arguments line of an evidence file (R5-D16): how many the target got, and the arguments
/// themselves only when the run asked for them with `--report-args`. An argument can carry a password
/// or a token, and the file is made to be handed to someone, so the count is the default. Recorded
/// arguments are quoted with escapes, so one with a space, a quote or a control character reads back
/// exactly and cannot pass for a line of the report.
pub(crate) fn arguments_line(args: &[String], record: bool) -> String {
    match (args.len(), record) {
        (0, _) => "none".to_string(),
        (n, true) => format!("{n} - {args:?}"),
        (n, false) => format!("{n}, left out (--report-args writes them word for word)"),
    }
}

/// The warnings that undo a WORKS verdict as evidence (R5-D3, P14). The verdict answers whether the
/// substitution took effect on the channels it covers, and it stands - but the file a tester cites
/// claims more: that what the application did came from the session clock. A Go program reads its
/// wall clock where no hook reaches, and a session in which no process ever read a clock the session
/// substitutes proves nothing about time at all. Mirrored by the window (`SessionViewModel.IsReliable`).
pub(crate) const WARNINGS_THAT_UNDO_EVIDENCE: [&str; 2] =
    ["runtime.go_wall_clock_unreachable", "coverage.session_clock_never_read"];

/// A clean WORKS session (no vanish, no partial/fails, no warning that undoes it as evidence).
/// Anything else must carry the unreliable banner in an evidence export - evidence that hides doubt is
/// worse than none (8.8).
pub(crate) fn session_is_reliable(r: &SessionReport) -> bool {
    // A run the driver cut short is not evidence of anything, whatever verdict happened to arrive
    // before the knife. The core emits the parent's verdict early, so a timed-out session CAN carry a
    // WORKS line - and without this the evidence file would have printed it with no banner at all.
    if r.stopped_early.is_some() {
        return false;
    }
    if r.vanished.is_some() {
        return false;
    }
    if r.warnings.iter().any(|w| WARNINGS_THAT_UNDO_EVIDENCE.contains(&w.as_str())) {
        return false;
    }
    if let Some((v, _, _)) = &r.session_verdict {
        return v == "works";
    }
    if let Some((v, _)) = &r.parent_verdict {
        return v == "works";
    }
    false
}

/// Compose the evidence file: an unreliable banner for any non-WORKS session (8.8), then the human
/// report, then the requested parameters so the file is self-contained proof.
pub(crate) fn render_evidence(r: &SessionReport, p: &EvidenceParams) -> String {
    let mut out = String::new();
    if !session_is_reliable(r) {
        out.push_str(
            "!! UNRELIABLE EVIDENCE - the time substitution did not fully take effect. \
             Do not cite this as proof of behavior.\n\n",
        );
    }
    out.push_str(&render_report(r));
    out.push_str(&format!(
        "  requested:  {} (zone {}, mode {})\n",
        p.moment, p.zone, p.mode
    ));
    let f = &p.run;
    out.push_str(&format!(
        "  chrono:     {}\n  started:    {} (real clock)\n  target:     {}\n  folder:     {}\n  arguments:  {}\n  flags:      {}\n",
        f.build, f.started_utc, f.target, f.folder, f.arguments, f.flags
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::tests::{empty_report, pid};

    #[test]
    fn evidence_export_carries_the_target_exit_code() {
        // docs/08 section 9: --report writes "the same readable report", so the file a tester cites
        // as proof must not be missing what the console showed.
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            target_exit: Some(2),
            ..empty_report()
        };
        let p = EvidenceParams {
            moment: "2038-01-19T03:14:07".into(),
            zone: "+00:00".into(),
            mode: "x60".into(),
            ..Default::default()
        };
        let out = render_evidence(&r, &p);
        assert!(out.contains("the target closed itself with code 2"), "got:\n{out}");
    }

    #[test]
    fn evidence_from_works_has_no_unreliable_banner_and_echoes_params() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            covered: vec![(pid(1), "GetSystemTime".into(), 2)],
            ..empty_report()
        };
        let p = EvidenceParams {
            moment: "2038-01-19T03:14:07".into(),
            zone: "+00:00".into(),
            mode: "x60".into(),
            ..Default::default()
        };
        let out = render_evidence(&r, &p);
        assert!(!out.contains("UNRELIABLE"), "a works session must not be flagged, got:\n{out}");
        assert!(out.contains("WORKS"), "got:\n{out}");
        assert!(
            out.contains("requested:  2038-01-19T03:14:07 (zone +00:00, mode x60)"),
            "got:\n{out}"
        );
    }

    #[test]
    fn evidence_from_vanish_leads_with_the_unreliable_banner() {
        let r = SessionReport {
            vanished: Some(("target.single_instance_suspected".into(), 1500)),
            ..empty_report()
        };
        let p = EvidenceParams {
            moment: "2038-01-19T03:14:07".into(),
            zone: "+00:00".into(),
            mode: "flow".into(),
            ..Default::default()
        };
        let out = render_evidence(&r, &p);
        assert!(out.starts_with("!! UNRELIABLE EVIDENCE"), "non-works must lead with the banner, got:\n{out}");
        assert!(out.contains("DID NOT TAKE EFFECT"), "got:\n{out}");
    }

    /// A WORKS verdict is not evidence when the application read its time where no hook reaches, or
    /// read no substituted clock at all (R5-D3, P14). The verdict stays, the file gets the banner - for
    /// each key alone, and not for a warning that leaves the evidence standing.
    #[test]
    fn a_works_session_that_proves_nothing_about_time_is_flagged_as_unreliable_evidence() {
        let works_with = |warning: &str| SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            covered: vec![(pid(1), "GetSystemTime".into(), 2)],
            warnings: vec![warning.to_string()],
            ..empty_report()
        };
        for key in WARNINGS_THAT_UNDO_EVIDENCE {
            let r = works_with(key);
            assert!(!session_is_reliable(&r), "{key} left a works session reliable");
            let out = render_evidence(&r, &EvidenceParams::default());
            assert!(out.starts_with("!! UNRELIABLE EVIDENCE"), "{key}: no banner, got:\n{out}");
            assert!(out.contains("WORKS"), "the verdict itself is not changed, got:\n{out}");
        }
        assert!(session_is_reliable(&works_with("wait.timeout_collapsed")), "a caution is not a reason to doubt the file");
    }

    /// The evidence file names the run itself, not only the moment it ran at (R5, D4-5), and the target's
    /// arguments only on request, because one can carry a password (R5-D16).
    #[test]
    fn the_evidence_file_names_the_run_and_keeps_the_arguments_out_unless_asked() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            ..empty_report()
        };
        let p = EvidenceParams {
            moment: "2038-01-19T03:14:07".into(),
            zone: "+00:00".into(),
            mode: "x60".into(),
            run: RunFacts {
                build: "0.4.0, 64-bit core".into(),
                started_utc: "2026-10-13T19:05:12Z".into(),
                target: r"C:\apps\test.exe".into(),
                folder: r"C:\work".into(),
                arguments: arguments_line(&["--token".into(), "s3cret".into()], false),
                flags: "--scale-duration --ticks 10".into(),
            },
        };
        let out = render_evidence(&r, &p);
        for line in [
            "  chrono:     0.4.0, 64-bit core\n",
            "  started:    2026-10-13T19:05:12Z (real clock)\n",
            "  target:     C:\\apps\\test.exe\n",
            "  folder:     C:\\work\n",
            "  arguments:  2, left out (--report-args writes them word for word)\n",
            "  flags:      --scale-duration --ticks 10\n",
        ] {
            assert!(out.contains(line), "missing {line:?}, got:\n{out}");
        }
        assert!(!out.contains("s3cret"), "an argument reached the file without --report-args, got:\n{out}");

        assert_eq!(arguments_line(&[], false), "none");
        assert_eq!(arguments_line(&[], true), "none");
        let odd = ["a b".to_string(), "say \"hi\"".to_string(), "line\nbreak".to_string()];
        assert_eq!(arguments_line(&odd, true), r#"3 - ["a b", "say \"hi\"", "line\nbreak"]"#, "recorded arguments read back exactly");
    }
}
