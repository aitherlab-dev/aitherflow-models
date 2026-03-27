mod client;
mod config;
mod files;
mod secrets;
mod types;
mod vision;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::sync::mpsc;
use std::thread;
use tracing::{error, info};

use types::{
    ChatMessage, ContentPart, ImageUrlData, MessageContent, Provider, Role,
};

// ── JSON-RPC types ──

#[derive(Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: String,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
struct JsonRpcResponse {
    jsonrpc: String,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

impl JsonRpcResponse {
    fn success(id: Value, result: Value) -> Self {
        Self { jsonrpc: "2.0".into(), id, result: Some(result), error: None }
    }
    fn tool_result(id: Value, text: String) -> Self {
        Self::success(id, json!({ "content": [{"type": "text", "text": text}] }))
    }
    fn tool_error(id: Value, text: String) -> Self {
        Self::success(id, json!({ "content": [{"type": "text", "text": text}], "isError": true }))
    }
    fn error(id: Value, code: i32, message: String) -> Self {
        Self { jsonrpc: "2.0".into(), id, result: None, error: Some(json!({"code": code, "message": message})) }
    }
}

// ── Event loop ──

enum Event {
    StdinLine(String),
    ToolResult(JsonRpcResponse),
    StdinClosed,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "aitherflow_models=info".parse().unwrap()),
        )
        .init();

    info!("aitherflow-models server starting");

    let (event_tx, event_rx) = mpsc::channel::<Event>();

    // Stdin reader thread
    let stdin_tx = event_tx.clone();
    thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(l) => {
                    let l = l.trim().to_string();
                    if !l.is_empty() && stdin_tx.send(Event::StdinLine(l)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    error!("Failed to read stdin: {e}");
                    break;
                }
            }
        }
        let _ = stdin_tx.send(Event::StdinClosed);
    });

    let mut stdout = io::stdout();
    let mut pending_tools: usize = 0;
    let mut stdin_closed = false;

    for event in &event_rx {
        match event {
            Event::StdinClosed => {
                stdin_closed = true;
                if pending_tools == 0 {
                    break;
                }
                info!("Stdin closed, waiting for {pending_tools} pending tool call(s)");
            }
            Event::ToolResult(response) => {
                pending_tools = pending_tools.saturating_sub(1);
                write_response(&mut stdout, &response);
                if stdin_closed && pending_tools == 0 {
                    break;
                }
            }
            Event::StdinLine(line) => {
                let request: JsonRpcRequest = match serde_json::from_str(&line) {
                    Ok(r) => r,
                    Err(e) => {
                        error!("Failed to parse request: {e}");
                        let resp = JsonRpcResponse::error(Value::Null, -32700, format!("Parse error: {e}"));
                        write_response(&mut stdout, &resp);
                        continue;
                    }
                };

                let id = match request.id {
                    Some(id) => id,
                    None => {
                        if request.method == "notifications/initialized" {
                            info!("Client initialized notification received");
                        }
                        continue;
                    }
                };

                let response = match request.method.as_str() {
                    "initialize" => handle_initialize(id),
                    "tools/list" => handle_tools_list(id),
                    "tools/call" => {
                        pending_tools += 1;
                        handle_tools_call(id, &request.params, &event_tx);
                        continue;
                    }
                    method => {
                        info!("Unknown method: {method}");
                        JsonRpcResponse::error(id, -32601, format!("Method not found: {method}"))
                    }
                };

                write_response(&mut stdout, &response);
            }
        }
    }

    info!("aitherflow-models server shutting down");
}

fn write_response(stdout: &mut io::Stdout, response: &JsonRpcResponse) {
    match serde_json::to_string(response) {
        Ok(json) => {
            if let Err(e) = writeln!(stdout, "{json}") {
                error!("Failed to write response: {e}");
            }
            if let Err(e) = stdout.flush() {
                error!("Failed to flush stdout: {e}");
            }
        }
        Err(e) => error!("Failed to serialize response: {e}"),
    }
}

// ── MCP handlers ──

fn handle_initialize(id: Value) -> JsonRpcResponse {
    info!("Client connected (initialize)");
    JsonRpcResponse::success(id, json!({
        "protocolVersion": "2024-11-05",
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "aitherflow-models",
            "version": env!("CARGO_PKG_VERSION")
        }
    }))
}

