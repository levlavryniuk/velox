//! The smallest plugin that speaks the protocol: it answers `initialize` by hand, with no
//! dependencies, so that installing it with cargo is quick and needs no network.

use std::io::BufRead;

/// Answers the handshake the way `kind` says, then waits for the Core to hang up.
///
/// - `good`: a plugin `fixture` with a tool, a command and a hook.
/// - `old`: the same, but speaking a protocol major that velox does not.
/// - `token`: a plugin `token-plugin` that refuses to start without a `token` in its config.
pub fn run(kind: &str) {
    let mut stdin = std::io::stdin().lock();
    let mut request = String::new();
    stdin.read_line(&mut request).unwrap();
    let id = request_id(&request);
    let reply = match kind {
        "old" => accept(id, "fixture", "99.0"),
        "token" if request.contains("\"token\"") => accept(id, "token-plugin", "2.0"),
        "token" => refuse(id),
        _ => accept(id, "fixture", "2.0"),
    };
    println!("{reply}");
    for _ in stdin.lines() {}
}

/// The `id` of the request line, which is a number and the first `id` on the line.
fn request_id(request: &str) -> &str {
    let rest = &request[request.find("\"id\":").unwrap() + "\"id\":".len()..];
    &rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap()]
}

fn accept(id: &str, plugin: &str, protocol: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"result":{{"id":"{plugin}","protocol":"{protocol}","providers":[],"tools":[{{"name":"ping","description":"Says pong.","parameters":{{"type":"object"}}}}],"commands":[{{"name":"pong","description":"Says pong too."}}],"hooks":["input"]}}}}"#
    )
}

fn refuse(id: &str) -> String {
    let schema = r#"{"type":"object","properties":{"token":{"type":"string"}},"required":["token"]}"#;
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32000,"message":"the token is missing","data":{{"message":"the token is missing","config_schema":{schema}}}}}}}"#
    )
}
