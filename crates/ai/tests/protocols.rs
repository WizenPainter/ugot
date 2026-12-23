mod common;
use common::*;
use ugot_ai::*;
use ugot_core::SecretStore;
use futures::executor::block_on;
use serde_json::{json, Value};
use std::time::Duration;

const ANTHROPIC_TOOL: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"stop_reason":null}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"EqQB"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}

event: ping
data: {"type": "ping"}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Déjame ver 😀"}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"search_mail","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"query\": \"fact"}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"ura\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":2}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":89}}

event: message_stop
data: {"type":"message_stop"}

"#;

fn anthropic_text(text: &str, stop: &str) -> String {
    let t = json!(text);
    format!("event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":{t}}}}}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop}\"}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n")
}
fn data(events: &[Value]) -> String { events.iter().map(|e| format!("data: {e}\r\n\r\n")).collect() }
fn chat(delta: Value, finish: Option<&str>) -> Value { json!({ "id": "c", "object": "chat.completion.chunk", "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] }) }

#[test]
fn anthropic_tools_and_split_characters() {
    let s = serve(vec![sse(ANTHROPIC_TOOL), sse(&anthropic_text("Ana pidió 40 €.", "end_turn"))]);
    let w = world().using("claude", &s.url, "claude-opus-5-6");
    w.mail("1", "", "Factura de marzo", "Son 40 €", "");
    let (text, other, err) = collect(w.ai.ask("¿Cuánto era la factura?".into(), vec![]));
    assert!(err.is_none(), "{err:?}");
    assert_eq!(text, "Déjame ver 😀\n\nAna pidió 40 €.");
    assert_eq!(other, [Chunk::Tool("Searching for factura".into())]); // a search alone is not a source

    let seen = s.seen.lock().unwrap();
    let r = &seen[0];
    assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/v1/messages"));
    assert_eq!((r.header("x-api-key"), r.header("anthropic-version"), r.header("authorization")), (Some("sk-secret-123"), Some("2026-10-21"), None));
    assert_eq!((&r.body["model"], &r.body["stream"]), (&json!("claude-opus-5-6"), &json!(true)));
    for k in ["temperature", "top_p", "top_k", "tool_choice"] { assert!(r.body[k].is_null(), "{k} is refused by current models"); }
    let names: Vec<&str> = r.body["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["search_mail", "read_thread", "list_inbox"]);

    let m = seen[1].body["messages"].as_array().unwrap();
    assert_eq!(m[0], r.body["messages"][0]);
    assert_eq!(m[1]["content"], json!([
        { "type": "thinking", "thinking": "", "signature": "EqQB" }, { "type": "text", "text": "Déjame ver 😀" },
        { "type": "tool_use", "id": "toolu_1", "name": "search_mail", "input": { "query": "factura" } }
    ]));
    assert_eq!((&m[2]["content"][0]["tool_use_id"], &m[2]["content"][0]["is_error"]), (&json!("toolu_1"), &json!(false)));
    assert!(m[2]["content"][0]["content"].as_str().unwrap().contains("Factura de marzo"));
}

#[test]
fn gemini_returns_signatures_unchanged() {
    let w = world();
    let id = w.mail("1", "", "Viaje", "El vuelo sale a las 9", "");
    let part = json!({ "functionCall": { "id": "fc1", "name": "read_thread", "args": { "thread_id": id } }, "thoughtSignature": "sig==" });
    let s = serve(vec![
        sse(&data(&[json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "text": "secret plan", "thought": true }, part] }, "finishReason": "STOP", "index": 0 }] })])),
        sse(&data(&[json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Sale a las " }] } }] }), json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "text": "9 ✈️" }] }, "finishReason": "STOP" }] })])),
    ]);
    let w = w.using("gemini", &format!("{}/v1beta", s.url), "models/gemini-helium");
    let (text, other, err) = collect(w.ai.ask("When is my flight?".into(), vec![]));
    assert!(err.is_none(), "{err:?}");
    assert_eq!(text, "Sale a las 9 ✈️");
    assert_eq!(other, [Chunk::Tool("Reading Viaje".into()), Chunk::Sources(vec![id])]);
    let seen = s.seen.lock().unwrap();
    assert_eq!(seen[0].path, "/v1beta/models/gemini-helium:streamGenerateContent?alt=sse");
    assert_eq!(seen[0].header("x-goog-api-key"), Some("sk-secret-123"));
    assert_eq!(seen[0].body["tools"][0]["functionDeclarations"].as_array().unwrap().len(), 3);
    assert!(seen[0].body["systemInstruction"]["parts"][0]["text"].is_string());
    let c = &seen[1].body["contents"];
    assert_eq!(c[1]["parts"][1], part);
    assert_eq!((&c[2]["role"], &c[2]["parts"][0]["functionResponse"]["id"], &c[2]["parts"][0]["functionResponse"]["name"]), (&json!("user"), &json!("fc1"), &json!("read_thread")));
    assert!(c[2]["parts"][0]["functionResponse"]["response"]["result"].as_str().unwrap().contains("El vuelo sale a las 9"));
}

