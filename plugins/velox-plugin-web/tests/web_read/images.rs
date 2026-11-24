//! Images: downloaded whole and stored for `read` to show.

use super::*;

/// The start of a PNG, which is all a download needs to be taken for one.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";

async fn read_image(
    transport: Transport,
    content_type: &str,
    body: Vec<u8>,
) -> (tempfile::TempDir, String, Web, ToolResult) {
    let (dir, file) = session();
    let server = origin(content_type, body).await;
    let web = Web::start(transport, &Host::saved_at(&file), loopback()).await;
    let source = page(&server);
    let result = web.read(&source).await;
    (dir, source, web, result)
}

over_both_transports! {
    async fn an_image_is_stored_as_it_came_for_read_to_show(transport) {
        let (_dir, source, _web, result) = read_image(transport, "image/png", PNG.to_vec()).await;

        assert!(!result.is_error, "{}", result.text());
        let path = stored_path(&result);
        assert_eq!(std::fs::read(&path).unwrap(), PNG);
        assert_eq!(path.extension().unwrap(), "png");
        assert_eq!(mode(&path), 0o600);
        let expected = format!(
            "{}\n\nImage: image/png, {} bytes.\nStored at: {}\nLook at it with `read`.\n",
            provenance(&source, &source),
            PNG.len(),
            path.display(),
        );
        assert_eq!(result.text(), expected);
        assert_eq!(result.details["kind"], "image");
        assert_eq!(result.details["media_type"], "image/png");
    }

    async fn an_image_read_cannot_show_is_stored_and_said_so(transport) {
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec();
        let (_dir, _, _web, result) = read_image(transport, "image/svg+xml", svg).await;

        assert!(!result.is_error, "{}", result.text());
        assert_eq!(stored_path(&result).extension().unwrap(), "svg");
        assert!(result.text().contains("`read` cannot show this kind of image."), "{}", result.text());
    }

    async fn an_image_over_ten_mebibytes_is_an_error(transport) {
        let (_dir, _, _web, result) = read_image(transport, "image/png", vec![0; 10 * 1024 * 1024 + 1]).await;

        assert!(result.is_error);
        assert!(result.text().contains("larger than 10 MiB"), "{}", result.text());
    }

    async fn the_card_of_an_image_names_its_type_and_size(transport) {
        let (_dir, source, web, result) = read_image(transport, "image/png", PNG.to_vec()).await;

        let body = lines(&web.plugin, DisplayRequest::Result {
            tool: "web_read".to_owned(),
            args: json!({ "source": source }),
            result: result.clone(),
            partial: false,
        }).await.unwrap();

        assert_eq!(body, [format!("image/png, {} bytes, stored at {}", PNG.len(), stored_path(&result).display())]);
    }
}
