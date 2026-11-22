//! A path in place of a URL: a PDF on disk is read the way a remote one is, and any other file
//! is left to `read`.

use super::*;

/// A working directory holding `files`, and a session that works in it.
struct Workspace {
    dir: tempfile::TempDir,
    session: PathBuf,
}

impl Workspace {
    fn with(files: &[(&str, Vec<u8>)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let session = dir.path().join("sessions").join("s.jsonl");
        Self { dir, session }
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).display().to_string()
    }

    /// Reads `source` with no network to reach: nothing is allowed.
    async fn read(&self, transport: Transport, source: &str) -> ToolResult {
        let host = Host::working_in(&self.session, self.dir.path());
        Web::start(transport, &host, json!({}))
            .await
            .read(source)
            .await
    }
}

over_both_transports! {
    async fn a_pdf_is_read_by_its_path_from_the_working_directory(transport) {
        let workspace = Workspace::with(&[("docs/sheet.pdf", fixture("text.pdf"))]);

        let result = workspace.read(transport, "docs/sheet.pdf").await;

        assert!(!result.is_error, "{}", result.text());
        let place = workspace.path("docs/sheet.pdf");
        let stored = std::fs::read_to_string(stored_path(&result)).unwrap();
        assert!(stored.starts_with(&provenance(&place, &place)), "{stored}");
        assert!(stored.contains("Reflow the part at a peak temperature of 260 degrees Celsius"), "{stored}");
        assert_eq!(
            stored_path(&result).parent().unwrap(),
            workspace.session.with_extension("web"),
        );
    }

    async fn a_pdf_is_read_by_an_absolute_path_too(transport) {
        let workspace = Workspace::with(&[("sheet.pdf", fixture("text.pdf"))]);

        let result = workspace.read(transport, &workspace.path("sheet.pdf")).await;

        assert!(!result.is_error, "{}", result.text());
        assert!(result.text().contains("Hydra Sensor HS-200 Datasheet"), "{}", result.text());
    }

    async fn a_scanned_pdf_on_disk_is_unreadable_for_want_of_a_text_layer(transport) {
        let workspace = Workspace::with(&[("scan.pdf", fixture("scanned.pdf"))]);

        let result = workspace.read(transport, "scan.pdf").await;

        assert!(result.is_error);
        assert!(result.text().contains("no text layer"), "{}", result.text());
    }

    async fn any_other_file_is_left_to_read(transport) {
        let workspace = Workspace::with(&[
            ("notes.txt", b"just some notes".to_vec()),
            ("empty", Vec::new()),
            ("renamed.pdf", b"<html>not a pdf</html>".to_vec()),
        ]);

        for source in ["notes.txt", "empty", "renamed.pdf"] {
            let result = workspace.read(transport, source).await;

            assert!(result.is_error, "{source}");
            assert!(result.text().contains("is not a PDF"), "{source}: {}", result.text());
            assert!(result.text().contains("`read`"), "{source}: {}", result.text());
        }
    }

    async fn a_file_that_is_not_there_cannot_be_opened(transport) {
        let workspace = Workspace::with(&[]);

        let result = workspace.read(transport, "missing.pdf").await;

        assert!(result.is_error);
        assert!(result.text().contains("could not open"), "{}", result.text());
        assert!(result.text().contains("missing.pdf"), "{}", result.text());
    }

    async fn a_pdf_over_twenty_mebibytes_is_an_error(transport) {
        let mut huge = b"%PDF-".to_vec();
        huge.resize(20 * 1024 * 1024 + 1, b'0');
        let workspace = Workspace::with(&[("huge.pdf", huge)]);

        let result = workspace.read(transport, "huge.pdf").await;

        assert!(result.is_error);
        assert!(result.text().contains("larger than 20 MiB"), "{}", result.text());
    }
}
