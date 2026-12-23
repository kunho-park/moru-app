use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::super::{CUSTOM, custom_base};
use crate::{Environment, FolderPurpose, Settings, Shell, ToolPickKind, Workbench};

struct NoShell;

impl Shell for NoShell {
    fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn open_browser(&self, _: &url::Url) -> Result<(), String> {
        Ok(())
    }
}

fn workbench(root: &Path) -> Workbench {
    Workbench::new(
        root.join("data"),
        Environment::Portable {
            fixture: root.to_path_buf(),
            model_origin: None,
            web_origin: None,
        },
        Arc::new(NoShell),
    )
    .unwrap()
}

#[test]
fn addresses() {
    for good in ["https://example.com/v1", "http://192.168.0.5:1234/v1/"] {
        assert!(custom_base(good).is_ok(), "{good}");
    }
    for bad in [
        "",
        "example.com/v1",
        "ftp://example.com/v1",
        "https://user:secret@example.com/v1",
        "https://example.com/v1?key=1",
        "https://example.com/v1#models",
    ] {
        assert!(custom_base(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn a_saved_server_lists_and_resolves_its_models() {
    let temp = tempfile::tempdir().unwrap();
    let wb = workbench(temp.path());
    assert!(wb.resolve_model("custom/gpt-x").is_err());

    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("http://{}/v1", server.local_addr().unwrap());
    let serve = tokio::spawn(async move {
        let (mut socket, _) = server.accept().await.unwrap();
        let mut buf = vec![0; 8192];
        let read = socket.read(&mut buf).await.unwrap();
        let body =
            r#"{"object":"list","data":[{"id":"anthropic/claude-opus-5"},{"id":"not a model"}]}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&buf[..read]).into_owned()
    });

    let saved = wb
        .set_custom_server(format!("{base}/"), None)
        .await
        .unwrap();
    assert_eq!(saved.custom_server, base);
    let models = wb
        .model_catalog(CUSTOM.into(), String::new())
        .await
        .unwrap();
    assert_eq!(
        models.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["custom/anthropic/claude-opus-5"]
    );
    let request = serve.await.unwrap();
    assert!(request.starts_with("GET /v1/models "), "{request}");

    let model = wb.resolve_model("custom/anthropic/claude-opus-5").unwrap();
    assert_eq!(model.base_url, base);
    // Saving the rest of the settings keeps the server.
    let saved = wb
        .save_settings(Settings {
            translate_model: "custom/anthropic/claude-opus-5".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
    assert_eq!(saved.custom_server, base);

    // The QA host reaches only this machine.
    wb.set_custom_server("https://example.com/v1".into(), None)
        .await
        .unwrap();
    assert!(wb.resolve_model("custom/anthropic/claude-opus-5").is_err());
    assert!(
        wb.set_custom_server("example.com".into(), None)
            .await
            .is_err()
    );
}