#[test]
fn chat_completions_with_parallel_tools_and_reasoning() {
    let s = serve(vec![
        sse(&(": OPENROUTER PROCESSING\n\n".to_string() + &data(&[
            chat(json!({ "role": "assistant", "content": null, "reasoning_content": "hm" }), None), chat(json!({ "reasoning_content": "m" }), None),
            chat(json!({ "tool_calls": [{ "index": 0, "id": "a", "type": "function", "function": { "name": "search_mail", "arguments": "" } }] }), None),
            chat(json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "{\"query\":" } }] }), None),
            chat(json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "\"niño\"}" } }, { "index": 1, "id": "b", "type": "function", "function": { "name": "list_inbox", "arguments": "{}" } }] }), None),
            chat(json!({ "tool_calls": [{ "index": 1, "id": "c", "function": { "name": "read_thread", "arguments": "{oops" } }] }), None),
            chat(json!({}), Some("tool_calls")),
        ]) + "data: [DONE]\n\n")),
        sse(&(data(&[chat(json!({ "content": "Nada" }), None), chat(json!({ "content": "." }), Some("stop"))]) + "data: [DONE]\n\n")),
    ]);
    let w = world().using("deepseek", &s.url, "deepseek-flash");
    let (text, other, err) = collect(w.ai.ask("?".into(), vec![Turn { question: "Hi".into(), answer: "Hello".into() }]));
    assert!(err.is_none(), "{err:?}");
    assert_eq!((text.as_str(), other.len()), ("Nada.", 3));
    let seen = s.seen.lock().unwrap();
    assert_eq!((seen[0].path.as_str(), seen[0].header("authorization")), ("/chat/completions", Some("Bearer sk-secret-123")));
    assert!(seen[0].body["messages"][1]["content"].as_str().unwrap().contains("User: Hi\nYou: Hello"));
    let m = seen[1].body["messages"].as_array().unwrap();
    assert_eq!(m[2]["reasoning_content"], "hmm");
    assert_eq!(m[2]["tool_calls"], json!([
        { "id": "a", "type": "function", "function": { "name": "search_mail", "arguments": "{\"query\":\"niño\"}" } },
        { "id": "b", "type": "function", "function": { "name": "list_inbox", "arguments": "{}" } },
        { "id": "c", "type": "function", "function": { "name": "read_thread", "arguments": "{}" } }
    ]));
    assert_eq!(m[3..].iter().map(|m| m["tool_call_id"].as_str().unwrap()).collect::<Vec<_>>(), ["a", "b", "c"]);
    assert!(m[5]["content"].as_str().unwrap().starts_with("Error: "));
}

#[test]
fn openrouter_reasoning_blocks_come_back_whole() {
    let r = |v: Value| chat(json!({ "reasoning_details": [v] }), None);
    let s = serve(vec![
        sse(&data(&[r(json!({ "type": "reasoning.text", "index": 0, "text": "a", "signature": null })), r(json!({ "type": "reasoning.text", "index": 0, "text": "b", "signature": "S" })), r(json!({ "type": "reasoning.encrypted", "index": 1, "data": "X" })),
            chat(json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "list_inbox", "arguments": "{}" } }] }), Some("tool_calls"))])),
        sse(&data(&[chat(json!({ "content": "ok" }), Some("stop"))])),
    ]);
    let w = world().using("openrouter", &s.url, "openrouter/auto");
    assert_eq!(collect(w.ai.ask("?".into(), vec![])).0, "ok");
    assert_eq!(s.seen.lock().unwrap()[1].body["messages"][2]["reasoning_details"], json!([{ "type": "reasoning.text", "index": 0, "text": "ab", "signature": "S" }, { "type": "reasoning.encrypted", "index": 1, "data": "X" }]));
}

