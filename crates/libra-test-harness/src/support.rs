//! The broker support matrix: what each test found the broker under it to do, and the table that
//! sets the runs against several brokers side by side.
//!
//! The test runner knows only whether a test passed. The matrix needs to know more: whether the
//! broker supports what the test exercises, departs from the specification in doing it, or lacks
//! it. A test says so through the stack it runs on ([`Endpoints::unsupported`] and its siblings).
//! When the stack is dropped at the end of the test, the test's status is written to the run's
//! report, the file [`REPORT_VARIABLE`] names. A test that panicked is failing, whatever it said
//! before. A test that passed and said nothing is supported.
//!
//! [`render`] reads the reports of several runs, one per broker, and writes the matrix: a table of
//! groups to read at a glance, and under it each group's tests. Every test has a status against
//! every broker: a test that one broker's run records and another's does not is failing against the
//! other ([`complete`]), since nothing says it passed there.
//!
//! [`Endpoints::unsupported`]: crate::stack::Endpoints::unsupported

use crate::stack::BrokerKind;
use serde_json::{Value, json};
use std::{
    any::type_name_of_val,
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Write as _,
    fs::{self, File},
    io::{self, Write as _},
    path::Path,
    sync::{Mutex, PoisonError},
};

/// The variable that names the file a run's report is written to. A run without it writes none.
pub const REPORT_VARIABLE: &str = "LIBRA_SUPPORT_REPORT";

/// The report of this run. The first test to finish creates the file, so a run never adds to an
/// earlier run's report.
static REPORT: Mutex<Option<File>> = Mutex::new(None);

/// What a test found a broker to do, from best to worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// The broker does what the test exercises, as the specification says, and Libra was verified
    /// end to end.
    Supported,
    /// The broker departs from the specification here and Libra makes up for it, so a caller gets
    /// what the specification says. Verified end to end.
    WorkedAround,
    /// The broker departs from the specification here, in a way the test names, and a caller sees
    /// the departure. Libra was verified end to end.
    Deviates,
    /// The broker lacks what the test exercises. Libra was verified to pass the broker's refusal on,
    /// or to refuse the request itself, but the feature cannot be used through it.
    Unsupported,
    /// The test could not check Libra against this broker, for the reason it names.
    Untested,
    /// The test failed.
    Failing,
}

impl Status {
    /// Every status, from best to worst.
    pub const ALL: [Self; 6] = [
        Self::Supported,
        Self::WorkedAround,
        Self::Deviates,
        Self::Unsupported,
        Self::Untested,
        Self::Failing,
    ];

    /// The name a report records.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::WorkedAround => "worked-around",
            Self::Deviates => "deviates",
            Self::Unsupported => "unsupported",
            Self::Untested => "untested",
            Self::Failing => "failing",
        }
    }

    /// The status of that name, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.name() == name)
    }

    /// The words the matrix's legend uses.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::WorkedAround => "worked around",
            Self::Deviates => "deviates",
            Self::Unsupported => "unsupported",
            Self::Untested => "untested",
            Self::Failing => "failing",
        }
    }

    /// The mark the matrix shows.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Supported => "✅",
            Self::WorkedAround => "🔧",
            Self::Deviates => "⚠️",
            Self::Unsupported => "➖",
            Self::Untested => "❔",
            Self::Failing => "❌",
        }
    }
}

/// One thing a test said about the broker: the status it implies, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub status: Status,
    pub reason: String,
}

/// What one test found against one broker, as a report holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub broker: BrokerKind,
    /// The broker's version, as its stack pins it. Empty when the run did not name one; an older
    /// report that predates versions reads back with it empty too.
    pub version: String,
    /// The group the test belongs to in the matrix, such as `Entity maps`.
    pub group: String,
    /// The test's path within its suite, such as `leak_surfaces::routes::an_unrestricted_caller_forwards_entity_maps`.
    pub test: String,
    pub status: Status,
    /// What the test said, in the order it said it.
    pub notes: Vec<Note>,
}

