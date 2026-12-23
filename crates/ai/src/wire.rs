//! One conversation in each provider's own JSON. What a model sent is kept and
//! returned as it came, because reasoning and signatures must survive tool calls.

use crate::{Error, Protocol, Result};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire { Anthropic, Gemini, Chat, Responses }

impl Wire {
    pub fn of(p: &crate::Preset) -> Self {
        match p.protocol {
            Protocol::Anthropic => Wire::Anthropic,
            Protocol::Gemini => Wire::Gemini,
            Protocol::OpenAi if p.id == "openai" => Wire::Responses,
            Protocol::OpenAi => Wire::Chat,
        }
    }
}

pub(crate) struct Tool { pub name: &'static str, pub description: &'static str, pub parameters: Value }

/// `args` is null when the model wrote something that is not JSON.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Call { pub id: String, pub name: String, pub args: Value }

pub(crate) struct Conversation { pub wire: Wire, system: String, tools: Vec<Tool>, items: Vec<Value> }

/// Room for the model's thinking as well as its answer; every current Claude model accepts it.
const ANTHROPIC_MAX_TOKENS: u32 = 32_000;

impl Conversation {
    pub fn new(wire: Wire, system: String, user: String, tools: Vec<Tool>) -> Self {
        let first = match wire {
            Wire::Gemini => json!({ "role": "user", "parts": [{ "text": user }] }),
            _ => json!({ "role": "user", "content": user }),
        };
        Self { wire, system, tools, items: vec![first] }
    }

    pub fn body(&self, model: &str) -> Value {
        let function = |t: &Tool| json!({ "name": t.name, "description": t.description, "parameters": t.parameters });
        let (mut body, tools): (Value, Vec<Value>) = match self.wire {
            Wire::Anthropic => (
                json!({ "model": model, "max_tokens": ANTHROPIC_MAX_TOKENS, "stream": true, "system": self.system, "messages": self.items }),
                self.tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.parameters })).collect(),
            ),
            Wire::Gemini => (
                json!({ "systemInstruction": { "parts": [{ "text": self.system }] }, "contents": self.items }),
                if self.tools.is_empty() { vec![] } else { vec![json!({ "functionDeclarations": self.tools.iter().map(function).collect::<Vec<_>>() })] },
            ),
            Wire::Chat => {
                let mut messages = vec![json!({ "role": "system", "content": self.system })];
                messages.extend(self.items.iter().cloned());
                (json!({ "model": model, "stream": true, "messages": messages }), self.tools.iter().map(|t| json!({ "type": "function", "function": function(t) })).collect())
            }
            Wire::Responses => (
                // OpenAI keeps responses for later use unless told not to.
                json!({ "model": model, "stream": true, "store": false, "instructions": self.system, "input": self.items }),
                self.tools.iter().map(|t| { let mut f = function(t); f["type"] = "function".into(); f["strict"] = false.into(); f }).collect(),
            ),
        };
        if !tools.is_empty() { body["tools"] = tools.into(); }
        body
    }

    pub fn model_said(&mut self, items: Vec<Value>) { self.items.extend(items); }

    pub fn tool_results(&mut self, results: Vec<(Call, Result<String, String>)>) {
        let rows = results.into_iter().map(|(call, r)| {
            let failed = r.is_err();
            let text = r.unwrap_or_else(|e| format!("Error: {e}"));
            match self.wire {
                Wire::Anthropic => json!({ "type": "tool_result", "tool_use_id": call.id, "content": text, "is_error": failed }),
                Wire::Gemini => {
                    let mut f = json!({ "name": call.name, "response": { "result": text } });
                    if !call.id.is_empty() { f["id"] = call.id.into(); }
                    json!({ "functionResponse": f })
                }
                Wire::Chat => json!({ "role": "tool", "tool_call_id": call.id, "content": text }),
                Wire::Responses => json!({ "type": "function_call_output", "call_id": call.id, "output": text }),
            }
        }).collect::<Vec<_>>();
        match self.wire {
            Wire::Anthropic => self.items.push(json!({ "role": "user", "content": rows })),
            Wire::Gemini => self.items.push(json!({ "role": "user", "parts": rows })),
            Wire::Chat | Wire::Responses => self.items.extend(rows),
        }
    }
}

