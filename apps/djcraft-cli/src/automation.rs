//! `djcraft-cli commands`, `run` and `mcp`: the command registry without a window.

use craft_mcp::roots::Roots;
use djcraft_i18n::{en, enn, msg, trn};
use djcraft_session::{commands, registry, FileAccess, LibraryLocation, Session, SessionOptions};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A headless, offline session.
pub fn open_session(library: Option<&Path>, access: FileAccess) -> Result<Session, String> {
    let location = match library {
        Some(p) => LibraryLocation::File(p.to_path_buf()),
        None => LibraryLocation::Memory,
    };
    Session::open(SessionOptions::headless(location, access))
}

/// File access from `--automation-*-root` flags: unconfined when none is given.
pub fn access_from(read: &[PathBuf], write: &[PathBuf], required: bool) -> Result<FileAccess, String> {
    if required {
        return Roots::required(read, write).map(FileAccess::Confined).map_err(|e| {
            en!("{e}; `mcp` needs both --automation-read-root and --automation-write-root", e = e)
        });
    }
    if read.is_empty() && write.is_empty() {
        return Ok(FileAccess::Unconfined);
    }
    Roots::new(read, write).map(FileAccess::Confined).map_err(|e| e.to_string())
}

/// `djcraft-cli commands`.
pub fn list(json_out: bool) -> Result<(), String> {
    let session = open_session(None, FileAccess::Unconfined)?;
    let list = commands::list(&session);
    if json_out {
        println!("{}", serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?);
        return Ok(());
    }
    for c in &list {
        let params: Vec<String> = c["params"]
            .as_array()
            .map(|ps| {
                ps.iter()
                    .map(|p| {
                        let name = p["name"].as_str().unwrap_or("");
                        let ty = msg(p["type"].as_str().unwrap_or(""));
                        if p["required"] == true {
                            format!("{name}: {ty}")
                        } else {
                            format!("[{name}: {ty}]")
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let id = c["id"].as_str().unwrap_or("");
        println!("{:<34} {}", id, djcraft_i18n::label(id, c["label"].as_str().unwrap_or("")));
        if !params.is_empty() {
            println!("{:<34}   {}", "", params.join(", "));
        }
    }
    println!("{}", trn(list.len() as u64, "{n} command", "{n} commands"));
    Ok(())
}

/// What `djcraft-cli run` does.
pub struct RunOptions {
    pub cmds: Vec<String>,
    pub library: Option<PathBuf>,
    pub render: Option<PathBuf>,
    pub keep_going: bool,
    pub read_roots: Vec<PathBuf>,
    pub write_roots: Vec<PathBuf>,
}

/// `djcraft-cli run`: execute commands in order in an offline session, one JSON line each.
pub fn run(opts: RunOptions) -> Result<(), String> {
    let access = access_from(&opts.read_roots, &opts.write_roots, false)?;
    let mut session = open_session(opts.library.as_deref(), access)?;
    if let Some(path) = &opts.render {
        session.start_render(path)?;
    }
    let mut failed = 0usize;
    for text in &opts.cmds {
        let (id, params) = match registry::parse_invocation(text) {
            Ok(x) => x,
            Err(e) => {
                println!("{}", json!({"command": text, "ok": false, "error": e}));
                failed += 1;
                if opts.keep_going {
                    continue;
                }
                break;
            }
        };
        let out = commands::execute(&mut session, &id, &params);
        session.tick();
        match out {
            Ok(result) => println!("{}", json!({"command": id, "ok": true, "result": result})),
            Err(e) => {
                println!("{}", json!({"command": id, "ok": false, "error": e.to_string()}));
                failed += 1;
                if !opts.keep_going {
                    break;
                }
            }
        }
    }
    if let Some(summary) = session.finish_render()? {
        println!("{}", json!({"render": summary}));
    }
    session.shutdown();
    if failed == 0 {
        Ok(())
    } else {
        Err(enn!(failed, "{n} command failed", "{n} commands failed"))
    }
}

/// The MCP tools over a confined session.
pub struct McpTools {
    session: Session,
}

/// MCP tool name of a command id (`deck.play` → `deck_play`): tool names may not contain dots
/// for some clients.
fn tool_name(id: &str) -> String {
    id.replace('.', "_")
}

fn result(v: Result<Value, String>) -> Value {
    match v {
        Ok(v) => craft_mcp_server::text_result(v.to_string(), false),
        Err(e) => craft_mcp_server::text_result(e, true),
    }
}

impl McpTools {
    fn execute(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        let out = commands::execute(&mut self.session, id, params).map_err(|e| e.to_string());
        self.session.tick();
        out
    }

    fn batch(&mut self, args: &Value) -> Value {
        let Some(calls) = args.get("calls").and_then(Value::as_array) else {
            return craft_mcp_server::text_result("`calls` must be an array", true);
        };
        if calls.len() > 1000 {
            return craft_mcp_server::text_result("at most 1000 calls per batch", true);
        }
        let keep_going = args.get("keep_going").and_then(Value::as_bool).unwrap_or(false);
        let mut results = Vec::new();
        let mut any_failed = false;
        for call in calls {
            let id = call.get("command").and_then(Value::as_str).unwrap_or("");
            let params = call.get("params").cloned().unwrap_or(Value::Null);
            match self.execute(id, &params) {
                Ok(v) => results.push(json!({"command": id, "ok": true, "result": v})),
                Err(e) => {
                    any_failed = true;
                    results.push(json!({"command": id, "ok": false, "error": e}));
                    if !keep_going {
                        break;
                    }
                }
            }
        }
        craft_mcp_server::text_result(Value::Array(results).to_string(), any_failed)
    }
}

impl craft_mcp_server::Tools for McpTools {
    fn instructions(&self) -> String {
        format!(
            "DjCraft, a DJ application, running headless and offline: nothing plays in real time. \
             Load tracks (deck_load), play them (deck_play), mix (mixer_*, fx_*), then render time with \
             session_advance; render_start/render_stop write the master to a WAV file. Decks are 1–4 or \
             A–D. session_state shows everything. File access: {}.",
            self.session.access.describe()
        )
    }

    fn list(&mut self) -> Vec<Value> {
        use craft_mcp_server::{object, tool, Effect};
        let mut tools = vec![
            tool(
                "list_commands",
                "List commands",
                "Every command with its parameters and whether it can run now.",
                object(json!({}), &[]),
                Effect::ReadOnly,
            ),
            tool(
                "execute",
                "Execute command",
                "Run one command by id with JSON params.",
                object(
                    json!({"command": {"type": "string", "description": "command id, e.g. deck.play"}, "params": {"type": "object", "description": "the command's parameters"}}),
                    &["command"],
                ),
                Effect::Files,
            ),
            tool(
                "batch",
                "Execute commands",
                "Run up to 1000 commands in order; stops at the first failure unless keep_going.",
                object(
                    json!({"calls": {"type": "array", "description": "[{command, params}]"}, "keep_going": {"type": "boolean", "description": "run the rest after a failure"}}),
                    &["calls"],
                ),
                Effect::Files,
            ),
        ];
        for c in commands::all() {
            let effect = match c.effect {
                registry::Effect::Query => Effect::ReadOnly,
                registry::Effect::Changes => Effect::Edits,
                registry::Effect::Files => Effect::Files,
            };
            tools.push(tool(
                &tool_name(c.id),
                c.label,
                &format!("{} (command `{}`)", c.help, c.id),
                c.schema(),
                effect,
            ));
        }
        tools
    }

    fn call(&mut self, name: &str, args: &Value) -> Value {
        match name {
            "list_commands" => result(Ok(Value::Array(commands::list(&self.session)))),
            "execute" => {
                let id = args.get("command").and_then(Value::as_str).unwrap_or("").to_string();
                let params = args.get("params").cloned().unwrap_or(Value::Null);
                result(self.execute(&id, &params))
            }
            "batch" => self.batch(args),
            _ => match commands::all().find(|c| tool_name(c.id) == name) {
                Some(c) => result(self.execute(c.id, args)),
                None => craft_mcp_server::text_result(
                    format!("unknown tool `{}`", name.chars().take(64).collect::<String>()),
                    true,
                ),
            },
        }
    }
}

/// `djcraft-cli mcp`: serve MCP on stdin/stdout. Refuses to start without both kinds of root.
pub fn mcp(library: Option<PathBuf>, read_roots: &[PathBuf], write_roots: &[PathBuf]) -> Result<(), String> {
    let access = access_from(read_roots, write_roots, true)?;
    let session = open_session(library.as_deref(), access)?;
    let info = craft_mcp_server::Info {
        name: "djcraft",
        title: "DjCraft",
        version: djcraft_library::build_info::VERSION,
        max_line: 4 << 20,
    };
    let mut server = craft_mcp_server::Server::new(info, McpTools { session })
        .with_options(craft_mcp_server::Options { tool_errors_as_results: true, ..Default::default() });
    let stdin = std::io::stdin();
    let result = server.serve(stdin.lock(), std::io::stdout().lock()).map_err(|e| e.to_string());
    server.tools().session.shutdown();
    result
}
