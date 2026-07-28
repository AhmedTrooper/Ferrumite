//! End-to-end compile-time tests for `#[ferrum::command]`.
//!
//! Each `#[test]` here is also a runtime smoke check: the macro must
//! produce a function that takes a `serde_json::Value` and returns the
//! expected shape, with correct argument extraction for primitives,
//! strings, and `Option<T>`. Tests are wrapped in
//! `#[test]` / `#[allow(dead_code, unused_imports)]` to keep them
//! friendly to `cargo test --doc` and to avoid lint noise.

use ferrum_macro::ferrum_command;
use serde_json::json;

#[ferrum_command]
fn add(a: i64, b: i64) -> Result<i64, String> {
    Ok(a + b)
}

#[ferrum_command]
fn greet(name: String) -> Result<String, String> {
    Ok(format!("hello, {}", name))
}

#[ferrum_command]
fn optional_ping(name: Option<String>) -> Result<String, String> {
    Ok(match name {
        Some(n) => format!("pong:{}", n),
        None => "pong".to_string(),
    })
}

#[ferrum_command]
fn may_fail(should_fail: bool) -> Result<String, String> {
    if should_fail {
        Err("intentional".to_string())
    } else {
        Ok("ok".to_string())
    }
}

#[ferrum_command]
fn list_inputs(items: serde_json::Value) -> Result<usize, String> {
    let arr = items
        .as_array()
        .ok_or_else(|| "expected array".to_string())?;
    Ok(arr.len())
}

#[test]
fn add_two_numbers() {
    let r = add(json!({ "a": 2, "b": 3 })).expect("ok");
    assert_eq!(r, json!(5));
}

#[test]
fn add_missing_arg_errors() {
    let e = add(json!({ "a": 2 })).expect_err("should fail");
    assert_eq!(
        e["err"],
        json!("failed to parse argument 'b': invalid type: null, expected i64")
    );
}

#[test]
fn add_wrong_type_errors() {
    let e = add(json!({ "a": "two", "b": 3 })).expect_err("should fail");
    assert!(e["err"].as_str().unwrap().contains("'a'"));
}

#[test]
fn greet_strings() {
    let r = greet(json!({ "name": "world" })).expect("ok");
    assert_eq!(r, json!("hello, world"));
}

#[test]
fn optional_ping_present() {
    let r = optional_ping(json!({ "name": "ada" })).expect("ok");
    assert_eq!(r, json!("pong:ada"));
}

#[test]
fn optional_ping_missing_yields_none() {
    let r = optional_ping(json!({})).expect("ok");
    assert_eq!(r, json!("pong"));
}

#[test]
fn optional_ping_null_yields_none() {
    let r = optional_ping(json!({ "name": null })).expect("ok");
    assert_eq!(r, json!("pong"));
}

#[test]
fn may_fail_success_path() {
    let r = may_fail(json!({ "should_fail": false })).expect("ok");
    assert_eq!(r, json!("ok"));
}

#[test]
fn may_fail_error_path_serialised() {
    let e = may_fail(json!({ "should_fail": true })).expect_err("should fail");
    assert_eq!(e["err"], json!("intentional"));
}

#[test]
fn list_inputs_array() {
    let r = list_inputs(json!({ "items": [1, 2, 3] })).expect("ok");
    assert_eq!(r, json!(3));
}