#[test]
fn chatgpt_uses_the_responses_api_and_stores_nothing() {
    let call = json!({ "type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "list_inbox", "arguments": "{\"category\":\"primary\"}", "status": "completed" });
    let thought = json!({ "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "gAAA" });
    let done = json!({ "type": "response.completed", "response": { "status": "completed", "error": null } });
    let s = serve(vec![
        sse(&data(&[json!({ "type": "response.created", "response": { "error": null } }), json!({ "type": "response.output_item.done", "output_index": 0, "item": thought }),
            json!({ "type": "response.function_call_arguments.delta", "delta": "{" }), json!({ "type": "response.output_item.done", "output_index": 1, "item": call }), done.clone()])),
        sse(&data(&[json!({ "type": "response.output_text.delta", "delta": "One " }), json!({ "type": "response.output_text.delta", "delta": "mail" }), done])),
    ]);
    let w = world().using("openai", &format!("{}/v1", s.url), "gpt-6.2-sol");
    let (text, other, err) = collect(w.ai.ask("What is new?".into(), vec![]));
    assert!(err.is_none(), "{err:?}");
    assert_eq!((text.as_str(), other), ("One mail", vec![Chunk::Tool("Looking at your inbox".into())]));
    let seen = s.seen.lock().unwrap();
    assert_eq!(seen[0].path, "/v1/responses");
    assert_eq!((&seen[0].body["store"], &seen[0].body["tools"][0]["type"]), (&json!(false), &json!("function")));
    let i = seen[1].body["input"].as_array().unwrap();
    assert_eq!((&i[1], &i[2]), (&thought, &call));
    assert_eq!((&i[3]["type"], &i[3]["call_id"]), (&json!("function_call_output"), &json!("call_1")));
}

#[test]
fn local_servers_need_no_key_and_their_thinking_is_hidden() {
    let events: Vec<Value> = ["\n<th", "ink>I should ñ", "</thi", "nk>\n\nHo", "la"].iter().map(|t| chat(json!({ "content": t }), None)).chain([chat(json!({}), Some("stop"))]).collect();
    let s = serve(vec![sse(&data(&events))]);
    let w = world();
    w.ai.configure(ProviderConfig { preset: "ollama".into(), base_url: format!("{}/v1/", s.url), model: "qwen3".into() }, None).unwrap();
    assert!(w.ai.is_local().unwrap());
    let (text, _, err) = collect(w.ai.rewrite("hola".into(), "Capitalize".into()));
    assert!(err.is_none(), "{err:?}");
    assert_eq!(text, "Hola");
    let r = &s.seen.lock().unwrap()[0];
    assert_eq!((r.path.as_str(), r.header("authorization"), &r.body["tools"]), ("/v1/chat/completions", None, &Value::Null));
}

#[test]
fn a_model_that_never_stops_looking_is_stopped() {
    let again = || sse(&data(&[chat(json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "list_inbox", "arguments": "{}" } }] }), Some("tool_calls"))]));
    let s = serve((0..20).map(|_| again()).collect());
    let w = world().using("mistral", &s.url, "m");
    let (_, other, err) = collect(w.ai.ask("?".into(), vec![]));
    assert!(matches!(err, Some(Error::TooManySteps)));
    assert_eq!((other.len(), s.seen.lock().unwrap().len()), (7, 9));
}

#[test]
fn endings_are_never_mistaken_for_an_answer() {
    let run = |preset: &str, a: Answer| { let s = serve(vec![a]); let r = collect(world().using(preset, &s.url, "m").ai.rewrite("x".into(), "y".into())); (r.0, r.2.expect("an error")) };
    let gem = |v: Value| sse(&data(&[v]));
    assert!(matches!(run("claude", sse(&anthropic_text("Half", "max_tokens"))), (t, Error::Truncated) if t == "Half"));
    assert!(matches!(run("claude", sse(&anthropic_text("No", "refusal"))).1, Error::Refused));
    assert!(matches!(run("claude", sse(&ANTHROPIC_TOOL[..900])).1, Error::Interrupted));
    assert!(matches!(run("claude", sse("event: error\ndata: {\"type\": \"error\", \"error\": {\"type\": \"overloaded_error\", \"message\": \"Overloaded\"}}\n\n")).1, Error::Busy(n) if n == "Claude"));
    assert!(matches!(run("gemini", gem(json!({ "promptFeedback": { "blockReason": "SAFETY" } }))).1, Error::Refused));
    assert!(matches!(run("gemini", gem(json!({ "candidates": [{ "finishReason": "PROHIBITED_CONTENT" }] }))).1, Error::Refused));
    assert!(matches!(run("gemini", gem(json!({ "candidates": [{ "content": { "parts": [{ "text": "a" }] }, "finishReason": "MAX_TOKENS" }] }))).1, Error::Truncated));
    assert!(matches!(run("gemini", gem(json!({ "candidates": [{ "content": { "parts": [{ "text": "a" }] } }] }))).1, Error::Interrupted));
    assert!(matches!(run("gemini", gem(json!({ "candidates": [{ "finishReason": "MALFORMED_FUNCTION_CALL" }] }))).1, Error::Failed { .. }));
    assert!(matches!(run("grok", sse(&data(&[chat(json!({ "content": "a" }), Some("length"))]))).1, Error::Truncated));
    assert!(matches!(run("grok", sse(&data(&[chat(json!({ "content": "a" }), Some("content_filter"))]))).1, Error::Refused));
    assert!(matches!(run("grok", sse(&data(&[chat(json!({ "content": "a" }), None)]))).1, Error::Interrupted));
    assert!(matches!(run("openrouter", sse(&data(&[json!({ "error": { "code": 502, "message": "Provider disconnected" }, "choices": [{ "delta": {}, "finish_reason": "error" }] })]))).1, Error::Busy(_)));
    assert!(matches!(run("openai", sse(&data(&[json!({ "type": "response.incomplete", "response": { "incomplete_details": { "reason": "max_output_tokens" } } })]))).1, Error::Truncated));
    assert!(matches!(run("openai", sse(&data(&[json!({ "type": "response.refusal.delta", "delta": "I" }), json!({ "type": "response.completed" })]))).1, Error::Refused));
    assert!(matches!(run("openai", sse(&data(&[json!({ "type": "response.failed", "response": { "error": { "code": "rate_limit_exceeded", "message": "slow" } } })]))).1, Error::RateLimited { .. }));
    assert!(matches!(run("custom", sse("<html>hello</html>")).1, Error::Failed { .. }));
}

