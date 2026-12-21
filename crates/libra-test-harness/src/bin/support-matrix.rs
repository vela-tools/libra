//! Merges the support reports of runs of the integration suite, one per broker, into one matrix,
//! written to standard output as Markdown.
//!
//! ```sh
//! cargo run -p libra-test-harness --bin support-matrix -- support/*.jsonl > support-matrix.md
//! ```
//!
//! Each run writes its report to the file `LIBRA_SUPPORT_REPORT` names. With `--records FILE`, the
//! tool also writes the merged records to that file as JSON Lines, made complete as the matrix is,
//! for the PDF report the release workflow builds from them.

use libra_test_harness::support::{complete, read_reports, render};
use std::{env, ffi::OsString, fs, process::ExitCode};

fn main() -> ExitCode {
    let mut arguments: Vec<OsString> = env::args_os().skip(1).collect();
    let records_file = if arguments.first().is_some_and(|argument| argument == "--records") {
        if arguments.len() < 2 {
            eprintln!("usage: support-matrix [--records FILE] REPORT...");
            return ExitCode::FAILURE;
        }
        let file = arguments.remove(1);
        arguments.remove(0);
        Some(file)
    } else {
        None
    };
    if arguments.is_empty() {
        eprintln!("usage: support-matrix [--records FILE] REPORT...");
        return ExitCode::FAILURE;
    }

    let mut reports = Vec::new();
    for path in &arguments {
        match fs::read_to_string(path) {
            Ok(text) => reports.push((path.display().to_string(), text)),
            Err(error) => {
                eprintln!("{}: {error}", path.display());
                return ExitCode::FAILURE;
            }
        }
    }

    let records = match read_reports(reports.iter().map(|(source, text)| (source.as_str(), text.as_str()))) {
        Ok(records) => records,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(file) = records_file {
        let lines: String = complete(&records).iter().map(|record| record.to_json() + "\n").collect();
        if let Err(error) = fs::write(&file, lines) {
            eprintln!("{}: {error}", file.display());
            return ExitCode::FAILURE;
        }
    }

    print!("{}", render(&records));
    ExitCode::SUCCESS
}
