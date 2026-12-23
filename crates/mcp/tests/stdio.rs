//! Runs `run_stdio` in a child process, as `ugot mcp` does, once with the
//! SDK's own client and once by hand to see every byte on stdout.

use ugot_core::Store;
use rmcp::{model::CallToolRequestParams, transport::TokioChildProcess, ServiceExt};
use serde_json::Value;
use std::{io::{BufRead, BufReader, Write}, path::Path, process::{Command, Stdio}};

const CHILD: &str = "UGOT_MCP_TEST_DB";

fn main() {
    if let Ok(db) = std::env::var(CHILD) {
        ugot_mcp::run_stdio(Store::open(Path::new(&db), &[7; 32]).unwrap()).unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("mail.db");
    let store = Store::open(&db, &[7; 32]).unwrap();
    let command = || { let mut c = Command::new(std::env::current_exe().unwrap()); c.env(CHILD, &db); c };

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let client = ().serve(TokioChildProcess::new(tokio::process::Command::from(command())).unwrap()).await.unwrap();
        assert_eq!(client.list_all_tools().await.unwrap().len(), 10);
        let call = || client.call_tool(CallToolRequestParams::new("list_accounts"));
        assert_eq!(call().await.unwrap().is_error, Some(true));
        // Another process, the app, flips the switch: it counts at once, both ways.
        store.set_setting(ugot_mcp::ENABLED, &true).unwrap();
        assert_eq!(call().await.unwrap().is_error, Some(false));
        store.set_setting(ugot_mcp::ENABLED, &false).unwrap();
        assert_eq!(call().await.unwrap().is_error, Some(true));
        client.cancel().await.unwrap();
    });
    println!("test sdk_client_over_stdio ... ok");

    let mut child = command().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let (mut to, mut from) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()).lines());
    let mut ask = |m: &str| { writeln!(to, "{m}").unwrap(); serde_json::from_str::<Value>(&from.next().unwrap().unwrap()).unwrap() };
    let hello = ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#);
    assert_eq!((hello["id"].as_i64(), hello["result"]["serverInfo"]["name"].as_str()), (Some(1), Some("ugot")));
    // A notification gets no answer, so the next line belongs to the next request.
    let r = ask("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"search_mail\",\"arguments\":{\"query\":\"x\"}}}");
    assert_eq!((r["id"].as_i64(), r["result"]["isError"].as_bool()), (Some(2), Some(true)));
    drop(to);
    assert!(from.next().is_none(), "stdout must end with the protocol");
    let end = child.wait_with_output().unwrap();
    assert!(end.status.success() && end.stderr.is_empty(), "{end:?}");
    println!("test stdout_is_only_protocol_and_it_exits_with_the_client ... ok");
}
