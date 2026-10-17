//! The wire schema is a contract: any change to a wire type must show up here.

#![cfg(test)]

use std::fs;
use std::path::Path;

#[test]
fn the_wire_schema_is_stable() {
    insta::assert_json_snapshot!(velox_protocol::schema());
}

#[test]
fn the_published_schema_matches_the_wire_types() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/protocol/schema.json");
    let published: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        published,
        velox_protocol::schema(),
        "docs/protocol/schema.json is stale; run `just protocol-schema`"
    );
}