#[test]
fn http_errors_say_what_to_do() {
    let run = |preset: &str, status: u16, body: Value, headers: &str| {
        let mut a = json(status, body);
        a.headers += headers;
        let s = serve(vec![a]);
        collect(world().using(preset, &s.url, "some-model").ai.rewrite("x".into(), "y".into())).2.expect("an error")
    };
    let e = |t: &str, m: &str| json!({ "type": "error", "error": { "type": t, "message": m } });
    let c = |code: &str, m: &str| json!({ "error": { "code": code, "message": m, "type": "x" } });
    assert!(matches!(run("claude", 401, e("authentication_error", "invalid x-api-key"), ""), Error::WrongKey(_)));
    assert!(matches!(run("claude", 400, e("invalid_request_error", "Your credit balance is too low"), ""), Error::OutOfCredit(_)));
    assert!(matches!(run("claude", 400, e("invalid_request_error", "prompt is too long: 9 tokens > 8 maximum"), ""), Error::TooLong { .. }));
    assert!(matches!(run("claude", 404, e("not_found_error", "model: some-model"), ""), Error::UnknownModel { .. }));
    assert!(matches!(run("claude", 529, e("overloaded_error", "Overloaded"), ""), Error::Busy(_)));
    let limited = run("claude", 429, e("rate_limit_error", "slow down"), "retry-after: 12\r\n");
    assert_eq!(limited.to_string(), "Claude is limiting requests. Try again in 12 seconds.");
    assert!(matches!(run("openai", 429, c("credit_balance_exhausted", "x"), ""), Error::OutOfCredit(_)));
    assert!(matches!(run("openai", 400, c("context_length_exceeded", "x"), ""), Error::TooLong { .. }));
    assert!(matches!(run("deepseek", 402, c("invalid_request_error", "Insufficient Balance"), ""), Error::OutOfCredit(_)));
    assert!(matches!(run("gemini", 400, json!({ "error": { "code": 400, "status": "INVALID_ARGUMENT", "message": "API key not valid.", "details": [{ "reason": "API_KEY_INVALID" }] } }), ""), Error::WrongKey(_)));
    assert!(matches!(run("llamacpp", 400, json!({ "error": { "code": 400, "type": "exceed_context_size_error", "message": "the request exceeds the available context size" } }), ""), Error::TooLong { .. }));
    let quoted = run("grok", 400, c("bad", "key sk-secret-123 cannot do that"), "").to_string();
    assert_eq!(quoted, "Grok reported a problem: key [key] cannot do that");
    // A redirect is not followed, so neither key nor mail goes elsewhere.
    let other = serve(vec![sse("")]);
    assert!(matches!(run("grok", 307, json!({}), &format!("location: {}/x\r\n", other.url)), Error::Failed { .. }));
    assert!(other.seen.lock().unwrap().is_empty());
}