/// A failure inside a stream that began well, before it is given its message.
#[derive(Debug)]
pub(crate) enum Broken { Known(Error), Reported(Value) }
impl From<Error> for Broken { fn from(e: Error) -> Self { Broken::Known(e) } }

/// Reads one streamed answer.
pub(crate) struct Reader {
    wire: Wire,
    /// Content blocks, parts, tool calls or output items, by wire.
    parts: Vec<Value>,
    /// Arguments still arriving, beside `parts`.
    args: Vec<String>,
    text: String,
    extra: Map<String, Value>,
    think: Think,
    stop: Option<String>,
    refused: bool,
    pub done: bool,
    pub any: bool,
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn append(v: &mut Value, more: &str) {
    match v { Value::String(s) => s.push_str(more), _ => *v = more.into() }
}
fn parse_args(s: &str) -> Value {
    if s.trim().is_empty() { return json!({}); }
    serde_json::from_str(s).ok().filter(Value::is_object).unwrap_or(Value::Null)
}

impl Reader {
    pub fn new(wire: Wire) -> Self {
        Self { wire, parts: vec![], args: vec![], text: String::new(), extra: Map::new(), think: Think::Start(String::new()), stop: None, refused: false, done: false, any: false }
    }

    /// Text to show, possibly empty.
    pub fn event(&mut self, data: &str) -> Result<String, Broken> {
        if data.trim() == "[DONE]" { self.done = true; return Ok(self.think.flush()); }
        // Unknown and unreadable events are skipped; a missing ending is caught by `finish`.
        let Ok(e) = serde_json::from_str::<Value>(data) else { return Ok(String::new()) };
        if e["type"] == "error" || e["error"].is_object() || e["error"].is_string() { return Err(Broken::Reported(e)); }
        self.any = true;
        match self.wire {
            Wire::Anthropic => Ok(self.anthropic(&e)),
            Wire::Gemini => Ok(self.gemini(&e)),
            Wire::Chat => Ok(self.chat(&e)),
            Wire::Responses => self.responses(&e),
        }
    }

    fn anthropic(&mut self, e: &Value) -> String {
        match str_of(e, "type") {
            "content_block_start" => { self.parts.push(e["content_block"].clone()); self.args.push(String::new()); return str_of(&e["content_block"], "text").into(); }
            "content_block_delta" => {
                let (d, i) = (&e["delta"], e["index"].as_u64().unwrap_or(u64::MAX) as usize);
                let (Some(block), Some(args)) = (self.parts.get_mut(i), self.args.get_mut(i)) else { return String::new() };
                match str_of(d, "type") {
                    "text_delta" => { append(&mut block["text"], str_of(d, "text")); return str_of(d, "text").into(); }
                    "thinking_delta" => append(&mut block["thinking"], str_of(d, "thinking")),
                    "signature_delta" => append(&mut block["signature"], str_of(d, "signature")),
                    "input_json_delta" => args.push_str(str_of(d, "partial_json")),
                    _ => {}
                }
            }
            "message_delta" => if let Some(s) = e["delta"]["stop_reason"].as_str() { self.stop = Some(s.into()); },
            "message_stop" => self.done = true,
            _ => {}
        }
        String::new()
    }

    fn gemini(&mut self, e: &Value) -> String {
        if e["promptFeedback"]["blockReason"].is_string() { self.refused = true; }
        let c = &e["candidates"][0];
        let mut out = String::new();
        for p in c["content"]["parts"].as_array().into_iter().flatten() {
            if p["thought"] != true { out += str_of(p, "text"); }
            self.parts.push(p.clone());
        }
        if let Some(s) = c["finishReason"].as_str() { self.stop = Some(s.into()); }
        out
    }

