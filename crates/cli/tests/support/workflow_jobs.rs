//! A workflow file read as its jobs, for the guards that ask what CI runs.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

/// The jobs of a workflow file as (name, body) pairs, without the file's comment lines, so that prose about a job
/// is never taken for the job. A job starts at a line indented by two spaces that ends in a colon, directly under
/// `jobs:`, and runs to the next one. A reader this small is enough for a file this plain, and a dev-dependency
/// would be a rule-8 licence-sieve event.
pub(crate) fn workflow_jobs(workflow: &str) -> Vec<(String, String)> {
    let mut jobs: Vec<(String, String)> = Vec::new();
    let mut in_jobs = false;
    for line in workflow.lines().filter(|line| !line.trim_start().starts_with('#')) {
        if line.starts_with("jobs:") {
            in_jobs = true;
            continue;
        }
        if !in_jobs {
            continue;
        }
        let is_header = line.starts_with("  ") && !line.starts_with("   ") && line.trim_end().ends_with(':') && !line.trim().is_empty();
        if is_header {
            jobs.push((line.trim().trim_end_matches(':').to_string(), String::new()));
        } else if let Some((_, body)) = jobs.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    jobs
}
