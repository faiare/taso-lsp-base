//! `taso_lsp_testing::samples` の結合試験。

use serde_json::Value;
use taso_lsp_testing::{samples, spec};

const URI: &str = "file:///only.txt";

/// クライアントから送る要求と知らせの、`params` の型の名前。
fn params_of_clients() -> Vec<&'static str> {
    let mut names = Vec::new();
    for list in ["requests", "notifications"] {
        for message in spec::sent_by_clients(list) {
            if !message["params"].is_null() {
                names.push(message["params"]["name"].as_str().unwrap());
            }
        }
    }
    assert!(names.contains(&"InitializeParams"));
    names
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn every_sample_is_of_its_type() {
    for name in params_of_clients() {
        let samples = samples::of(name, URI);
        assert!(!samples.is_empty(), "{name}");
        for sample in samples {
            let checked = spec::check(name, &sample);
            assert!(checked.is_ok(), "{name}: {sample}: {checked:?}");
        }
    }
}

#[test]
fn the_first_sample_has_every_property_and_the_last_only_the_required() {
    for name in params_of_clients() {
        let structure = spec::named("structures", "name", name).unwrap();
        let properties = spec::properties(structure);
        let names = |required: bool| {
            let mut names: Vec<_> = properties
                .iter()
                .filter(|property| !required || property["optional"] != true)
                .map(|property| property["name"].as_str().unwrap())
                .collect();
            names.sort_unstable();
            names
        };
        let samples = samples::of(name, URI);
        assert_eq!(keys(&samples[0]), names(false), "{name}");
        assert_eq!(keys(samples.last().unwrap()), names(true), "{name}");
    }
}

fn check_given_uri(value: &Value) {
    match value {
        Value::Array(items) => items.iter().for_each(check_given_uri),
        Value::Object(object) => {
            for (key, value) in object {
                let is_uri = matches!(
                    key.as_str(),
                    "uri" | "rootUri" | "oldUri" | "newUri" | "baseUri" | "scopeUri" | "targetUri"
                );
                match value.as_str() {
                    Some(uri) if is_uri => assert_eq!(uri, URI, "{key}"),
                    _ => check_given_uri(value),
                }
            }
        }
        _ => {}
    }
}

#[test]
fn every_uri_is_the_given_one() {
    for name in params_of_clients() {
        samples::of(name, URI).iter().for_each(check_given_uri);
    }
}
