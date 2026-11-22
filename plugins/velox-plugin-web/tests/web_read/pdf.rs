//! PDFs served over HTTP: their text, taken on this machine.

use super::*;

/// What is read from an origin that serves `body` as a PDF.
async fn read_pdf(transport: Transport, body: Vec<u8>) -> (tempfile::TempDir, String, ToolResult) {
    let (dir, file) = session();
    let server = origin("application/pdf", body).await;
    let web = Web::start(transport, &Host::saved_at(&file), loopback()).await;
    let source = page(&server);
    let result = web.read(&source).await;
    (dir, source, result)
}

over_both_transports! {
    async fn a_text_pdf_is_read_page_after_page(transport) {
        let (_dir, source, result) = read_pdf(transport, fixture("text.pdf")).await;

        assert!(!result.is_error, "{}", result.text());
        let stored = std::fs::read_to_string(stored_path(&result)).unwrap();
        assert!(stored.starts_with(&provenance(&source, &source)), "{stored}");
        for text in [
            "Hydra Sensor HS-200 Datasheet",
            "It reports over I2C at addresses 0x40 and 0x41 and idles at 0.4 microamps.",
            "Supply voltage ranges from 1.8 to 3.6 volts across the whole temperature range.",
            "Mounting and handling",
            "Reflow the part at a peak temperature of 260 degrees Celsius for no more than ten seconds.",
        ] {
            assert!(stored.contains(text), "lost {text:?} from:\n{stored}");
        }
        assert!(result.text().contains("Hydra Sensor HS-200 Datasheet"), "{}", result.text());
    }

    async fn a_scanned_pdf_is_unreadable_for_want_of_a_text_layer(transport) {
        let (_dir, _, result) = read_pdf(transport, fixture("scanned.pdf")).await;

        assert!(result.is_error);
        assert!(result.text().contains("no text layer"), "{}", result.text());
        assert!(result.text().contains("scan"), "{}", result.text());
    }

    async fn a_body_that_is_no_pdf_is_unreadable(transport) {
        let (_dir, _, result) = read_pdf(transport, b"<html>not a pdf</html>".to_vec()).await;

        assert!(result.is_error);
        assert!(result.text().contains("could not read the PDF"), "{}", result.text());
    }

    async fn a_pdf_over_twenty_mebibytes_is_an_error(transport) {
        let (_dir, _, result) = read_pdf(transport, vec![b'0'; 20 * 1024 * 1024 + 1]).await;

        assert!(result.is_error);
        assert!(result.text().contains("larger than 20 MiB"), "{}", result.text());
    }
}
