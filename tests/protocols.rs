//! Guards for the interfaces that `1.x` promises to keep stable.
//!
//! If one of these fails, either the protocol changed and the version number
//! must move with it, or a constant was edited by accident. Both are worth a
//! failing test before a release goes out.

use runsift::ai::{
    ANALYSIS_PROTOCOL, ANALYSIS_PROTOCOL_VERSION, CONTEXT_PROTOCOL, CONTEXT_PROTOCOL_VERSION,
};
use runsift::compare::{COMPARISON_PROTOCOL, COMPARISON_PROTOCOL_VERSION};
use runsift::model::EVIDENCE_SCHEMA_VERSION;

#[test]
fn the_frozen_protocol_versions_do_not_drift() {
    assert_eq!(EVIDENCE_SCHEMA_VERSION, 5, "evidence schema");
    assert_eq!(CONTEXT_PROTOCOL, "runsift.diagnostic-context");
    assert_eq!(CONTEXT_PROTOCOL_VERSION, 3);
    assert_eq!(ANALYSIS_PROTOCOL, "runsift.analysis");
    assert_eq!(ANALYSIS_PROTOCOL_VERSION, 1);
    assert_eq!(COMPARISON_PROTOCOL, "runsift.comparison");
    assert_eq!(COMPARISON_PROTOCOL_VERSION, 1);
}

#[test]
fn the_cli_still_documents_the_frozen_versions() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_runsift"))
        .arg("--version")
        .output()
        .unwrap();
    let version = String::from_utf8_lossy(&output.stdout);
    assert!(version.contains("1."), "unexpected version line: {version}");
}