    fn chat(&mut self, e: &Value) -> String {
        let c = &e["choices"][0];
        let d = &c["delta"];
        let mut out = match &d["content"] {
            Value::String(s) => self.think.push(s),
            // Mistral sends typed pieces when it also sends its thinking.
            Value::Array(a) => a.iter().filter(|p| p["type"] == "text").map(|p| str_of(p, "text")).collect(),
            _ => String::new(),
        };
        if d["refusal"].as_str().is_some_and(|r| !r.is_empty()) { self.refused = true; }
        // DeepSeek and OpenRouter reject the next request unless these come back.
        if let Some(r) = d["reasoning_content"].as_str() { append(self.extra.entry("reasoning_content").or_insert(Value::Null), r); }
        for r in d["reasoning_details"].as_array().into_iter().flatten() {
            if let Value::Array(all) = self.extra.entry("reasoning_details").or_insert(json!([])) { merge_reasoning(all, r); }
        }
        for t in d["tool_calls"].as_array().into_iter().flatten() {
            let id = str_of(t, "id");
            let known = match t["index"].as_u64() {
                Some(i) => self.parts.iter().rposition(|p| p["index"] == i),
                None if id.is_empty() => self.parts.len().checked_sub(1),
                None => self.parts.iter().position(|p| p["id"] == id),
            // Some servers number every call 0 and tell them apart only by id.
            }.filter(|&i| id.is_empty() || self.parts[i]["id"] == id);
            let i = known.unwrap_or_else(|| {
                let n = self.parts.len();
                self.parts.push(json!({ "index": t["index"], "id": if id.is_empty() { format!("call_{n}") } else { id.into() }, "name": "" }));
                self.args.push(String::new());
                n
            });
            let f = &t["function"];
            if !str_of(f, "name").is_empty() { self.parts[i]["name"] = f["name"].clone(); }
            match &f["arguments"] { Value::String(s) => self.args[i].push_str(s), v @ Value::Object(_) => self.args[i] = v.to_string(), _ => {} }
        }
        if let Some(s) = c["finish_reason"].as_str() { self.stop = Some(s.into()); out += &self.think.flush(); }
        self.text += &out;
        out
    }

    fn responses(&mut self, e: &Value) -> Result<String, Broken> {
        match str_of(e, "type") {
            "response.output_text.delta" => return Ok(str_of(e, "delta").into()),
            "response.refusal.delta" | "response.refusal.done" => self.refused = true,
            "response.output_item.done" => self.parts.push(e["item"].clone()),
            "response.completed" => { self.stop = Some("completed".into()); self.done = true; }
            "response.incomplete" => { self.stop = Some(str_of(&e["response"]["incomplete_details"], "reason").into()); self.done = true; }
            "response.failed" => return Err(Broken::Reported(e["response"].clone())),
            _ => {}
        }
        Ok(String::new())
    }

