//! Verifies QUAL-019 in part: the workflow file is valid YAML and covers the native and the
//! WebAssembly build. Whether it runs on the server is not shown here.

use serde_json::Value;

#[test]
fn the_workflow_is_valid_pinned_and_needs_no_secret() {
    let path = e200_verify::repo::root().join(".github/workflows/ci.yml");
    let text = std::fs::read_to_string(path).expect("workflow");
    let w: Value = serde_saphyr::from_str(&text).expect("YAML");
    assert!(w["on"].is_object());
    assert_eq!(w["permissions"], serde_json::json!({"contents": "read"}));
    assert!(!text.contains("secrets."));
    let mut commands = String::new();
    for (name, job) in w["jobs"].as_object().expect("jobs") {
        assert!(job["runs-on"].is_string(), "{name}");
        for step in job["steps"].as_array().expect("steps") {
            if let Some(action) = step["uses"].as_str() {
                let (_, version) = action.split_once('@').expect("version");
                let pinned = version.len() == 40 && version.bytes().all(|b| b.is_ascii_hexdigit());
                assert!(pinned, "{action} is not pinned to a commit");
            } else {
                commands += step["run"].as_str().expect("a step runs or uses something");
                commands.push('\n');
            }
        }
    }
    for part in [
        "fmt --all --check",
        "clippy",
        "record --workspace",
        "-- trace",
        "-- audit",
        "--target wasm32-unknown-unknown",
        "-- equivalence",
    ] {
        assert!(commands.contains(part), "no step runs {part}");
    }
}
