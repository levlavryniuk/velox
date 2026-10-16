//! Prints the wire schema; `just protocol-schema` writes it to `docs/protocol/schema.json`.

#[expect(
    clippy::print_stdout,
    reason = "this example exists to print the schema"
)]
fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&velox_protocol::schema()).unwrap_or_default()
    );
}
