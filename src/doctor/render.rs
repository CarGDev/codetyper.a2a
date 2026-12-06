//! The two output forms of a report: a human list and the stable JSON shape.
use super::{Report, Status};

pub fn json(report: &Report) -> String {
    serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
}

pub fn text(report: &Report) -> String {
    let mut out = format!("codetypera2a doctor {}\n\n", report.version);
    for check in &report.checks {
        let tag = match check.status {
            Status::Pass => "PASS",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        };
        out.push_str(&format!("{tag}  {}: {}\n", check.name, check.detail));
    }
    let s = &report.summary;
    out.push_str(&format!(
        "\n{} pass, {} warn, {} fail\n",
        s.pass, s.warn, s.fail
    ));
    out
}