fn handle_tools_list(id: Value) -> JsonRpcResponse {
    JsonRpcResponse::success(id, json!({
        "tools": [
            {
                "name": "call_model",
                "description": "Call an external AI model (OpenRouter/Google Gemini/Ollama) with a prompt. Use this to get responses from models like GPT-4o, Gemini, Llama, etc.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "provider": { "type": "string", "enum": ["openrouter", "google", "ollama"], "description": "The model provider to use" },
                        "model": { "type": "string", "description": "Model ID (e.g. 'openai/gpt-4o', 'gemini-2.5-flash')" },
                        "prompt": { "type": "string", "description": "The prompt text to send to the model" },
                        "system_prompt": { "type": "string", "description": "Optional system prompt to set context" },
                        "max_tokens": { "type": "number", "description": "Maximum tokens in response (optional)" }
                    },
                    "required": ["provider", "model", "prompt"]
                }
            },
            {
                "name": "call_vision",
                "description": "Analyze images or video files using a vision-capable model. Images are encoded directly; video files have frames extracted via ffmpeg. Supports PNG, JPG, GIF, WebP, BMP images and MP4, MOV, AVI, MKV, MTS, MXF, R3D, WebM video.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "provider": { "type": "string", "enum": ["openrouter", "google", "ollama"], "description": "The model provider to use" },
                        "model": { "type": "string", "description": "Vision-capable model ID" },
                        "prompt": { "type": "string", "description": "What to analyze or look for in the images/video" },
                        "file_paths": { "type": "array", "items": { "type": "string" }, "description": "Absolute paths to image or video files" },
                        "profile": {
                            "type": "object", "description": "Video processing profile (optional)",
                            "properties": {
                                "strategy": { "type": "string", "enum": ["auto", "native_video", "extract_frames"] },
                                "framesPerClip": { "type": "number" },
                                "fps": { "type": "number" },
                                "sceneDetection": { "type": "boolean" },
                                "sceneThreshold": { "type": "number" },
                                "resolution": { "type": "number" },
                                "jpegQuality": { "type": "number" }
                            }
                        },
                        "max_tokens": { "type": "number", "description": "Maximum tokens in response (optional)" }
                    },
                    "required": ["provider", "model", "prompt", "file_paths"]
                }
            },
            {
                "name": "analyze_directory",
                "description": "Analyze all video and image files in a directory using a vision model. Processes files sequentially and returns per-file analysis.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "provider": { "type": "string", "enum": ["openrouter", "google", "ollama"] },
                        "model": { "type": "string", "description": "Vision-capable model ID" },
                        "prompt": { "type": "string", "description": "What to analyze in each file" },
                        "directory": { "type": "string", "description": "Absolute path to the directory" },
                        "profile": { "type": "object", "description": "Video processing profile (optional)" },
                        "max_tokens": { "type": "number" }
                    },
                    "required": ["provider", "model", "prompt", "directory"]
                }
            },
            {
                "name": "list_models",
                "description": "List available models from a provider. Returns model IDs, names, and context lengths.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "provider": { "type": "string", "enum": ["openrouter", "google", "ollama"] }
                    },
                    "required": ["provider"]
                }
            }
        ]
    }))
}

fn handle_tools_call(id: Value, params: &Value, event_tx: &mpsc::Sender<Event>) {
    let tool_name = params.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let tx = event_tx.clone();

    // Spawn async work on tokio runtime
    tokio::spawn(async move {
        let result = match tool_name.as_str() {
            "call_model" => tool_call_model(&args).await,
            "call_vision" => tool_call_vision(&args).await,
            "analyze_directory" => tool_analyze_directory(&args).await,
            "list_models" => tool_list_models(&args).await,
            _ => Err(format!("Unknown tool: {tool_name}")),
        };

        let response = match result {
            Ok(text) => JsonRpcResponse::tool_result(id, text),
            Err(e) => JsonRpcResponse::tool_error(id, e),
        };
        let _ = tx.send(Event::ToolResult(response));
    });
}

// ── Tool implementations ──

fn parse_provider(args: &Value) -> Result<Provider, String> {
    let s = args["provider"].as_str().ok_or("Missing 'provider' parameter")?;
    match s {
        "openrouter" => Ok(Provider::OpenRouter),
        "google" => Ok(Provider::Google),
        "ollama" => Ok(Provider::Ollama),
        _ => Err(format!("Unknown provider: {s}. Use 'openrouter', 'google', or 'ollama'")),
    }
}

fn parse_vision_profile(args: &Value) -> vision::VisionProfile {
    if let Some(profile) = args.get("profile").and_then(|v| serde_json::from_value(v.clone()).ok()) {
        return profile;
    }
    config::load_config()
        .ok()
        .and_then(|c| c.vision_profile)
        .unwrap_or_default()
}

struct ProviderContext {
    api_key: String,
    base_url: Option<String>,
}