impl Record {
    /// The record as one line of a report.
    #[must_use]
    pub fn to_json(&self) -> String {
        let notes: Vec<Value> = self
            .notes
            .iter()
            .map(|note| json!({ "status": note.status.name(), "reason": note.reason }))
            .collect();

        json!({
            "broker": self.broker.name(),
            "version": self.version,
            "group": self.group,
            "test": self.test,
            "status": self.status.name(),
            "notes": notes,
        })
        .to_string()
    }

    /// Reads one line of a report.
    ///
    /// # Errors
    ///
    /// Returns what is wrong with the line when it is not a record.
    pub fn from_json(line: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(line).map_err(|error| format!("not JSON: {error}"))?;
        let text = |key: &str| value.get(key).and_then(Value::as_str).ok_or_else(|| format!("no `{key}`"));
        let broker = text("broker")?;
        let status = text("status")?;
        let notes = value
            .get("notes")
            .and_then(Value::as_array)
            .ok_or("no `notes`")?
            .iter()
            .map(|note| {
                let status = note.get("status").and_then(Value::as_str).ok_or("a note with no `status`")?;
                let reason = note.get("reason").and_then(Value::as_str).ok_or("a note with no `reason`")?;
                Ok(Note {
                    status: Status::from_name(status).ok_or_else(|| format!("unknown status `{status}`"))?,
                    reason: reason.to_owned(),
                })
            })
            .collect::<Result<_, String>>()?;

        Ok(Self {
            broker: BrokerKind::from_name(broker).ok_or_else(|| format!("unknown broker `{broker}`"))?,
            version: value.get("version").and_then(Value::as_str).unwrap_or_default().to_owned(),
            group: text("group")?.to_owned(),
            test: text("test")?.to_owned(),
            status: Status::from_name(status).ok_or_else(|| format!("unknown status `{status}`"))?,
            notes,
        })
    }
}

/// What the test running on a stack has said so far.
pub(crate) struct Report {
    group: &'static str,
    test: String,
    notes: Mutex<Vec<Note>>,
}

impl Report {
    pub(crate) const fn new(group: &'static str, test: String) -> Self {
        Self {
            group,
            test,
            notes: Mutex::new(Vec::new()),
        }
    }

    /// Records what the test said, once: a test that says the same thing on each pass of a loop
    /// has said it once.
    pub(crate) fn note(&self, status: Status, reason: &str) {
        let mut notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if !notes.iter().any(|note| note.status == status && note.reason == reason) {
            notes.push(Note {
                status,
                reason: reason.to_owned(),
            });
        }
    }

    /// The test's record: failing if it failed, else the worst status it noted, else supported.
    pub(crate) fn finish(&self, broker: BrokerKind, version: String, failed: bool) -> Record {
        let notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let worst = notes.iter().map(|note| note.status).max().unwrap_or(Status::Supported);

        Record {
            broker,
            version,
            group: self.group.to_owned(),
            test: self.test.clone(),
            status: if failed { Status::Failing } else { worst },
            notes,
        }
    }
}

/// The path of the test a function is declared in, within its suite.
///
/// `require_stack!` declares a function inside the test, whose path is the crate, the test's path
/// and its own name. The crate and the function's own name are dropped.
pub(crate) fn test_path<F>(marker: &F) -> String {
    let path = type_name_of_val(marker);
    let test = path.rsplit_once("::").map_or(path, |(test, _)| test);

    test.split_once("::").map_or(test, |(_, test)| test).to_owned()
}

/// Writes a record to this run's report, if the run keeps one.
pub(crate) fn write(record: &Record) -> io::Result<()> {
    let Some(path) = env::var_os(REPORT_VARIABLE).filter(|path| !path.is_empty()) else {
        return Ok(());
    };
    let mut report = REPORT.lock().unwrap_or_else(PoisonError::into_inner);
    if report.is_none() {
        let path = Path::new(&path);
        if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
            fs::create_dir_all(directory)?;
        }
        *report = Some(File::create(path)?);
    }

    match report.as_mut() {
        Some(file) => writeln!(file, "{}", record.to_json()),
        None => Ok(()),
    }
}

