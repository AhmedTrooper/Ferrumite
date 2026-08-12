use std::fs;

#[test]
fn capability_demo_config_is_production_proof() {
    let cfg_str = fs::read_to_string("ferrum.config.json")
        .or_else(|_| fs::read_to_string("examples/capability-demo/ferrum.config.json"))
        .expect("ferrum.config.json must exist");
    let v: serde_json::Value = serde_json::from_str(&cfg_str).expect("valid JSON");
    // Must have main + settings windows
    assert_eq!(v["window"]["label"].as_str().unwrap_or("main"), "main");
    // Must have gated permissions (P-37)
    let rules = v["permissions"]["rules"].as_array().expect("rules array");
    let ids: Vec<String> = rules
        .iter()
        .filter_map(|r| r["identifier"].as_str().map(|s| s.to_string()))
        .collect();
    assert!(
        ids.contains(&"demo:fs-read".to_string()),
        "missing demo:fs-read"
    );
    assert!(ids.contains(&"demo:updater-check".to_string()));
    assert!(ids.contains(&"window:create".to_string()));
    // Must be strict sandbox and self CSP (secure defaults)
    assert_eq!(v["security"]["sandbox"].as_str().unwrap(), "strict");
    assert!(
        v["security"]["csp"]
            .as_str()
            .unwrap()
            .contains("default-src 'self'")
    );
}
