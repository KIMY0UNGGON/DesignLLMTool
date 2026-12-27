//! Start the packaged MCP server, create a canvas and optionally save its first page.
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::absolute,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use uuid::Uuid;

fn call(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value> {
    let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    writeln!(writer, "{message}")?;
    writer.flush()?;
    let mut line = String::new();
    loop {
        line.clear();
        ensure!(
            reader.read_line(&mut line)? != 0,
            "{method}: the server closed stdout"
        );
        let mut reply: Value = serde_json::from_str(&line)?;
        if reply["id"] != id {
            continue;
        }
        if let Some(error) = reply.get("error") {
            bail!("{method}: {error}");
        }
        return reply
            .get_mut("result")
            .map(Value::take)
            .context("missing JSON-RPC result");
    }
}

fn probe(mut reader: impl BufRead, mut writer: impl Write) -> Result<Vec<u8>> {
    let info = call(
        &mut reader,
        &mut writer,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "ci-probe", "version": "1"}
        }),
    )?;
    println!(
        "server: {}",
        info.get("serverInfo").context("missing serverInfo")?
    );
    writer.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")?;
    writer.flush()?;

    let mut tool = |id, name: &str, arguments: Value| -> Result<Value> {
        let result = call(
            &mut reader,
            &mut writer,
            id,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )?;
        if result["isError"] == true {
            bail!("{name}: {:.500}", result.to_string());
        }
        Ok(result)
    };
    let guide = tool(2, "design_guide", json!({"background": true}))?;
    let page = guide["content"]
        .as_array()
        .context("missing guide content")?
        .iter()
        .filter(|item| item["type"] == "text")
        .filter_map(|item| item["text"].as_str())
        .find(|text| text.starts_with("# "))
        .context("design_guide returned no guide page")?;
    println!("design_guide: {} characters", page.chars().count());

    let listing = tool(3, "workspace_list", json!({"background": true}))?;
    let workspace = listing["structuredContent"]["workspace_id"]
        .as_str()
        .context("missing workspace_id")?;
    println!("workspace: {workspace}");
    let creation = tool(
        4,
        "artifact_create",
        json!({
            "background": true,
            "request_id": Uuid::new_v4().to_string(),
            "actor": "agent",
            "kind": "canvas",
            "title": "CI probe"
        }),
    )?;
    let created = &creation["structuredContent"];
    let artifact = created.get("artifact").unwrap_or(created);
    let id = artifact["id"].as_str().context("missing artifact id")?;
    let revision = artifact["revision"]
        .as_u64()
        .context("missing artifact revision")?;
    println!("artifact: {id} revision {revision}");

    let rendered = tool(
        5,
        "render_get",
        json!({
            "background": true, "artifact_id": id, "expected_revision": revision, "page_index": 0
        }),
    )?;
    let image = rendered["content"]
        .as_array()
        .context("missing render content")?
        .iter()
        .find(|item| item["type"] == "image")
        .context("render_get returned no image")?;
    let png = STANDARD.decode(image["data"].as_str().context("missing image data")?)?;
    ensure!(
        png.starts_with(b"\x89PNG"),
        "render_get did not return a PNG"
    );
    println!("render_get: {} bytes PNG", png.len());
    Ok(png)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        (2..=3).contains(&args.len()),
        "usage: mcp_probe <DesignLLMTool executable> <scratch workspace folder> [render.png]"
    );
    let mut child = Command::new(absolute(&args[0])?)
        .args(["--mcp", "--background", "--workspace"])
        .arg(&args[1])
        .env("DESIGNLLM_NO_UPDATE_CHECK", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut reader = BufReader::new(child.stdout.take().context("missing stdout pipe")?);
    let writer = child.stdin.take().context("missing stdin pipe")?;
    // Dropping the writer at the end of the probe signals EOF to the server.
    let result = probe(&mut reader, writer).and_then(|png| {
        if let Some(path) = args.get(2) {
            std::fs::write(path, png)?;
        }
        Ok(())
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(30) {
            child.kill()?;
            child.wait()?;
            result?;
            bail!("MCP shutdown timed out");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    result?;
    println!("exit: {}", status.code().unwrap_or(-1));
    ensure!(status.success(), "MCP process failed during shutdown");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_handshake_and_renders_first_page_of_created_revision() {
        let responses = r##"{"method":"notifications/message"}
{"id":1,"result":{"serverInfo":{"name":"test"}}}
{"id":2,"result":{"content":[{"type":"text","text":"summary"},{"type":"text","text":"# Guide"}]}}
{"id":3,"result":{"structuredContent":{"workspace_id":"ws"}}}
{"id":4,"result":{"structuredContent":{"artifact":{"id":"canvas1","revision":42}}}}
{"id":5,"result":{"content":[{"type":"image","data":"iVBORw0KGgo="}]}}
"##;
        let mut sent = Vec::new();
        assert_eq!(
            probe(responses.as_bytes(), &mut sent).unwrap(),
            b"\x89PNG\r\n\x1a\n"
        );
        let calls: Vec<Value> = serde_json::Deserializer::from_slice(&sent)
            .into_iter()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[0]["method"], "initialize");
        assert_eq!(
            calls[1],
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        );
        assert_eq!(calls[2]["params"]["name"], "design_guide");
        assert_eq!(calls[3]["params"]["name"], "workspace_list");
        assert_eq!(calls[4]["params"]["name"], "artifact_create");
        assert_eq!(
            calls[5]["params"],
            json!({"name": "render_get", "arguments": {
                "background": true, "artifact_id": "canvas1", "expected_revision": 42, "page_index": 0
            }})
        );
        let bad = responses.replace("iVBORw0KGgo=", "AA==");
        let error = probe(bad.as_bytes(), std::io::sink()).unwrap_err();
        assert!(error.to_string().contains("did not return a PNG"));
    }

    #[test]
    fn rejects_rpc_errors_tool_failures_and_missing_replies() {
        for (replies, expected) in [
            (r#"{"id":1,"error":{"message":"denied"}}"#, "denied"),
            ("", "closed stdout"),
            (
                r#"{"id":1,"result":{"serverInfo":{}}}
{"id":2,"result":{"isError":true}}"#,
                "design_guide:",
            ),
        ] {
            let err = probe(replies.as_bytes(), std::io::sink()).unwrap_err();
            assert!(err.to_string().contains(expected), "{err}");
        }
    }
}