/// Reads the reports of one or more runs, each named for the errors it may cause.
///
/// # Errors
///
/// Returns the first line that is not a record, and the first test recorded twice against one
/// broker. A test is recorded twice when `require_stack!` is called outside the test itself, in a
/// function two tests share, or when two reports of runs against one broker are given.
pub fn read_reports<'a>(reports: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Vec<Record>, String> {
    let mut records = Vec::new();
    let mut seen = BTreeSet::new();
    for (source, text) in reports {
        for (index, line) in text.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
            let at = format!("{source}:{}", index + 1);
            let record = Record::from_json(line).map_err(|error| format!("{at}: {error}"))?;
            if !seen.insert((record.broker.name(), record.test.clone())) {
                return Err(format!("{at}: `{}` is recorded twice against {}", record.test, record.broker.title()));
            }
            records.push(record);
        }
    }

    Ok(records)
}

/// What a record added by [`complete`] says: the test never reached the broker.
pub const NO_RECORD: &str = "the run has no record of this test";

/// The records of one or more runs, with a failing record for every test that a broker's run lacks
/// and another broker's run has.
///
/// A test records its status when it lets go of its stack, so a test that never bound to the broker
/// records nothing: one skipped or filtered out, one that panicked before it reached its stack, and
/// every test after the point where the run died. Nothing says such a test passed, so it is failing,
/// with [`NO_RECORD`] as its note. The added record takes the test's group from the other runs and
/// the broker's version from the broker's own records. A broker whose run left no record at all is
/// not one of the brokers, and gains none.
#[must_use]
pub fn complete(records: &[Record]) -> Vec<Record> {
    let recorded: BTreeSet<(&str, &str)> = records.iter().map(|record| (record.broker.name(), record.test.as_str())).collect();
    let mut groups: BTreeMap<&str, &str> = BTreeMap::new();
    for record in records {
        groups.entry(&record.test).or_insert(&record.group);
    }

    let mut complete = records.to_vec();
    for broker in BrokerKind::ALL {
        let Some(version) = records.iter().find(|record| record.broker == broker).map(|record| &record.version) else {
            continue;
        };
        for (test, group) in &groups {
            if !recorded.contains(&(broker.name(), test)) {
                complete.push(Record {
                    broker,
                    version: version.clone(),
                    group: (*group).to_owned(),
                    test: (*test).to_owned(),
                    status: Status::Failing,
                    notes: vec![Note {
                        status: Status::Failing,
                        reason: NO_RECORD.to_owned(),
                    }],
                });
            }
        }
    }

    complete
}

/// The matrix for the records of one or more runs, as Markdown.
///
/// A column for each broker the records name, in the order of [`BrokerKind::ALL`]. The first table
/// has a row for each group, counting its tests by status, worst first. Under it, each group lists
/// its tests, with each broker's status and what the test said about it. The records are made
/// [`complete`] first, so every test has a status against every broker.
#[must_use]
pub fn render(records: &[Record]) -> String {
    let records = complete(records);
    let brokers: Vec<BrokerKind> = BrokerKind::ALL
        .into_iter()
        .filter(|broker| records.iter().any(|record| record.broker == *broker))
        .collect();
    let mut groups: BTreeMap<&str, BTreeMap<&str, BTreeMap<usize, &Record>>> = BTreeMap::new();
    for record in &records {
        let column = brokers.iter().position(|broker| *broker == record.broker).unwrap_or_default();
        groups.entry(&record.group).or_default().entry(&record.test).or_default().insert(column, record);
    }

    // A column's title carries the broker's version, so a published status says which version it is
    // of. Records of one broker in one run share it; the first is taken.
    let titles: Vec<String> = brokers
        .iter()
        .map(|broker| {
            let version = records
                .iter()
                .find(|record| record.broker == *broker)
                .map_or("", |record| record.version.as_str());
            if version.is_empty() {
                broker.title().to_owned()
            } else {
                format!("{} {}", broker.title(), escape(version))
            }
        })
        .collect();

    let mut out = String::from("## Broker support\n\n");
    let header = |out: &mut String, first: &str| {
        let _ = write!(out, "| {first} |");
        for title in &titles {
            let _ = write!(out, " {title} |");
        }
        let _ = writeln!(out, "\n| --- |{}", " --- |".repeat(titles.len()));
    };

    header(&mut out, "Group");
    for (group, tests) in &groups {
        let _ = write!(out, "| {} |", escape(group));
        for column in 0..brokers.len() {
            let _ = write!(
                out,
                " {} |",
                tally(tests.values().filter_map(|row| row.get(&column)).map(|record| record.status))
            );
        }
        out.push('\n');
    }
    out.push_str("| **All** |");
    for column in 0..brokers.len() {
        let statuses = groups
            .values()
            .flat_map(BTreeMap::values)
            .filter_map(|row| row.get(&column))
            .map(|record| record.status);
        let _ = write!(out, " {} |", tally(statuses));
    }
    out.push_str("\n\n");

    let legend: Vec<String> = Status::ALL.iter().map(|status| format!("{} {}", status.symbol(), status.label())).collect();
    let _ = writeln!(out, "{}\n", legend.join(" · "));

    for (group, tests) in &groups {
        let count = if tests.len() == 1 {
            "1 test".to_owned()
        } else {
            format!("{} tests", tests.len())
        };
        let _ = writeln!(out, "<details>\n<summary>{}: {count}</summary>\n", escape(group));
        header(&mut out, "Test");
        for (test, row) in tests {
            let _ = write!(out, "| `{test}` |");
            for column in 0..brokers.len() {
                let _ = write!(out, " {} |", row.get(&column).map_or_else(String::new, |record| cell(record)));
            }
            out.push('\n');
        }
        out.push_str("\n</details>\n\n");
    }

    out
}