    /// What to repeat to the model on the next request, and the tools it asked for.
    pub fn finish(self) -> Result<(Vec<Value>, Vec<Call>), Broken> {
        if self.refused { return Err(Error::Refused.into()); }
        let stop = self.stop.as_deref();
        if stop.is_none() && !(self.wire == Wire::Chat && self.done) { return Err(Error::Interrupted.into()); }
        match stop.unwrap_or("stop") {
            "refusal" | "content_filter" | "SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" | "RECITATION" | "LANGUAGE" => return Err(Error::Refused.into()),
            "max_tokens" | "model_context_window_exceeded" | "length" | "model_length" | "MAX_TOKENS" | "max_output_tokens" => return Err(Error::Truncated.into()),
            "end_turn" | "stop_sequence" | "tool_use" | "stop" | "tool_calls" | "function_call" | "STOP" | "completed" => {}
            // Gemini's MALFORMED_FUNCTION_CALL, chat's "error" and whatever comes next.
            other if self.wire != Wire::Chat || matches!(other, "error" | "insufficient_system_resource") => return Err(Broken::Reported(json!({ "error": { "message": format!("the answer ended with \"{other}\"") } }))),
            _ => {}
        }
        Ok(match self.wire {
            Wire::Anthropic => {
                let mut calls = vec![];
                let mut blocks = self.parts;
                for (b, args) in blocks.iter_mut().zip(&self.args) {
                    if b["type"] != "tool_use" { continue; }
                    if !args.is_empty() { b["input"] = parse_args(args); }
                    calls.push(Call { id: str_of(b, "id").into(), name: str_of(b, "name").into(), args: b["input"].clone() });
                    if !b["input"].is_object() { b["input"] = json!({}); }
                }
                if stop != Some("tool_use") { calls.clear(); }
                blocks.retain(|b| b["type"] != "text" || b["text"] != "");
                (vec![json!({ "role": "assistant", "content": blocks })], calls)
            }
            Wire::Gemini => {
                let calls = self.parts.iter().map(|p| &p["functionCall"]).filter(|f| f.is_object())
                    .map(|f| Call { id: str_of(f, "id").into(), name: str_of(f, "name").into(), args: if f["args"].is_null() { json!({}) } else { f["args"].clone() } }).collect();
                (vec![json!({ "role": "model", "parts": self.parts })], calls)
            }
            Wire::Chat => {
                let calls: Vec<Call> = self.parts.iter().zip(&self.args).map(|(p, a)| Call { id: str_of(p, "id").into(), name: str_of(p, "name").into(), args: parse_args(a) }).collect();
                let mut m = json!({ "role": "assistant", "content": if self.text.is_empty() { Value::Null } else { self.text.into() } });
                for (k, v) in self.extra { m[k.as_str()] = v; }
                m["tool_calls"] = calls.iter().map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": if c.args.is_null() { "{}".into() } else { c.args.to_string() } } })).collect();
                (vec![m], calls)
            }
            Wire::Responses => {
                let calls = self.parts.iter().filter(|i| i["type"] == "function_call")
                    .map(|i| Call { id: str_of(i, "call_id").into(), name: str_of(i, "name").into(), args: parse_args(str_of(i, "arguments")) }).collect();
                (self.parts, calls)
            }
        })
    }
}

/// OpenRouter streams each reasoning block in pieces that share an index.
fn merge_reasoning(all: &mut Vec<Value>, piece: &Value) {
    let same = all.last_mut().filter(|l| !piece["index"].is_null() && l["index"] == piece["index"] && l["type"] == piece["type"]);
    let (Some(Value::Object(last)), Value::Object(piece)) = (same, piece) else { all.push(piece.clone()); return };
    for (k, v) in piece {
        match (k.as_str(), v) {
            ("text" | "summary" | "data", Value::String(s)) => append(last.entry(k.as_str()).or_insert(Value::Null), s),
            (_, Value::Null) => {}
            _ => { last.insert(k.clone(), v.clone()); }
        }
    }
}

/// Drops a leading `<think>…</think>`, which some local servers leave in the answer.
enum Think { Start(String), Inside(String), Past }

impl Think {
    fn push(&mut self, s: &str) -> String {
        const OPEN: &str = "<think>";
        const CLOSE: &str = "</think>";
        match self {
            Think::Past => s.into(),
            Think::Start(held) => {
                held.push_str(s);
                let t = held.trim_start();
                if let Some(rest) = t.strip_prefix(OPEN) {
                    let rest = rest.to_string();
                    *self = Think::Inside(String::new());
                    return self.push(&rest);
                }
                if OPEN.starts_with(t) { return String::new(); }
                let out = t.to_string();
                *self = Think::Past;
                out
            }
            Think::Inside(held) => {
                held.push_str(s);
                if let Some(i) = held.find(CLOSE) {
                    let rest = held[i + CLOSE.len()..].trim_start().to_string();
                    *self = Think::Start(rest);
                    return self.push("");
                }
                let mut keep = held.len().saturating_sub(CLOSE.len());
                while !held.is_char_boundary(keep) { keep -= 1; }
                held.drain(..keep);
                String::new()
            }
        }
    }
    fn flush(&mut self) -> String {
        match std::mem::replace(self, Think::Past) { Think::Start(s) => s.trim_start().into(), _ => String::new() }
    }
}
