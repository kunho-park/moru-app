//! Every case in `golden/` must still produce its frozen result.

use std::path::Path;

use moru_core::golden;

#[test]
#[cfg_attr(windows, ignore = "one case has files whose names differ only in case")]
fn every_golden_case_matches() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../golden");
    let reports = golden::check_dir(&dir).expect("golden files load");
    let failures: Vec<&String> = reports.iter().flat_map(|r| &r.failures).collect();
    assert!(
        failures.is_empty(),
        "{} golden mismatches:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    for report in &reports {
        assert!(
            report.passed > 0,
            "{}.{} has no cases",
            report.module,
            report.section
        );
    }
}