async fn get_provider_context(provider: &Provider) -> Result<ProviderContext, String> {
    let provider = provider.clone();
    tokio::task::spawn_blocking(move || {
        let api_key = if provider.requires_api_key() {
            config::get_api_key(&provider).ok_or_else(|| {
                format!("No API key configured for {}", provider.display_name())
            })?
        } else {
            String::new()
        };
        let base_url = config::load_config().ok().and_then(|c| {
            c.providers.iter().find(|p| p.provider == provider).and_then(|p| p.base_url.clone())
        });
        Ok(ProviderContext { api_key, base_url })
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

async fn tool_call_model(args: &Value) -> Result<String, String> {
    let provider = parse_provider(args)?;
    let model = args["model"].as_str().ok_or("Missing 'model' parameter")?;
    let prompt = args["prompt"].as_str().ok_or("Missing 'prompt' parameter")?;
    let system_prompt = args["system_prompt"].as_str();
    let max_tokens = args["max_tokens"].as_u64().map(|n| n as u32);

    let ctx = get_provider_context(&provider).await?;

    let mut messages = Vec::new();
    if let Some(sys) = system_prompt {
        messages.push(ChatMessage { role: Role::System, content: MessageContent::Text(sys.to_string()) });
    }
    messages.push(ChatMessage { role: Role::User, content: MessageContent::Text(prompt.to_string()) });

    let response = client::call_model(&provider, &ctx.api_key, model, messages, max_tokens, ctx.base_url.as_deref()).await?;
    let text = response.choices.first().and_then(|c| c.message.content.as_ref()).cloned().unwrap_or_default();
    Ok(text)
}

async fn tool_call_vision(args: &Value) -> Result<String, String> {
    let provider = parse_provider(args)?;
    let model = args["model"].as_str().ok_or("Missing 'model' parameter")?;
    let prompt = args["prompt"].as_str().ok_or("Missing 'prompt' parameter")?;
    let file_paths = args["file_paths"].as_array().ok_or("Missing 'file_paths' parameter")?;
    let max_tokens = args["max_tokens"].as_u64().map(|n| n as u32);

    if file_paths.is_empty() {
        return Err("file_paths must not be empty".into());
    }

    let paths: Vec<String> = file_paths.iter().filter_map(|p| p.as_str().map(String::from)).collect();
    let profile = parse_vision_profile(args);
    let strategy = vision::resolve_strategy(&profile, model);

    let mut all_parts = Vec::new();
    for path in &paths {
        if vision::is_video_file(path) {
            if strategy == vision::VisionStrategy::NativeVideo {
                let p = path.clone();
                match tokio::task::spawn_blocking(move || vision::encode_video_native(&p))
                    .await
                    .map_err(|e| format!("Task join error: {e}"))?
                {
                    Ok(part) => all_parts.push(part),
                    Err(e) => {
                        eprintln!("[aitherflow-models] Native video failed, falling back to frames: {e}");
                        let frames = vision::extract_frames(path, &profile, None).await?;
                        for frame in frames {
                            all_parts.push(ContentPart::ImageUrl {
                                image_url: ImageUrlData { url: format!("data:image/jpeg;base64,{}", frame.base64) },
                            });
                        }
                    }
                }
            } else {
                let frames = vision::extract_frames(path, &profile, None).await?;
                for frame in frames {
                    all_parts.push(ContentPart::ImageUrl {
                        image_url: ImageUrlData { url: format!("data:image/jpeg;base64,{}", frame.base64) },
                    });
                }
            }
        } else {
            let p = path.clone();
            let part = tokio::task::spawn_blocking(move || vision::encode_image_file(&p))
                .await
                .map_err(|e| format!("Task join error: {e}"))??;
            all_parts.push(part);
        }
    }

    if all_parts.is_empty() {
        return Err("No frames or images could be extracted".into());
    }

    let ctx = get_provider_context(&provider).await?;
    all_parts.push(ContentPart::Text { text: prompt.to_string() });
    let messages = vec![ChatMessage { role: Role::User, content: MessageContent::Parts(all_parts) }];
    let response = client::call_model(&provider, &ctx.api_key, model, messages, max_tokens, ctx.base_url.as_deref()).await?;
    let text = response.choices.first().and_then(|c| c.message.content.as_ref()).cloned().unwrap_or_default();
    Ok(text)
}

async fn tool_analyze_directory(args: &Value) -> Result<String, String> {
    let provider = parse_provider(args)?;
    let model = args["model"].as_str().ok_or("Missing 'model' parameter")?;
    let prompt = args["prompt"].as_str().ok_or("Missing 'prompt' parameter")?;
    let directory = args["directory"].as_str().ok_or("Missing 'directory' parameter")?;
    let max_tokens = args["max_tokens"].as_u64().map(|n| n as u32);
    let profile = parse_vision_profile(args);

    let results = vision::analyze_directory(directory, &profile, &provider, model, prompt, max_tokens).await?;
    serde_json::to_string_pretty(&results).map_err(|e| format!("Serialize error: {e}"))
}

async fn tool_list_models(args: &Value) -> Result<String, String> {
    let provider = parse_provider(args)?;
    let ctx = get_provider_context(&provider).await?;
    let models = client::list_models(&provider, &ctx.api_key, ctx.base_url.as_deref()).await?;
    serde_json::to_string_pretty(&models).map_err(|e| format!("Serialize error: {e}"))
}