#[test]
fn a_stopped_local_server_is_named() {
    let port = { std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() };
    let e = collect(world().using("lmstudio", &format!("http://127.0.0.1:{port}/v1"), "m").ai.rewrite("x".into(), "y".into())).2.unwrap();
    assert_eq!(e.to_string(), format!("LM Studio is not running at http://127.0.0.1:{port}/v1. Start it, then try again."));
    assert!(matches!(collect(world().ai.summarize(1)).2, Some(Error::NotConfigured)));
}

#[test]
fn dropping_a_reply_cancels_the_request() {
    let s = serve(vec![Answer { hang: true, ..sse(&data(&[chat(json!({ "content": "one" }), None)])) }]);
    let w = world().using("grok", &s.url, "m");
    let mut r = w.ai.rewrite("x".into(), "y".into());
    assert_eq!(block_on(r.next()).unwrap().unwrap(), Chunk::Text("one".into()));
    drop(r);
    s.closed.recv_timeout(Duration::from_secs(5)).expect("the connection should close");
}

#[test]
fn text_arrives_while_the_model_is_still_writing_and_the_app_may_run_tokio() {
    let s = serve(vec![Answer { hang: true, ..sse(&data(&[chat(json!({ "content": "one" }), None)])) }]);
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let w = world().using("grok", &s.url, "m");
        let mut r = w.ai.rewrite("x".into(), "y".into());
        assert_eq!(r.next().await.unwrap().unwrap(), Chunk::Text("one".into()));
    }); // everything is dropped inside a runtime
}

#[test]
fn models_are_listed_live() {
    let cfg = |p: &str, u: &str| ProviderConfig { preset: p.into(), base_url: u.into(), model: "".into() };
    let w = world();
    let s = serve(vec![json(200, json!({ "data": [{ "id": "claude-opus-5-6", "type": "model" }, { "id": "claude-haiku-5-5" }], "has_more": false }))]);
    assert_eq!(block_on(w.ai.models(cfg("claude", &s.url), Some(" k ".into()))).unwrap(), ["claude-opus-5-6", "claude-haiku-5-5"]);
    let r = s.seen.lock().unwrap()[0].clone();
    assert_eq!((r.path.as_str(), r.header("x-api-key")), ("/v1/models?limit=1000", Some("k")));
    assert!(w.ai.config().unwrap().is_none() && w.secrets.get("ai-key").unwrap().is_none()); // testing saves nothing

    let s = serve(vec![json(200, json!({ "models": [{ "name": "models/gemini-helium", "supportedGenerationMethods": ["generateContent"] }, { "name": "models/other", "supportedGenerationMethods": ["predict"] }], "nextPageToken": "a+b" })), json(200, json!({ "models": [{ "name": "models/gemini-4-carbon" }] }))]);
    assert_eq!(block_on(w.ai.models(cfg("gemini", &s.url), Some("k".into()))).unwrap(), ["gemini-helium", "gemini-4-carbon"]);
    assert_eq!(s.seen.lock().unwrap()[1].path, "/models?pageSize=1000&pageToken=a%2Bb");

    // OpenRouter lists models to anyone, so the key is checked first.
    let s = serve(vec![json(401, json!({ "error": { "code": 401, "message": "User not found." } }))]);
    assert!(matches!(block_on(w.ai.models(cfg("openrouter", &s.url), Some("k".into()))), Err(Error::WrongKey(_))));
    assert_eq!(s.seen.lock().unwrap()[0].path, "/key");

    let s = serve(vec![json(200, json!({ "object": "list", "data": [{ "id": "gpt-6.2-sol" }, { "id": "text-embedding-3-small" }] }))]);
    assert_eq!(block_on(w.ai.models(cfg("custom", &s.url), None)).unwrap(), ["gpt-6.2-sol"]);
    assert!(matches!(block_on(w.ai.models(cfg("openai", ""), None)), Err(Error::MissingKey(n)) if n == "ChatGPT"));
}

#[test]
fn the_assistant_hears_that_newer_mail_may_be_missing() {
    let ask = |well: bool| {
        let s = serve(vec![sse(&data(&[chat(json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "list_inbox", "arguments": "{}" } }] }), Some("tool_calls"))])), sse(&data(&[chat(json!({ "content": "." }), Some("stop"))]))]);
        let w = world().using("deepseek", &s.url, "deepseek-flash");
        if well { w.store.update_health(w.account, |h| h.receiving.ok(ugot_core::now_ms())).unwrap(); }
        collect(w.ai.ask("Anything new?".into(), vec![]));
        let seen = s.seen.lock().unwrap();
        seen[1].body["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string()
    };
    assert!(ask(false).contains("Newer mail may be missing"));
    assert!(!ask(true).contains("Newer mail"));
}
