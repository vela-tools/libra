//! Merges the support reports of runs of the integration suite, one per broker, into one matrix,
//! written to standard output as Markdown.
//!
//! ```sh
//! cargo run -p libra-test-harness --bin support-matrix -- support/*.jsonl > support-matrix.md
//! ```
//!
//! Each run writes its report to the file `LIBRA_SUPPORT_REPORT` names.

use libra_test_harness::support::{read_reports, render};
use std::{env, fs, process::ExitCode};

fn main() -> ExitCode {
    let paths: Vec<_> = env::args_os().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: support-matrix REPORT...");
        return ExitCode::FAILURE;
    }

    let mut reports = Vec::new();
    for path in &paths {
        match fs::read_to_string(path) {
            Ok(text) => reports.push((path.display().to_string(), text)),
            Err(error) => {
                eprintln!("{}: {error}", path.display());
                return ExitCode::FAILURE;
            }
        }
    }

    match read_reports(reports.iter().map(|(source, text)| (source.as_str(), text.as_str()))) {
        Ok(records) => {
            print!("{}", render(&records));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
