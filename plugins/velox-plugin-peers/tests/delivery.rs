//! Real Core boundaries: idle changes wait for input, running changes follow tool results.

#![cfg(test)]

use serde_json::json;
use velox_sdk::Message;
use velox_test_fakes::{Harness, collect, over_both_transports};

fn notices(messages: &[Message]) -> Vec<&str> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::AgentNotice { plugin, text } if plugin == "peers" => Some(text.as_str()),
            Message::AgentNotice { .. }
            | Message::Assistant(_)
            | Message::User { .. }
            | Message::ToolResult { .. } => None,
        })
        .collect()
}

async fn harness(transport: velox_test_fakes::Transport) -> Harness {
    let peers = transport.load(
        velox_plugin_peers::plugin(),
        env!("CARGO_BIN_EXE_velox-plugin-peers"),
    );
    Harness::with_plugins(vec![
        ("files", velox_plugin_files::plugin()),
        ("peers", peers),
    ])
    .await
}

over_both_transports! {
    async fn amending_the_input_that_received_a_notice_delivers_it_again(transport) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tracked");
        std::fs::write(&path, "before").unwrap();
        let mut harness = harness(transport).await;
        let events = harness.submit("read the file").unwrap();
        let request = harness.provider.next_request().await.unwrap();
        request.tool_call("read-1", "read", json!({"path": path}));
        request.finish_tool_use();
        let request = harness.provider.next_request().await.unwrap();
        request.finish();
        collect(events).await;

        std::fs::write(&path, "outside change").unwrap();
        let events = harness.submit("continue").unwrap();
        let request = harness.provider.next_request().await.unwrap();
        assert_eq!(notices(&request.request().messages).len(), 1);
        request.finish();
        collect(events).await;

        let amended = harness.core().amend(1, "amended input").await.unwrap();
        let request = harness.provider.next_request().await.unwrap();
        assert_eq!(notices(&request.request().messages).len(), 1, "amend discarded the delivered notice, so it must be queued again");
        request.finish();
        collect(amended.events).await;
    }

    async fn notices_reach_the_correct_request_without_starting_a_run(transport) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tracked");
        std::fs::write(&path, "before").unwrap();
        let mut harness = harness(transport).await;
        let events = harness.submit("read the file").unwrap();
        let request = harness.provider.next_request().await.unwrap();
        request.tool_call("read-1", "read", json!({"path": path}));
        request.finish_tool_use();
        let request = harness.provider.next_request().await.unwrap();
        request.text("done");
        request.finish();
        collect(events).await;
        let before = harness.provider.recorded().await.len();

        std::fs::write(&path, "while idle").unwrap();
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), harness.core().next_started_run()).await.is_err(), "a file change must not wake an idle session");
        assert_eq!(harness.provider.recorded().await.len(), before);
        let events = harness.submit("continue").unwrap();
        let request = harness.provider.next_request().await.unwrap();
        let messages = &request.request().messages;
        assert!(matches!(messages.get(messages.len() - 2), Some(Message::User {text}) if text == "continue"));
        assert!(matches!(messages.last(), Some(Message::AgentNotice {plugin, text}) if plugin == "peers" && text.contains("tracked")));
        request.tool_call("read-2", "read", json!({"path": path}));
        request.finish_tool_use();
        let request = harness.provider.next_request().await.unwrap();
        std::fs::write(&path, "while running").unwrap();
        request.tool_call("read-other", "read", json!({"path": dir.path()}));
        request.finish_tool_use();
        let request = harness.provider.next_request().await.unwrap();
        assert_eq!(notices(&request.request().messages).len(), 2, "the tool_result hook queues a notice before the next boundary");
        request.text("done");
        request.finish();
        collect(events).await;

        let mut resumed = harness.resumed().await;
        let events = resumed.submit("after resume").unwrap();
        let request = resumed.provider.next_request().await.unwrap();
        assert_eq!(notices(&request.request().messages).len(), 2, "one notice per read, even after resume");
        request.text("done");
        request.finish();
        collect(events).await;

        let handle = resumed.session_lines().into_iter().find(|line| line["kind"] == "handle").unwrap();
        std::fs::write(&path, "after discarded reads").unwrap();
        let amended = resumed.core().amend(0, "start over").await.unwrap();
        let request = resumed.provider.next_request().await.unwrap();
        assert_eq!(notices(&request.request().messages), Vec::<&str>::new(), "amend no longer tracks discarded reads or replays their notices");
        request.text("done");
        request.finish();
        collect(amended.events).await;
        assert_eq!(resumed.session_lines().into_iter().find(|line| line["kind"] == "handle").unwrap(), handle, "amend keeps the session's handle");
        assert!(resumed.session_lines().iter().all(|line| line["kind"] != "noticed"), "amend also cuts delivery receipts");
    }
}