/// The statuses of some tests, counted, worst first: `❌ 1 · ✅ 6`.
fn tally(statuses: impl Iterator<Item = Status>) -> String {
    let mut counts = [0_usize; Status::ALL.len()];
    for status in statuses {
        if let Some(count) = Status::ALL.iter().position(|each| *each == status).and_then(|index| counts.get_mut(index)) {
            *count += 1;
        }
    }

    let shown: Vec<String> = Status::ALL
        .iter()
        .zip(counts)
        .rev()
        .filter(|(_, count)| *count > 0)
        .map(|(status, count)| format!("{} {count}", status.symbol()))
        .collect();
    shown.join(" · ")
}

/// One test's status against one broker, and what the test said. A note whose status is not the
/// test's own is labelled with its status, so a failing test still shows what it had found.
fn cell(record: &Record) -> String {
    let notes: Vec<String> = record
        .notes
        .iter()
        .map(|note| {
            if note.status == record.status {
                escape(&note.reason)
            } else {
                format!("{}: {}", note.status.label(), escape(&note.reason))
            }
        })
        .collect();

    if notes.is_empty() {
        record.status.symbol().to_owned()
    } else {
        format!("{} {}", record.status.symbol(), notes.join("; "))
    }
}

/// Text made safe for a table cell: a `|` would end the cell, a line break the row, and `<` could
/// open an HTML tag.
fn escape(text: &str) -> String {
    text.replace('|', "\\|").replace('<', "&lt;").replace('>', "&gt;").replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::slice;

    fn record(broker: BrokerKind, group: &str, test: &str, status: Status, notes: &[(Status, &str)]) -> Record {
        Record {
            broker,
            version: String::new(),
            group: group.to_owned(),
            test: test.to_owned(),
            status,
            notes: notes
                .iter()
                .map(|(status, reason)| Note {
                    status: *status,
                    reason: (*reason).to_owned(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_record_reads_back_as_it_was_written() {
        let mut written = record(
            BrokerKind::OrionLd,
            "Entity maps",
            "routes::a_test",
            Status::Unsupported,
            &[(Status::Unsupported, "no \"query\" | route")],
        );
        written.version = "1.14.0".to_owned();

        assert_eq!(Record::from_json(&written.to_json()), Ok(written));
    }

    #[test]
    fn a_report_without_a_version_reads_back_with_it_empty() {
        let line = r#"{"broker":"scorpio","group":"g","test":"t","status":"supported","notes":[]}"#;

        assert_eq!(Record::from_json(line).map(|record| record.version), Ok(String::new()));
    }

    #[test]
    fn every_status_is_found_by_its_own_name() {
        for status in Status::ALL {
            assert_eq!(Status::from_name(status.name()), Some(status));
        }
    }

    #[test]
    fn a_line_that_is_not_a_record_says_why() {
        assert_eq!(
            Record::from_json(r#"{"broker":"orion","group":"g","test":"t","status":"supported","notes":[]}"#),
            Err("unknown broker `orion`".to_owned())
        );
    }

    #[test]
    fn a_failed_test_is_failing_whatever_it_noted() {
        let report = Report::new("Entity maps", "routes::a_test".to_owned());
        report.note(Status::Unsupported, "no route");

        assert_eq!(report.finish(BrokerKind::Stellio, String::new(), true).status, Status::Failing);
        assert_eq!(report.finish(BrokerKind::Stellio, String::new(), false).status, Status::Unsupported);
    }

    #[test]
    fn a_test_that_noted_nothing_is_supported() {
        let report = Report::new("Entity maps", "routes::a_test".to_owned());

        assert_eq!(report.finish(BrokerKind::Scorpio, String::new(), false).status, Status::Supported);
    }

    #[test]
    fn a_note_said_twice_is_recorded_once() {
        let report = Report::new("Linked entity retrieval", "join::a_test".to_owned());
        report.note(Status::Deviates, "no inlining");
        report.note(Status::Deviates, "no inlining");

        assert_eq!(report.finish(BrokerKind::OrionLd, String::new(), false).notes.len(), 1);
    }

    #[test]
    fn the_worst_note_decides_the_status() {
        let report = Report::new("Entity maps", "routes::a_test".to_owned());
        report.note(Status::Unsupported, "no route");
        report.note(Status::WorkedAround, "a quirk");

        assert_eq!(report.finish(BrokerKind::Scorpio, String::new(), false).status, Status::Unsupported);
    }

    #[test]
    fn a_test_is_named_by_its_path_without_the_crate() {
        fn marker() {}

        assert_eq!(test_path(&marker), "support::tests::a_test_is_named_by_its_path_without_the_crate");
    }

    #[test]
    fn the_matrix_counts_each_group_and_lists_each_test() {
        let matrix = render(&[
            record(BrokerKind::Andromeda, "Entity maps", "routes::forwards", Status::Supported, &[]),
            record(
                BrokerKind::Scorpio,
                "Entity maps",
                "routes::forwards",
                Status::Unsupported,
                &[(Status::Unsupported, "served at /entityMap")],
            ),
            record(
                BrokerKind::Scorpio,
                "Entity maps",
                "routes::refused",
                Status::Failing,
                &[(Status::Deviates, "200, not 201")],
            ),
            record(BrokerKind::Scorpio, "Tenants", "tenants::isolated", Status::Supported, &[]),
            record(BrokerKind::Andromeda, "Entity maps", "routes::refused", Status::Supported, &[]),
            record(BrokerKind::Andromeda, "Tenants", "tenants::isolated", Status::Supported, &[]),
        ]);

        assert!(matrix.contains("| Group | Scorpio | Andromeda |"), "{matrix}");
        assert!(matrix.contains("| Entity maps | ❌ 1 · ➖ 1 | ✅ 2 |"), "{matrix}");
        assert!(matrix.contains("| Tenants | ✅ 1 | ✅ 1 |"), "{matrix}");
        assert!(matrix.contains("| **All** | ❌ 1 · ➖ 1 · ✅ 1 | ✅ 3 |"), "{matrix}");
        assert!(matrix.contains("<summary>Entity maps: 2 tests</summary>"), "{matrix}");
        assert!(matrix.contains("| `routes::forwards` | ➖ served at /entityMap | ✅ |"), "{matrix}");
        assert!(matrix.contains("| `routes::refused` | ❌ deviates: 200, not 201 | ✅ |"), "{matrix}");
        assert!(!matrix.contains('—'), "{matrix}");
    }

    #[test]
    fn a_test_a_run_has_no_record_of_is_failing_against_that_broker() {
        let mut scorpio = record(BrokerKind::Scorpio, "Tenants", "tenants::isolated", Status::Supported, &[]);
        scorpio.version = "6.0.1".to_owned();
        let mut stellio = record(BrokerKind::Stellio, "Entity maps", "routes::forwards", Status::Supported, &[]);
        stellio.version = "2.40.0".to_owned();

        let records = complete(&[scorpio.clone(), stellio.clone()]);

        let mut stellio_tenants = record(
            BrokerKind::Stellio,
            "Tenants",
            "tenants::isolated",
            Status::Failing,
            &[(Status::Failing, NO_RECORD)],
        );
        stellio_tenants.version = "2.40.0".to_owned();
        let mut scorpio_maps = record(
            BrokerKind::Scorpio,
            "Entity maps",
            "routes::forwards",
            Status::Failing,
            &[(Status::Failing, NO_RECORD)],
        );
        scorpio_maps.version = "6.0.1".to_owned();
        assert_eq!(records, vec![scorpio, stellio, scorpio_maps, stellio_tenants]);
    }

    #[test]
    fn a_broker_whose_run_left_no_record_gains_none() {
        let scorpio = record(BrokerKind::Scorpio, "Tenants", "tenants::isolated", Status::Supported, &[]);

        assert_eq!(complete(slice::from_ref(&scorpio)), vec![scorpio]);
    }

    #[test]
    fn the_matrix_shows_a_test_a_run_has_no_record_of_as_failing() {
        let matrix = render(&[
            record(BrokerKind::Scorpio, "Tenants", "tenants::isolated", Status::Supported, &[]),
            record(BrokerKind::Andromeda, "Tenants", "tenants::other", Status::Supported, &[]),
        ]);

        assert!(matrix.contains("| Tenants | ❌ 1 · ✅ 1 | ❌ 1 · ✅ 1 |"), "{matrix}");
        assert!(matrix.contains(&format!("| `tenants::isolated` | ✅ | ❌ {NO_RECORD} |")), "{matrix}");
    }

    #[test]
    fn a_column_names_the_broker_version_when_the_run_gave_one() {
        let mut scorpio = record(BrokerKind::Scorpio, "Tenants", "tenants::isolated", Status::Supported, &[]);
        scorpio.version = "6.0.1".to_owned();
        // Andromeda's record names no version, so its column is the plain title.
        let andromeda = record(BrokerKind::Andromeda, "Tenants", "tenants::isolated", Status::Supported, &[]);

        let matrix = render(&[scorpio, andromeda]);

        assert!(matrix.contains("| Group | Scorpio 6.0.1 | Andromeda |"), "{matrix}");
    }

    #[test]
    fn reports_read_into_their_records() {
        let scorpio = record(BrokerKind::Scorpio, "Tenants", "tenants::isolated", Status::Supported, &[]);
        let stellio = record(BrokerKind::Stellio, "Tenants", "tenants::isolated", Status::Failing, &[]);
        let scorpio_report = format!("{}\n\n", scorpio.to_json());
        let stellio_report = stellio.to_json();

        assert_eq!(
            read_reports([("scorpio.jsonl", scorpio_report.as_str()), ("stellio.jsonl", stellio_report.as_str())]),
            Ok(vec![scorpio, stellio])
        );
    }

    #[test]
    fn a_test_recorded_twice_against_one_broker_is_refused() {
        let once = record(BrokerKind::Scorpio, "Subscriptions", "subscriptions::shared_helper", Status::Supported, &[]).to_json();
        let twice = format!("{once}\n{once}");

        assert_eq!(
            read_reports([("scorpio.jsonl", twice.as_str())]),
            Err("scorpio.jsonl:2: `subscriptions::shared_helper` is recorded twice against Scorpio".to_owned())
        );
    }

    #[test]
    fn a_line_that_is_not_a_record_is_refused_with_its_place() {
        assert_eq!(read_reports([("andromeda.jsonl", "{}")]), Err("andromeda.jsonl:1: no `broker`".to_owned()));
    }

    #[test]
    fn a_note_cannot_break_the_table() {
        assert_eq!(escape("a | b <c>\nd"), "a \\| b &lt;c&gt; d");
    }
}
