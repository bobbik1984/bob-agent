//! Multi-harness directory, history and authorized native-session transport.
//! Execution and approval remain bound to the host grant and original session.
use std::{fs, io::{Read, Write}, path::Path, process::{Command, Stdio}, thread, time::{Duration, Instant}};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all="camelCase")]
struct HostGrant {
    #[serde(alias = "connection_id")]
    connection_id: String,
    #[serde(alias = "ssh_target")]
    ssh_target: String,
    #[serde(default, alias = "agy_data_dir")]
    agy_data_dir: String,
    #[serde(default, alias = "claude_data_dir")]
    claude_data_dir: Option<String>,
    #[serde(default, alias = "grok_data_dir")]
    grok_data_dir: Option<String>,
    #[serde(default, alias = "pi_data_dir")]
    pi_data_dir: Option<String>,
    #[serde(default, alias = "codex_data_dir")]
    codex_data_dir: Option<String>,
    #[serde(default, alias = "copilot_data_dir")]
    copilot_data_dir: Option<String>,
    #[serde(default, alias = "control_plane_dbs")]
    control_plane_dbs: Vec<String>,
    #[serde(default)]
    harnesses: Vec<String>,
    #[serde(default, alias = "claude_tools")]
    claude_tools: Vec<String>,
}

impl HostGrant {
    fn has_multi(&self) -> bool {
        self.claude_data_dir.is_some()
            || self.grok_data_dir.is_some()
            || self.pi_data_dir.is_some()
            || self.codex_data_dir.is_some()
            || self.copilot_data_dir.is_some()
            || !self.control_plane_dbs.is_empty()
    }
    fn is_local(&self) -> bool {
        matches!(
            self.ssh_target.as_str(),
            "local" | "self" | "localhost" | "127.0.0.1"
        )
    }
    fn effective_claude_tools(&self) -> Vec<String> {
        if !self.claude_tools.is_empty() {
            return self.claude_tools.clone();
        }
        if self.harnesses.iter().any(|h| h == "claude") {
            return vec![
                "Read".to_owned(),
                "Grep".to_owned(),
                "Glob".to_owned(),
                "Bash".to_owned(),
                "Edit".to_owned(),
                "Write".to_owned(),
                "AskUserQuestion".to_owned(),
                "WebFetch".to_owned(),
                "WebSearch".to_owned(),
            ];
        }
        Vec::new()
    }
}

pub fn discover_local_grant(connection_id: &str) -> Option<Value> {
    let home = std::env::var_os("BOB_LOCAL_HOME")
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)?;
    if !home.is_dir() {
        return None;
    }
    let agy_cli = home.join(".gemini").join("antigravity-cli");
    let agy_gui = home.join(".gemini").join("antigravity");
    let agy_dir = if agy_cli.is_dir() {
        agy_cli.to_string_lossy().replace('\\', "/")
    } else if agy_gui.is_dir() {
        agy_gui.to_string_lossy().replace('\\', "/")
    } else {
        String::new()
    };
    let claude_dir = home.join(".claude");
    let claude_opt = claude_dir
        .is_dir()
        .then(|| claude_dir.to_string_lossy().replace('\\', "/"));
    let grok_dir = home.join(".grok");
    let grok_opt = grok_dir
        .is_dir()
        .then(|| grok_dir.to_string_lossy().replace('\\', "/"));
    let pi_dir = home.join(".pi").join("agent").join("sessions");
    let pi_opt = pi_dir
        .is_dir()
        .then(|| pi_dir.to_string_lossy().replace('\\', "/"));
    let codex_dir = home.join(".codex");
    let codex_opt = codex_dir
        .is_dir()
        .then(|| codex_dir.to_string_lossy().replace('\\', "/"));
    let copilot_dir = home.join(".copilot");
    let copilot_opt = copilot_dir
        .is_dir()
        .then(|| copilot_dir.to_string_lossy().replace('\\', "/"));

    let mut cp_dbs = Vec::new();
    let bob_state = home.join(".bob").join("state");
    if let Ok(entries) = fs::read_dir(&bob_state) {
        for e in entries.flatten() {
            let db = e.path().join("nexus_control_plane.sqlite");
            if db.is_file() {
                cp_dbs.push(db.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let opt_db = std::path::Path::new("/opt/bob-online/data/nexus_control_plane.sqlite");
    if opt_db.is_file() {
        cp_dbs.push(opt_db.to_string_lossy().into_owned());
    }

    let mut harnesses = Vec::new();
    if !cp_dbs.is_empty() {
        harnesses.push("dsh".to_owned());
    }
    if claude_opt.is_some() || crate::tool_inventory::executable("claude").is_some() {
        harnesses.push("claude".to_owned());
    }
    if grok_opt.is_some() || crate::tool_inventory::executable("grok").is_some() {
        harnesses.push("grok".to_owned());
    }
    if pi_opt.is_some() || crate::tool_inventory::executable("pi").is_some() {
        harnesses.push("pi".to_owned());
    }
    if codex_opt.is_some() || crate::tool_inventory::executable("codex").is_some() {
        harnesses.push("codex".to_owned());
    }
    if !agy_dir.is_empty() || crate::tool_inventory::executable("agy").is_some() {
        harnesses.push("agy".to_owned());
    }
    if copilot_opt.is_some() || crate::tool_inventory::executable("copilot").is_some() {
        harnesses.push("copilot".to_owned());
    }
    for extra in ["kimi", "qoder", "zcode", "workbuddy", "goose", "doubao"] {
        let dir_exists = crate::harness_registry::find_builtin(extra)
            .is_some_and(|s| !s.data_dir_rel.is_empty() && home.join(s.data_dir_rel).is_dir());
        if dir_exists || crate::tool_inventory::executable(extra).is_some() {
            harnesses.push(extra.to_owned());
        }
    }
    if harnesses.is_empty() {
        return None;
    }
    let claude_tools: Vec<String> = if claude_opt.is_some() || crate::tool_inventory::executable("claude").is_some() {
        vec![
            "Read".to_owned(),
            "Grep".to_owned(),
            "Glob".to_owned(),
            "Bash".to_owned(),
            "Edit".to_owned(),
            "Write".to_owned(),
            "AskUserQuestion".to_owned(),
            "WebFetch".to_owned(),
            "WebSearch".to_owned(),
        ]
    } else {
        Vec::new()
    };
    Some(json!({
        "connectionId": connection_id,
        "sshTarget": "local",
        "agyDataDir": if agy_dir.is_empty() {home.join(".gemini/antigravity-cli").to_string_lossy().into_owned()} else {agy_dir},
        "claudeDataDir": claude_opt.unwrap_or_else(||claude_dir.to_string_lossy().into_owned()),
        "grokDataDir": grok_opt.unwrap_or_else(||grok_dir.to_string_lossy().into_owned()),
        "piDataDir": pi_opt.unwrap_or_else(||pi_dir.to_string_lossy().into_owned()),
        "codexDataDir": codex_opt.unwrap_or_else(||codex_dir.to_string_lossy().into_owned()),
        "copilotDataDir": copilot_opt.unwrap_or_else(||copilot_dir.to_string_lossy().into_owned()),
        "controlPlaneDbs": cp_dbs,
        "harnesses": harnesses,
        "claudeTools": claude_tools,
    }))
}

pub fn ensure_local_grant_registered(data: &Path, connection_id: &str) -> Option<Value> {
    if std::env::var("BOB_AUTO_DISCOVER_LOCAL").ok().as_deref() == Some("0") {
        return None;
    }
    let grant = discover_local_grant(connection_id)?;
    let p = data.join("device_harnesses.json");
    let mut list: Vec<Value> = fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if let Some(idx) = list
        .iter()
        .position(|x| x.get("connectionId").and_then(Value::as_str) == Some(connection_id))
    {
        if list[idx].get("sshTarget").and_then(Value::as_str) == Some("local") {
            list[idx] = grant.clone();
            let _ = fs::write(&p, serde_json::to_vec_pretty(&list).unwrap_or_default());
        }
        return Some(list[idx].clone());
    }
    list.push(grant.clone());
    let _ = fs::write(&p, serde_json::to_vec_pretty(&list).unwrap_or_default());
    Some(grant)
}

fn grants(data: &Path) -> Result<Vec<HostGrant>, &'static str> {
    let p=data.join("device_harnesses.json");
    if !p.exists() { return Ok(vec![]) }
    if fs::metadata(&p).map_err(|_|"AGY_CONFIG_UNAVAILABLE")?.len()>65536 { return Err("AGY_CONFIG_INVALID") }
    let raw = fs::read(&p).map_err(|_|"AGY_CONFIG_UNAVAILABLE")?;
    let raw_list: Vec<Value> = serde_json::from_slice(&raw).map_err(|_| "AGY_CONFIG_INVALID")?;
    let mut list = Vec::with_capacity(raw_list.len());
    for item in raw_list {
        let connection_id = item.get("connectionId").or_else(|| item.get("connection_id")).and_then(Value::as_str).unwrap_or_default().to_owned();
        let ssh_target = item.get("sshTarget").or_else(|| item.get("ssh_target")).and_then(Value::as_str).unwrap_or_default().to_owned();
        let agy_data_dir = item.get("agyDataDir").or_else(|| item.get("agy_data_dir")).and_then(Value::as_str).unwrap_or_default().to_owned();
        let claude_data_dir = item.get("claudeDataDir").or_else(|| item.get("claude_data_dir")).and_then(Value::as_str).map(str::to_owned);
        let grok_data_dir = item.get("grokDataDir").or_else(|| item.get("grok_data_dir")).and_then(Value::as_str).map(str::to_owned);
        let pi_data_dir = item.get("piDataDir").or_else(|| item.get("pi_data_dir")).and_then(Value::as_str).map(str::to_owned);
        let codex_data_dir = item.get("codexDataDir").or_else(|| item.get("codex_data_dir")).and_then(Value::as_str).map(str::to_owned);
        let copilot_data_dir = item.get("copilotDataDir").or_else(|| item.get("copilot_data_dir")).and_then(Value::as_str).map(str::to_owned);
        let control_plane_dbs = item.get("controlPlaneDbs").or_else(|| item.get("control_plane_dbs")).and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
        let harnesses = item.get("harnesses").or_else(|| item.get("enabledHarnesses")).or_else(|| item.get("enabled_harnesses")).and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
        let claude_tools = item.get("claudeTools").or_else(|| item.get("claude_tools")).and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
        list.push(HostGrant {
            connection_id,
            ssh_target,
            agy_data_dir,
            claude_data_dir,
            grok_data_dir,
            pi_data_dir,
            codex_data_dir,
            copilot_data_dir,
            control_plane_dbs,
            harnesses,
            claude_tools,
        });
    }
    Ok(list)
}

pub fn owns_session(id: &str) -> bool { id.starts_with("agy:") }

pub fn owns_readable_session(id: &str) -> bool {
    id.starts_with("claude:") || crate::harness_registry::owns_native_session_prefix(id)
}

pub fn list(data: &Path, connection: &str) -> Result<Vec<Value>, &'static str> {
    use sha2::{Sha256,Digest};
    let config=data.join("device_harnesses.json");
    if !config.exists() { return Ok(vec![]) }
    let raw=fs::read(&config).map_err(|_|"AGY_CONFIG_UNAVAILABLE")?;
    if raw.len()>65536 { return Err("AGY_CONFIG_INVALID") }
    let mut hash=Sha256::new();hash.update(connection.as_bytes());hash.update(&raw);
    let path=data.join(format!("agy-directory-{:x}.json",hash.finalize()));
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let cached=fs::metadata(&path).ok().filter(|m|m.len()<=2*1024*1024).and_then(|_|fs::read(&path).ok()).and_then(|b|serde_json::from_slice::<Value>(&b).ok());
    let age=cached.as_ref().and_then(|v|v["at"].as_u64()).map(|t|now.saturating_sub(t));
    if age.is_some_and(|a|a<60) {
        if let Some(rows)=cached.as_ref().and_then(|v|v["rows"].as_array()) {return Ok(rows.clone())}
    }
    if age.is_some_and(|a|a<7*24*3600) {
        if let Some(rows)=cached.as_ref().and_then(|v|v["rows"].as_array()) {
            let stale_rows: Vec<Value> = rows.iter().cloned().map(|mut v|{if age.unwrap_or(0)>300 {v["directoryStale"]=json!(true);}v}).collect();
            let data_buf = data.to_path_buf();
            let conn_str = connection.to_owned();
            let path_buf = path.clone();
            let rows_clone = rows.clone();
            let _ = fs::write(&path, serde_json::to_vec(&json!({"at":now,"rows":rows_clone})).unwrap_or_default());
            thread::spawn(move || {
                if let Ok(fresh) = fetch_list(&data_buf, &conn_str) {
                    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                    let _ = fs::write(path_buf, serde_json::to_vec(&json!({"at":stamp,"rows":fresh})).unwrap_or_default());
                }
            });
            return Ok(stale_rows);
        }
    }
    match fetch_list(data,connection) {
        Ok(rows)=>{let _=fs::write(path,serde_json::to_vec(&json!({"at":now,"rows":rows})).unwrap_or_default());Ok(rows)},
        Err(e)=>Err(e)
    }
}

fn compact_python(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        for _ in 0..(spaces / 4) {
            out.push(' ');
        }
        out.push_str(line.trim_start_matches(' '));
        out.push('\n');
    }
    out
}

pub fn run_local_probe(arg_str: &str, timeout_secs: u64) -> Result<Vec<u8>, &'static str> {
    let source = compact_python(include_str!("agy_index_probe.py"));
    run_local_python(arg_str, timeout_secs, &source)
}

const MAX_PROBE_STDOUT_BYTES: usize = 24 * 1024 * 1024;

fn run_local_python(arg_str: &str, timeout_secs: u64, source: &str) -> Result<Vec<u8>, &'static str> {
    // Pass arg_str on stdin (line 1 = base64(arg_str), remainder = Python source) instead of
    // embedding it in `-c` argv, which overflows Windows CreateProcessW's 32,767-char limit
    // whenever a prompt carries inline base64 attachments (> ~18 KB) or long text.
    const BOOTSTRAP: &str = "import sys,base64;a=sys.stdin.readline().strip();s=sys.stdin.read();sys.argv=['probe',base64.b64decode(a).decode('utf-8')];exec(s,{'__name__':'__main__','__BOB_PROBE_SRC__':s})";
    let encoded = STANDARD.encode(arg_str.as_bytes());
    let mut stdin_payload = Vec::with_capacity(encoded.len() + 1 + source.len());
    stdin_payload.extend_from_slice(encoded.as_bytes());
    stdin_payload.push(b'\n');
    stdin_payload.extend_from_slice(source.as_bytes());
    let (primary_py, fallback_py) = if cfg!(windows) {
        ("python", "python3")
    } else {
        ("python3", "python")
    };
    let mut child = Command::new(primary_py)
        .args(["-c", BOOTSTRAP])
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .or_else(|_| {
            Command::new(fallback_py)
                .args(["-c", BOOTSTRAP])
                .env("PYTHONUTF8", "1")
                .env("PYTHONIOENCODING", "utf-8")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        })
        .map_err(|_| "AGY_HOST_UNAVAILABLE")?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&stdin_payload);
    }
    let stdout = child.stdout.take().ok_or("AGY_HOST_UNAVAILABLE")?;
    let reader = thread::spawn(move || {
        let mut b = Vec::new();
        stdout.take((MAX_PROBE_STDOUT_BYTES + 1) as u64).read_to_end(&mut b).map(|_| b)
    });
    let started = Instant::now();
    let success = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if started.elapsed() < Duration::from_secs(timeout_secs) => {
                thread::sleep(Duration::from_millis(40))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("AGY_HOST_TIMEOUT");
            }
        }
    };
    let b = reader
        .join()
        .map_err(|_| "AGY_INDEX_UNAVAILABLE")?
        .map_err(|_| "AGY_INDEX_UNAVAILABLE")?;
    if !success || b.len() > MAX_PROBE_STDOUT_BYTES {
        return Err("AGY_INDEX_UNAVAILABLE");
    }
    Ok(b)
}


/// Render bytes already authorized and read by a transport. No path or host comes
/// from the request; the same bounded renderer is used for native and DSH files.
pub(crate) fn render_document_bytes(bytes: &[u8], extension: &str) -> Result<Value, &'static str> {
    if !["pdf","docx","xlsx","pptx","doc","xls","ppt","odt","ods","odp"].contains(&extension) {
        return Err("DSH_FILE_TYPE_UNSUPPORTED");
    }
    if bytes.len() >= 2*1024*1024 { return Err("DSH_FILE_TOO_LARGE"); }
    // Carry document bytes over stdin, never in argv (size limit and visibility).
    let source = format!("{}\ntry:\n print(json.dumps(_document_preview(base64.b64decode('{}'), '{}', {})))\nexcept (ValueError,OSError) as exc:\n print(json.dumps({{'error':str(exc) if isinstance(exc,ValueError) else 'DSH_DOCUMENT_RENDER_FAILED'}}))\n",
        include_str!("agy_index_probe.py").replace("if __name__ == '__main__':", "if False:"),
        STANDARD.encode(bytes), extension, 2*1024*1024-bytes.len());
    let raw=run_local_python("{}",100,&source).map_err(|e|match e {
        "AGY_HOST_UNAVAILABLE"=>"DSH_DOCUMENT_RENDERER_UNAVAILABLE",
        "AGY_HOST_TIMEOUT"=>"DSH_DOCUMENT_RENDER_TIMEOUT",
        _=>"DSH_DOCUMENT_RENDER_FAILED",
    })?;
    let result:Value=serde_json::from_slice(&raw).map_err(|_|"DSH_DOCUMENT_RENDER_FAILED")?;
    if let Some(code)=result["error"].as_str() {
        return Err(match code {
            "DSH_DOCUMENT_RENDERER_UNAVAILABLE"=>"DSH_DOCUMENT_RENDERER_UNAVAILABLE",
            "DSH_DOCUMENT_SANDBOX_UNAVAILABLE"=>"DSH_DOCUMENT_SANDBOX_UNAVAILABLE",
            "DSH_DOCUMENT_RENDER_TIMEOUT"=>"DSH_DOCUMENT_RENDER_TIMEOUT",
            "DSH_DOCUMENT_PAGE_LIMIT"=>"DSH_DOCUMENT_PAGE_LIMIT",
            "DSH_FILE_TOO_LARGE"=>"DSH_FILE_TOO_LARGE",
            _=>"DSH_DOCUMENT_RENDER_FAILED",
        });
    }
    if !result["pages"].is_array() || result["page_count"].as_u64().is_none() {
        return Err("DSH_DOCUMENT_RENDER_FAILED");
    }
    Ok(result)
}

fn run_ssh_python(ssh_target: &str, arg_str: &str, timeout_secs: u64) -> Result<Vec<u8>, &'static str> {
    let source = compact_python(include_str!("agy_index_probe.py"));
    run_host_python(ssh_target, arg_str, timeout_secs, &source)
}

fn run_host_python(ssh_target: &str, arg_str: &str, timeout_secs: u64, source: &str) -> Result<Vec<u8>, &'static str> {
    if matches!(ssh_target, "local" | "self" | "localhost" | "127.0.0.1") {
        return run_local_python(arg_str, timeout_secs, source);
    }
    if ssh_target.is_empty() || ssh_target.starts_with('-') || !ssh_target.bytes().all(|c|c.is_ascii_alphanumeric()||b"-_.@".contains(&c)) {
        return Err("AGY_CONFIG_INVALID");
    }
    let encoded=STANDARD.encode(arg_str.as_bytes());
    let mut stdin_payload=Vec::with_capacity(encoded.len()+1+source.len());
    stdin_payload.extend_from_slice(encoded.as_bytes());
    stdin_payload.push(b'\n');
    stdin_payload.extend_from_slice(source.as_bytes());
    let remote_cmd="python3 -c \"import sys,base64;a=sys.stdin.readline().strip();s=sys.stdin.read();sys.argv=['probe',base64.b64decode(a).decode('utf-8')];exec(s,{'__name__':'__main__','__BOB_PROBE_SRC__':s})\"";
    let mut command=Command::new("ssh");
    command.args(["-o","BatchMode=yes","-o","ConnectTimeout=15","-o","ServerAliveInterval=5","-o","ServerAliveCountMax=2","--",ssh_target,remote_cmd])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child=command.spawn().map_err(|_|"AGY_HOST_UNAVAILABLE")?;
    if let Some(mut stdin)=child.stdin.take() {
        let _=stdin.write_all(&stdin_payload);
    }
    let stdout=child.stdout.take().ok_or("AGY_HOST_UNAVAILABLE")?;
    let reader=thread::spawn(move || { let mut b=Vec::new();stdout.take((MAX_PROBE_STDOUT_BYTES+1) as u64).read_to_end(&mut b).map(|_|b) });
    let started=Instant::now();
    let success=loop {
        match child.try_wait() {
            Ok(Some(s))=>break s.success(),
            Ok(None) if started.elapsed()<Duration::from_secs(timeout_secs)=>thread::sleep(Duration::from_millis(40)),
            _=>{let _=child.kill();let _=child.wait();return Err("AGY_HOST_TIMEOUT")}
        }
    };
    let b=reader.join().map_err(|_|"AGY_INDEX_UNAVAILABLE")?.map_err(|_|"AGY_INDEX_UNAVAILABLE")?;
    if !success || b.len()>MAX_PROBE_STDOUT_BYTES { return Err("AGY_INDEX_UNAVAILABLE") }
    Ok(b)
}

/// Probe only tools explicitly granted to this connection, on that host.
/// Inputs never supply executable paths, shell text, credentials, or a new host.
pub fn probe_native_harness(data: &Path, connection: &str, tool: &str, discovery_only: bool) -> Result<Value, &'static str> {
    crate::tool_policy::require(data,connection,tool)?;
    if !crate::harness_registry::is_probeable_native_tool(tool) {
        return Err("HARNESS_TOOL_UNSUPPORTED");
    }
    let all = grants(data)?;
    let g = all.iter().find(|g| g.connection_id == connection).ok_or("HARNESS_HOST_GRANT_REQUIRED")?;
    if !g.harnesses.iter().any(|t| t == tool) {
        return Err("HARNESS_TOOL_NOT_GRANTED");
    }
    let args = serde_json::to_string(&json!({"tool": tool, "discovery_only": discovery_only}))
        .map_err(|_| "HARNESS_PROBE_INVALID")?;
    let bytes = run_host_python(&g.ssh_target, &args, 55, include_str!("harness_probe.py"))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "HARNESS_PROBE_INVALID")?;
    if value["schema_version"] != 1 || value["tool"] != tool || !value["installed"].is_boolean() {
        return Err("HARNESS_PROBE_INVALID");
    }
    Ok(value)
}

fn fetch_list(data: &Path, connection: &str) -> Result<Vec<Value>, &'static str> {
    let all=grants(data)?;
    let Some(g)=all.iter().find(|g|g.connection_id==connection) else { return Ok(vec![]) };
    if !g.is_local() && !g.agy_data_dir.is_empty() && !g.agy_data_dir.starts_with('/') { return Err("AGY_CONFIG_INVALID") }
    let arg_str = if g.has_multi() {
        serde_json::to_string(&json!({
            "mode": "list",
            "agyDataDir": g.agy_data_dir,
            "claudeDataDir": g.claude_data_dir,
            "piDataDir": g.pi_data_dir,
            "codexDataDir": g.codex_data_dir,
            "copilotDataDir": g.copilot_data_dir,
            "controlPlaneDbs": g.control_plane_dbs,
            "harnesses": g.harnesses,
        })).map_err(|_|"AGY_CONFIG_INVALID")?
    } else {
        if g.agy_data_dir.is_empty() { return Ok(vec![]) }
        g.agy_data_dir.clone()
    };
    let b = run_ssh_python(&g.ssh_target, &arg_str, 35)?;
    let v:Value=serde_json::from_slice(&b).map_err(|_|"AGY_INDEX_INVALID")?;
    let rows=v["sessions"].as_array().ok_or("AGY_INDEX_INVALID")?;
    rows.iter().map(|s|normalize(connection,s)).collect()
}

pub fn read_page(data: &Path, connection: &str, session_id: &str, after: Option<i64>) -> Result<Value, &'static str> {
    use sha2::{Sha256,Digest};
    if !owns_readable_session(session_id) {
        return Err("DSH_SESSION_NOT_FOUND");
    }
    let all=grants(data)?;
    let Some(g)=all.iter().find(|g|g.connection_id==connection) else { return Err("DSH_CONNECTION_REQUIRED") };
    let mut hash=Sha256::new();
    hash.update(connection.as_bytes());
    hash.update(b":");
    hash.update(session_id.as_bytes());
    let cache_path=data.join(format!("remote-page-{:x}.json",hash.finalize()));
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    if let Some(cached)=fs::read(&cache_path).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok()) {
        let age=cached["at"].as_u64().map(|t|now.saturating_sub(t)).unwrap_or(9999);
        let has_running=cached["page"]["request_results"].as_array().is_some_and(|arr|arr.iter().any(|r|r["status"].as_str()==Some("running")))
            || cached["page"]["terminal_holder"]["busy"].as_bool() == Some(true)
            || cached["page"]["bob_holder"]["held"].as_bool() == Some(true);
        let ttl=if has_running || after.is_some() { 2 } else { 15 };
        if age<ttl {
            if let Some(mut page)=cached.get("page").cloned() {
                // Native history is a mutable bounded snapshot, not an append-only log.
                // A stable message count does not prove unchanged text (or window contents).
                page["not_modified"]=json!(false);
                page["history_snapshot"]=json!(true);
                return Ok(page);
            }
        }
    }
    let arg_str=serde_json::to_string(&json!({
        "mode": "page",
        "sessionId": session_id,
        "agyDataDir": g.agy_data_dir,
        "claudeDataDir": g.claude_data_dir,
        "grokDataDir": g.grok_data_dir,
        "piDataDir": g.pi_data_dir,
        "codexDataDir": g.codex_data_dir,
        "copilotDataDir": g.copilot_data_dir,
        "controlPlaneDbs": g.control_plane_dbs,
    })).map_err(|_|"AGY_CONFIG_INVALID")?;
    let b=run_ssh_python(&g.ssh_target, &arg_str, 35)?;
    let raw:Value=serde_json::from_slice(&b).map_err(|_|"DSH_HISTORY_UNAVAILABLE")?;
    let msgs=raw["messages"].as_array().cloned().unwrap_or_default();
    let req_results=raw["request_results"].as_array().cloned().unwrap_or_default();
    let terminal_holder=raw.get("terminal_holder").cloned().unwrap_or(Value::Null);
    let bob_holder=raw.get("bob_holder").cloned().unwrap_or(Value::Null);
    let cursor=msgs.len() as i64;
    let harness=raw["harness"].as_str().unwrap_or("dsh");
    let workspace=raw["workspace"].as_str().unwrap_or("");
    let active_model=raw.get("active_model").and_then(Value::as_str);
    let active_reasoning_effort=raw.get("active_reasoning_effort").and_then(Value::as_str);
    let file_size_bytes=raw.get("file_size_bytes").and_then(Value::as_u64).unwrap_or(0);
    let history_windowed=raw.get("history_windowed").and_then(Value::as_bool).unwrap_or(false);
    let compaction_count=raw.get("compaction_count").and_then(Value::as_u64).unwrap_or(0);
    let bloat_warning=raw.get("bloat_warning").and_then(Value::as_bool).unwrap_or(false);
    let page=json!({
        "address": { "connection_id": connection, "session_id": session_id },
        "harness": harness,
        "workspace": workspace,
        "active_model": active_model,
        "active_reasoning_effort": active_reasoning_effort,
        "file_size_bytes": file_size_bytes,
        "history_windowed": history_windowed,
        "compaction_count": compaction_count,
        "bloat_warning": bloat_warning,
        "cursor": cursor,
        "before": if msgs.is_empty() { 0 } else { 1 },
        "has_more": false,
        "not_modified": false,
        "history_snapshot": true,
        "replacements": [],
        "messages": msgs,
        "request_results": req_results,
        "terminal_holder": terminal_holder,
        "bob_holder": bob_holder,
        "cli_interrupted": raw["cli_interrupted"].as_bool().unwrap_or(false),
    });
    let _=fs::write(&cache_path, serde_json::to_vec(&json!({"at":now,"page":page})).unwrap_or_default());
    Ok(page)
}

pub fn setup_native_session(data: &Path, connection: &str, args: &Value) -> Result<Value, &'static str> {
    let tool = args["harness"].as_str()
        .filter(|h| crate::harness_registry::supports_native_setup(h))
        .ok_or("HARNESS_SETUP_UNSUPPORTED")?;
    let workspace = args["workspace"].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .ok_or("HARNESS_WORKSPACE_MISSING")?;
    let request = args["requestId"].as_str()
        .filter(|s| s.strip_prefix("setup-").is_some_and(|id| id.len() == 36
            && id.bytes().enumerate().all(|(i,b)| if matches!(i,8|13|18|23) { b==b'-' } else { b.is_ascii_hexdigit() && !b.is_ascii_uppercase() })))
        .ok_or("HARNESS_REQUEST_CONFLICT")?;
    let action = args["action"].as_str().filter(|a| matches!(*a,"start" | "check"))
        .ok_or("HARNESS_SETUP_INVALID")?;
    let all = grants(data)?;
    let grant = all.iter().find(|g| g.connection_id == connection).ok_or("DSH_CONNECTION_REQUIRED")?;
    require_native_harness_grant(grant, &format!("{tool}:setup"))?;
    let approval_mode_override = args
        .get("approvalMode")
        .or_else(|| args.get("approval_mode"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model_override = normalize_optional_override(
        args.get("model").or_else(|| args.get("modelOverride")).and_then(Value::as_str),
        128,
    );
    let reasoning_effort = normalize_optional_override(
        args.get("reasoningEffort").or_else(|| args.get("reasoning_effort")).and_then(Value::as_str),
        32,
    );
    let claude_tools = effective_claude_tools_for_mode(grant, tool == "claude", approval_mode_override);
    let prefix_session_id = if tool == "claude" {
        "claude-jsonl:setup".to_string()
    } else {
        format!("{tool}:setup")
    };
    let approval_mode = resolve_approval_mode(&prefix_session_id, approval_mode_override, &claude_tools);
    let text = if action == "start" {
        crate::tool_policy::require(data,connection,tool)?;
        let text = args["text"].as_str().filter(|s| !s.trim().is_empty() && s.len() <= 32000)
            .ok_or("HARNESS_SETUP_INVALID")?;
        // Directory authorization is independent of prior conversations.
        if !grant.is_local() {return Err("HARNESS_LOCAL_NODE_REQUIRED");}
        crate::host_tools::WorkspaceGrantStore::open(data)?.resolve_authorized_path(workspace,true)?;
        if crate::tool_inventory::executable(tool).is_none(){return Err("HARNESS_EXECUTABLE_MISSING");}
        Some(text)
    } else { None };
    let payload = json!({"mode":"setup","policyPath":data.join("tool_policy.json"),"action":action,"harness":tool,"workspace":workspace,
        "requestId":request,"text":text,"approvalMode":approval_mode,"claudeTools":claude_tools,
        "model":model_override,"reasoningEffort":reasoning_effort,
        "agyDataDir":grant.agy_data_dir,"claudeDataDir":grant.claude_data_dir,"grokDataDir":grant.grok_data_dir,
        "piDataDir":grant.pi_data_dir,"codexDataDir":grant.codex_data_dir});
    let bytes = run_ssh_python(&grant.ssh_target, &payload.to_string(), 25)?;
    let mut result: Value = serde_json::from_slice(&bytes).map_err(|_| "HARNESS_SETUP_UNCONFIRMED")?;
    if result["request_id"] != request && result.get("error").is_none() {
        return Err("HARNESS_SETUP_UNCONFIRMED");
    }
    let handoff_ready = result["status"] == "ready"
        || result.get("stream_ready").and_then(Value::as_bool) == Some(true);
    if let Some(id) = result.get("session_id").and_then(Value::as_str).filter(|_| handoff_ready) {
        result["address"] = json!({"connection_id":connection,"session_id":id});
        use sha2::{Digest, Sha256};
        if let Ok(config) = fs::read(data.join("device_harnesses.json")) {
            let mut key = Sha256::new();
            key.update(connection.as_bytes());
            key.update(config);
            let _ = fs::remove_file(data.join(format!("agy-directory-{:x}.json",key.finalize())));
        }
    }
    Ok(result)
}

pub fn prompt_session(data: &Path, connection: &str, session_id: &str, text: &str, request_id: &str) -> Result<Value, &'static str> {
    prompt_session_with_options(data, connection, session_id, text, request_id, false, None)
}

pub fn find_cached_workspace(data: &Path, connection: &str, session_id: &str) -> Option<String> {
    use sha2::{Sha256, Digest};
    let mut hash = Sha256::new();
    hash.update(connection.as_bytes());
    hash.update(b":");
    hash.update(session_id.as_bytes());
    let page_cache = data.join(format!("remote-page-{:x}.json", hash.finalize()));
    if let Ok(b) = fs::read(&page_cache) {
        if let Ok(v) = serde_json::from_slice::<Value>(&b) {
            if let Some(ws) = v.pointer("/page/workspace").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                return Some(ws.to_owned());
            }
        }
    }
    let p = data.join("device_harnesses.json");
    if let Ok(raw) = fs::read(&p) {
        let mut d_hash = Sha256::new();
        d_hash.update(connection.as_bytes());
        d_hash.update(&raw);
        let dir_cache = data.join(format!("agy-directory-{:x}.json", d_hash.finalize()));
        if let Ok(b) = fs::read(&dir_cache) {
            if let Ok(v) = serde_json::from_slice::<Value>(&b) {
                if let Some(rows) = v.get("rows").and_then(Value::as_array) {
                    for r in rows {
                        if r.get("id").and_then(Value::as_str) == Some(session_id) {
                            if let Some(ws) = r.get("workspace").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                                return Some(ws.to_owned());
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn prompt_session_with_options(
    data: &Path,
    connection: &str,
    session_id: &str,
    text: &str,
    request_id: &str,
    takeover: bool,
    approval_mode_override: Option<&str>,
) -> Result<Value, &'static str> {
    prompt_session_with_details(data, connection, session_id, text, request_id, takeover, approval_mode_override, None)
}

pub fn prompt_session_with_details(
    data: &Path,
    connection: &str,
    session_id: &str,
    text: &str,
    request_id: &str,
    takeover: bool,
    approval_mode_override: Option<&str>,
    attachments: Option<&Value>,
) -> Result<Value, &'static str> {
    prompt_session_with_model_options(
        data,
        connection,
        session_id,
        text,
        request_id,
        takeover,
        approval_mode_override,
        attachments,
        None,
        None,
    )
}

pub fn prompt_session_with_model_options(
    data: &Path,
    connection: &str,
    session_id: &str,
    text: &str,
    request_id: &str,
    takeover: bool,
    approval_mode_override: Option<&str>,
    attachments: Option<&Value>,
    model_override: Option<&str>,
    reasoning_effort: Option<&str>,
) -> Result<Value, &'static str> {
    use sha2::{Sha256,Digest};
    crate::tool_policy::require(data,connection,crate::tool_policy::session_tool(session_id))?;
    if !owns_readable_session(session_id) {
        return Err("DSH_SESSION_NOT_FOUND");
    }
    let all=grants(data)?;
    let Some(g)=all.iter().find(|g|g.connection_id==connection) else { return Err("DSH_CONNECTION_REQUIRED") };
    require_native_harness_grant(g, session_id)?;
    let claude_tools = effective_claude_tools_for_mode(g, session_id.starts_with("claude-jsonl:"), approval_mode_override);
    let approval_mode = resolve_approval_mode(session_id, approval_mode_override, &claude_tools);
    let arg_str=serde_json::to_string(&json!({
        "mode": "prompt",
        "policyPath": if g.is_local(){Some(data.join("tool_policy.json"))}else{None},
        "approvalMode": approval_mode,
        "claudeTools": claude_tools,
        "takeover": takeover,
        "sessionId": session_id,
        "text": text,
        "requestId": request_id,
        "attachments": attachments,
        "model": normalize_optional_override(model_override, 128),
        "reasoningEffort": normalize_optional_override(reasoning_effort, 32),
        "agyDataDir": g.agy_data_dir,
        "claudeDataDir": g.claude_data_dir,
        "grokDataDir": g.grok_data_dir,
        "piDataDir": g.pi_data_dir,
        "codexDataDir": g.codex_data_dir,
        "copilotDataDir": g.copilot_data_dir,
        "controlPlaneDbs": g.control_plane_dbs,
    })).map_err(|_|"AGY_CONFIG_INVALID")?;
    let b=run_ssh_python(&g.ssh_target, &arg_str, 35)?;
    let res:Value=serde_json::from_slice(&b).map_err(|_|"DSH_RECEIPT_UNKNOWN")?;
    if res.get("error").is_some() {
        return Err("DSH_RECEIPT_UNKNOWN");
    }
    let mut hash=Sha256::new();
    hash.update(connection.as_bytes());
    hash.update(b":");
    hash.update(session_id.as_bytes());
    let cache_path=data.join(format!("remote-page-{:x}.json",hash.finalize()));
    let _=fs::remove_file(cache_path);
    Ok(res)
}

fn normalize_optional_override<'a>(raw: Option<&'a str>, max_len: usize) -> Option<&'a str> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= max_len && !s.chars().any(char::is_control))
}

fn effective_claude_tools_for_mode(
    grant: &HostGrant,
    is_claude: bool,
    approval_mode_override: Option<&str>,
) -> Vec<String> {
    if !is_claude || approval_mode_override == Some("deny") {
        Vec::new()
    } else if approval_mode_override == Some("read_only") {
        grant
            .effective_claude_tools()
            .into_iter()
            .filter(|t| matches!(t.as_str(), "Read" | "Grep" | "Glob" | "AskUserQuestion" | "WebFetch" | "WebSearch"))
            .collect()
    } else {
        grant.effective_claude_tools()
    }
}

fn resolve_approval_mode(session_id: &str, approval_mode_override: Option<&str>, claude_tools: &[String]) -> &'static str {
    let supported = if session_id.starts_with("claude-jsonl:") {
        !claude_tools.is_empty()
    } else {
        crate::harness_registry::session_supports_approval(session_id)
    };
    match approval_mode_override {
        Some("deny") => "deny",
        Some("read_only") => {
            if session_id.starts_with("claude-jsonl:") && !claude_tools.is_empty() {
                "read_only"
            } else {
                "deny"
            }
        }
        Some("full_auto") if supported => "full_auto",
        Some("interactive") if supported => "interactive",
        Some("workspace_auto") if supported => "workspace_auto",
        None if supported => "full_auto",
        _ => "deny",
    }
}

fn require_native_harness_grant(grant: &HostGrant, session: &str) -> Result<(), &'static str> {
    let tool = match session.split_once(':').map(|(tool, _)| tool) {
        Some("claude-jsonl") => "claude",
        Some(tool) if crate::harness_registry::supports_native_setup(tool) || tool == "doubao" => tool,
        _ => return Err("HARNESS_EVENTS_UNSUPPORTED"),
    };
    if !grant.harnesses.iter().any(|allowed| allowed == tool) {
        return Err("HARNESS_TOOL_NOT_GRANTED");
    }
    Ok(())
}

pub fn native_permission(data: &Path, connection: &str, session: &str, request: &str, permission: &str, option: Option<&str>) -> Result<Value, &'static str> {
    use sha2::{Sha256,Digest};
    if option.is_some(){crate::tool_policy::require(data,connection,crate::tool_policy::session_tool(session))?;}
    if !crate::harness_registry::session_supports_approval(session) || session.starts_with("session-") { return Err("HARNESS_APPROVAL_UNSUPPORTED") }
    if permission.is_empty() || permission.len()>128 || option.is_some_and(|x|x.len()>128) { return Err("HARNESS_APPROVAL_INVALID") }
    let all=grants(data)?;
    let grant=all.iter().find(|g|g.connection_id==connection).ok_or("DSH_CONNECTION_REQUIRED")?;
    require_native_harness_grant(grant, session)?;
    let bytes=run_ssh_python(&grant.ssh_target,&json!({"mode":"permission","sessionId":session,"requestId":request,"permissionId":permission,"optionId":option,"claudeTools":grant.effective_claude_tools()}).to_string(),15)?;
    let res: Value = serde_json::from_slice(&bytes).map_err(|_|"HARNESS_APPROVAL_UNCONFIRMED")?;
    let mut hash=Sha256::new();
    hash.update(connection.as_bytes());
    hash.update(b":");
    hash.update(session.as_bytes());
    let cache_path=data.join(format!("remote-page-{:x}.json",hash.finalize()));
    let _=fs::remove_file(cache_path);
    Ok(res)
}

pub fn native_cancel(data: &Path, connection: &str, session: &str, request: &str) -> Result<Value, &'static str> {
    use sha2::{Sha256,Digest};
    if !crate::harness_registry::session_supports_cancel(session) { return Err("HARNESS_CANCEL_UNSUPPORTED") }
    let all=grants(data)?;
    let grant=all.iter().find(|g|g.connection_id==connection).ok_or("DSH_CONNECTION_REQUIRED")?;
    require_native_harness_grant(grant, session)?;
    let bytes=run_ssh_python(&grant.ssh_target,&json!({"mode":"cancel","sessionId":session,"requestId":request}).to_string(),15)?;
    let res: Value = serde_json::from_slice(&bytes).map_err(|_|"HARNESS_CANCEL_UNCONFIRMED")?;
    if request == "__bob_release_holder__" || request == "__bob_ack_unknown__" {
        let mut hash=Sha256::new();
        hash.update(connection.as_bytes());
        hash.update(b":");
        hash.update(session.as_bytes());
        let cache_path=data.join(format!("remote-page-{:x}.json",hash.finalize()));
        let _=fs::remove_file(cache_path);
    }
    Ok(res)
}

pub fn native_terminal_action(data: &Path, connection: &str, session: &str, args: &Value) -> Result<Value, &'static str> {
    use sha2::{Sha256,Digest};
    if !owns_readable_session(session) { return Err("DSH_SESSION_NOT_FOUND") }
    let action = args.get("action").and_then(Value::as_str).unwrap_or("");
    if !matches!(action, "tmux_select" | "release_holder") {
        return Err("HARNESS_TERMINAL_ACTION_UNSUPPORTED");
    }
    let all = grants(data)?;
    let grant = all.iter().find(|g| g.connection_id == connection).ok_or("DSH_CONNECTION_REQUIRED")?;
    require_native_harness_grant(grant, session)?;
    let mut payload = json!({
        "mode": "terminal_action",
        "sessionId": session,
        "action": action,
        "agyDataDir": grant.agy_data_dir,
        "claudeDataDir": grant.claude_data_dir,
        "grokDataDir": grant.grok_data_dir,
        "piDataDir": grant.pi_data_dir,
        "codexDataDir": grant.codex_data_dir,
        "copilotDataDir": grant.copilot_data_dir,
    });
    if let Some(p) = args.get("paneId").or_else(|| args.get("pane_id")).and_then(Value::as_str) {
        payload["paneId"] = json!(p);
    }
    if let Some(idx) = args.get("optionIndex").or_else(|| args.get("option_index")).and_then(Value::as_i64) {
        payload["optionIndex"] = json!(idx);
    }
    if let Some(c) = args.get("cancel").and_then(Value::as_bool) {
        payload["cancel"] = json!(c);
    }
    let bytes = run_ssh_python(&grant.ssh_target, &payload.to_string(), 15)?;
    let res: Value = serde_json::from_slice(&bytes).map_err(|_| "HARNESS_TERMINAL_ACTION_FAILED")?;
    if let Some(err) = res.get("error").and_then(Value::as_str) {
        return Err(match err {
            "HARNESS_TMUX_PANE_INVALID" => "HARNESS_TMUX_PANE_INVALID",
            "HARNESS_TMUX_PANE_MISMATCH" => "HARNESS_TMUX_PANE_MISMATCH",
            "HARNESS_TMUX_OPTION_INVALID" => "HARNESS_TMUX_OPTION_INVALID",
            "HARNESS_TMUX_UNAVAILABLE" => "HARNESS_TMUX_UNAVAILABLE",
            "HARNESS_REMOTE_CONTROL" => "HARNESS_REMOTE_CONTROL",
            "HARNESS_SESSION_BUSY" => "HARNESS_SESSION_BUSY",
            _ => "HARNESS_TERMINAL_ACTION_FAILED",
        });
    }
    let mut hash = Sha256::new();
    hash.update(connection.as_bytes());
    hash.update(b":");
    hash.update(session.as_bytes());
    let cache_path = data.join(format!("remote-page-{:x}.json", hash.finalize()));
    let _ = fs::remove_file(cache_path);
    Ok(res)
}

pub(crate) fn preview_host_timeout_secs(path: &str) -> u64 {
    let ext=Path::new(path).extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase();
    // Office 45s + pdfinfo 10s + page rasterization 40s + process overhead.
    if ["pdf","docx","xlsx","pptx","doc","xls","ppt","odt","ods","odp"].contains(&ext.as_str()) {110}
    else if matches!(ext.as_str(), "mp4" | "webm" | "mov" | "m4v" | "ogv" | "zip" | "glb" | "blend") {60}
    else if matches!(ext.as_str(), "html" | "htm") {45}
    else {35}
}

pub fn resolve_native_file_for_stream(data: &Path, connection: &str, session: &str, path: &str) -> Result<Value, &'static str> {
    if !owns_readable_session(session) { return Err("DSH_SESSION_NOT_FOUND") }
    let all = grants(data)?;
    let g = all.iter().find(|g| g.connection_id == connection).ok_or("DSH_CONNECTION_REQUIRED")?;
    let tool = if session.starts_with("claude-jsonl:") { "claude" } else { session.split(':').next().unwrap_or("") };
    if !g.harnesses.iter().any(|h| h == tool) { return Err("HARNESS_TOOL_NOT_GRANTED") }
    let args = json!({
        "mode": "preview_resolve",
        "sessionId": session,
        "path": path,
        "agyDataDir": g.agy_data_dir,
        "claudeDataDir": g.claude_data_dir,
        "grokDataDir": g.grok_data_dir,
        "piDataDir": g.pi_data_dir,
        "codexDataDir": g.codex_data_dir,
        "copilotDataDir": g.copilot_data_dir
    });
    let bytes = run_ssh_python(&g.ssh_target, &args.to_string(), 30)
        .map_err(|e| if e == "AGY_HOST_TIMEOUT" { "DSH_FILE_TIMEOUT" } else { e })?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "DSH_PREVIEW_UNAVAILABLE")?;
    if let Some(error) = value["error"].as_str() {
        return Err(match error {
            "DSH_FILE_TOO_LARGE" => "DSH_FILE_TOO_LARGE",
            "DSH_FILE_NOT_FOUND" => "DSH_FILE_NOT_FOUND",
            "DSH_FILE_NOT_REFERENCED" => "DSH_FILE_NOT_REFERENCED",
            "DSH_FILE_OUTSIDE_WORKSPACE" => "DSH_FILE_OUTSIDE_WORKSPACE",
            "DSH_FILE_PATH_REJECTED" => "DSH_FILE_PATH_REJECTED",
            "DSH_SESSION_NOT_FOUND" => "DSH_SESSION_NOT_FOUND",
            _ => "DSH_PREVIEW_UNAVAILABLE",
        });
    }
    if value["path"] != path || value["session_id"] != session {
        return Err("DSH_IDENTITY_MISMATCH");
    }
    Ok(value)
}

pub fn preview_native_file(data: &Path, connection: &str, session: &str, path: &str, known: Option<&Value>) -> Result<Value, &'static str> {
    if !owns_readable_session(session) { return Err("DSH_SESSION_NOT_FOUND") }
    let all=grants(data)?;
    let g=all.iter().find(|g|g.connection_id==connection).ok_or("DSH_CONNECTION_REQUIRED")?;
    let tool=if session.starts_with("claude-jsonl:") {"claude"} else {session.split(':').next().unwrap_or("")};
    if !g.harnesses.iter().any(|h|h==tool) { return Err("HARNESS_TOOL_NOT_GRANTED") }
    let args=json!({"mode":"preview","sessionId":session,"path":path,"known":known,
        "agyDataDir":g.agy_data_dir,"claudeDataDir":g.claude_data_dir,"grokDataDir":g.grok_data_dir,"piDataDir":g.pi_data_dir,"codexDataDir":g.codex_data_dir,"copilotDataDir":g.copilot_data_dir});
    let bytes=run_ssh_python(&g.ssh_target,&args.to_string(),preview_host_timeout_secs(path))
        .map_err(|e|if e=="AGY_HOST_TIMEOUT" {"DSH_FILE_TIMEOUT"} else {e})?;
    let mut value:Value=serde_json::from_slice(&bytes).map_err(|_|"DSH_PREVIEW_UNAVAILABLE")?;
    if let Some(error)=value["error"].as_str() {
        return Err(match error {
            "DSH_FILE_TOO_LARGE"=>"DSH_FILE_TOO_LARGE",
            "DSH_DOCUMENT_RENDERER_UNAVAILABLE"=>"DSH_DOCUMENT_RENDERER_UNAVAILABLE",
            "DSH_DOCUMENT_SANDBOX_UNAVAILABLE"=>"DSH_DOCUMENT_SANDBOX_UNAVAILABLE",
            "DSH_DOCUMENT_RENDER_TIMEOUT"=>"DSH_DOCUMENT_RENDER_TIMEOUT",
            "DSH_DOCUMENT_RENDER_FAILED"=>"DSH_DOCUMENT_RENDER_FAILED",
            "DSH_DOCUMENT_PAGE_LIMIT"=>"DSH_DOCUMENT_PAGE_LIMIT",

            "DSH_FILE_CHANGED"=>"DSH_FILE_CHANGED",
            "DSH_FILE_NOT_FOUND"=>"DSH_FILE_NOT_FOUND",
            "DSH_FILE_NOT_REFERENCED"=>"DSH_FILE_NOT_REFERENCED",
            "DSH_FILE_OUTSIDE_WORKSPACE"=>"DSH_FILE_OUTSIDE_WORKSPACE",
            "DSH_FILE_PATH_REJECTED"=>"DSH_FILE_PATH_REJECTED",
            "DSH_FILE_TYPE_UNSUPPORTED"=>"DSH_FILE_TYPE_UNSUPPORTED",
            "DSH_SESSION_NOT_FOUND"=>"DSH_SESSION_NOT_FOUND",
            _=>"DSH_PREVIEW_UNAVAILABLE",
        });
    }
    if value["path"]!=path || value["session_id"]!=session {return Err("DSH_IDENTITY_MISMATCH")}
    value["connection_id"]=json!(connection);
    Ok(value)
}

pub fn native_events(data: &Path, connection: &str, session: &str, after: i64, epoch: Option<&str>) -> Result<Value, &'static str> {
    if !owns_readable_session(session) { return Err("HARNESS_EVENTS_UNSUPPORTED") }
    let all=grants(data)?;
    let grant=all.iter().find(|g|g.connection_id==connection).ok_or("DSH_CONNECTION_REQUIRED")?;
    require_native_harness_grant(grant, session)?;
    let args=json!({"mode":"events","sessionId":session,"after":after,"epoch":epoch,"observeExternal":session.starts_with("codex:") && grant.harnesses.iter().any(|h|h=="codex")});
    let bytes=run_ssh_python(&grant.ssh_target,&args.to_string(),15)?;
    serde_json::from_slice(&bytes).map_err(|_|"HARNESS_EVENTS_INVALID")
}

pub fn inspect_receipt(data: &Path, connection: &str, session_id: &str, text: &str, request_id: &str) -> Result<Value, &'static str> {
    if !owns_readable_session(session_id) {
        return Err("DSH_SESSION_NOT_FOUND");
    }
    let all=grants(data)?;
    let Some(g)=all.iter().find(|g|g.connection_id==connection) else { return Err("DSH_CONNECTION_REQUIRED") };
    let arg_str=serde_json::to_string(&json!({
        "mode": "receipt",
        "sessionId": session_id,
        "text": text,
        "requestId": request_id,
        "claudeDataDir": g.claude_data_dir,
        "grokDataDir": g.grok_data_dir,
        "piDataDir": g.pi_data_dir,
        "codexDataDir": g.codex_data_dir,
        "copilotDataDir": g.copilot_data_dir,
        "controlPlaneDbs": g.control_plane_dbs,
    })).map_err(|_|"AGY_CONFIG_INVALID")?;
    let b=run_ssh_python(&g.ssh_target, &arg_str, 35)?;
    let res:Value=serde_json::from_slice(&b).map_err(|_|"DSH_RECEIPT_UNKNOWN")?;
    Ok(res)
}

fn decode_file_uri(uri: &str) -> String {
    let stripped = uri.strip_prefix("file://").unwrap_or(uri);
    if !stripped.contains('%') {
        return stripped.to_owned();
    }
    let bytes = stripped.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| stripped.to_owned())
}

fn normalize(connection: &str, s: &Value)->Result<Value,&'static str>{
    if let Some(explicit_id)=s.get("id").and_then(Value::as_str) {
        if explicit_id.is_empty() || explicit_id.contains("..") { return Err("AGY_INDEX_INVALID") }
        let native_id=s["nativeSessionId"].as_str().unwrap_or(explicit_id);
        let harness=s["harness"].as_str().unwrap_or("dsh");
        let tool_label=s["toolLabel"].as_str().unwrap_or("DSH");
        let source_kind=s["sourceKind"].as_str().unwrap_or("remote_native");
        let uri=s["workspaceUris"].as_array().and_then(|x|x.first()).and_then(Value::as_str).unwrap_or("");
        let readable=s["historyReadable"].as_bool().unwrap_or(true);
        let resumable=s["resumable"].as_bool().unwrap_or(readable);
        let cli_interrupted=s["cliInterrupted"].as_bool().unwrap_or(false);
        let live_state=s["liveState"].as_str().unwrap_or("");
        let running=s["running"].as_bool().unwrap_or(live_state=="running");
        let waiting_approval=s["waitingApproval"].as_bool().unwrap_or(live_state=="waiting");
        let has_error=s["hasError"].as_bool().unwrap_or(live_state=="error");
        return Ok(json!({
            "id":explicit_id,
            "nativeSessionId":native_id,
            "connectionId":connection,
            "harness":harness,
            "toolLabel":tool_label,
            "source_kind":source_kind,
            "title":s["title"].as_str().filter(|x|!x.is_empty()).unwrap_or(native_id),
            "workspace":decode_file_uri(uri),
            "updated_at":s["updatedAt"],
            "stepCount":s["stepCount"],
            "nativeStatus":s["nativeStatus"],
            "firstPrompt":s["firstPrompt"],
            "lastSnippet":s["lastSnippet"],
            "historyReadable":readable,
            "historyReason":s["historyReason"],
            "cliInterrupted":cli_interrupted,
            "resumable":resumable,
            "bobInitiated":s["bobInitiated"].as_bool().unwrap_or(false),
            "liveState": if live_state.is_empty() { Value::Null } else { json!(live_state) },
            "running": running,
            "waitingApproval": waiting_approval,
            "hasError": has_error,
            "liveError": s["liveError"],
            "readOnlyDirectory":!readable
        }));
    }
    let id=s["nativeSessionId"].as_str().ok_or("AGY_INDEX_INVALID")?;
    if id.len()!=36 || !id.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-') { return Err("AGY_INDEX_INVALID") }
    let uri=s["workspaceUris"].as_array().and_then(|x|x.first()).and_then(Value::as_str).unwrap_or("");
    let cli_interrupted=s["cliInterrupted"].as_bool().unwrap_or(false);
    let resumable=s["resumable"].as_bool().unwrap_or(!uri.is_empty() || s["historyReason"].as_str()==Some("AGY_HISTORY_CODEC_UNSUPPORTED"));
    let live_state=s["liveState"].as_str().unwrap_or("");
    let running=s["running"].as_bool().unwrap_or(live_state=="running");
    let waiting_approval=s["waitingApproval"].as_bool().unwrap_or(live_state=="waiting");
    let has_error=s["hasError"].as_bool().unwrap_or(live_state=="error");
    Ok(json!({"id":format!("agy:{id}"),"nativeSessionId":id,"connectionId":connection,
        "harness":"agy","toolLabel":"AGY","source_kind":"agy_native",
        "title":s["title"].as_str().filter(|x|!x.is_empty()).unwrap_or(id),
        "workspace":decode_file_uri(uri),"updated_at":s["updatedAt"],
        "nativeStatus":s["nativeStatus"],"cliInterrupted":cli_interrupted,"resumable":resumable,
        "bobInitiated":s["bobInitiated"].as_bool().unwrap_or(false),
        "liveState": if live_state.is_empty() { Value::Null } else { json!(live_state) },
        "running": running,
        "waitingApproval": waiting_approval,
        "hasError": has_error,
        "liveError": s["liveError"],
        "historyReadable":false,"historyReason":s["historyReason"],"readOnlyDirectory":true}))
}

#[cfg(test)] mod tests {
 use super::*;
 #[test] fn identity_and_unavailable_history_are_explicit(){
  let s=json!({"nativeSessionId":"00000000-0000-0000-0000-000000000001","title":"Project","workspaceUris":["file:///work/project"],"updatedAt":"2026-11-02","historyReason":"AGY_HISTORY_CODEC_UNSUPPORTED"});
  let v=normalize("device",&s).unwrap();assert!(owns_session(v["id"].as_str().unwrap()));assert_eq!(v["workspace"],"/work/project");assert_eq!(v["historyReadable"],false);
  assert!(normalize("device",&json!({"nativeSessionId":"../unsafe"})).is_err());
 }
 #[test] fn multi_harness_normalization_preserves_tool_badges(){
  let s=json!({"id":"pi:01a099bb","nativeSessionId":"01a099bb","harness":"pi","toolLabel":"Pi","sourceKind":"pi_native","title":"Snake D-pad","workspaceUris":["/home/ubuntu/snake"],"updatedAt":1790000000000i64,"historyReadable":true});
  let v=normalize("node-vps3",&s).unwrap();
  assert!(owns_readable_session(v["id"].as_str().unwrap()));
  assert_eq!(v["harness"],"pi");
  assert_eq!(v["toolLabel"],"Pi");
  assert_eq!(v["historyReadable"],true);
 }
 #[test] fn dsh_document_bridge_bounds_before_process() {
  assert_eq!(render_document_bytes(b"", "exe").unwrap_err(),"DSH_FILE_TYPE_UNSUPPORTED");
  assert_eq!(render_document_bytes(&vec![0;2*1024*1024], "pdf").unwrap_err(),"DSH_FILE_TOO_LARGE");
 }
 #[test] fn dsh_document_bridge_real_pdf_when_renderer_installed() {
  if !Command::new("pdfinfo").arg("-v").output().is_ok_and(|v|v.status.success()) { return; }
  let bytes=STANDARD.decode("JVBERi0xLjQKMSAwIG9iago8PCAvVHlwZSAvQ2F0YWxvZyAvUGFnZXMgMiAwIFIgPj4KZW5kb2JqCjIgMCBvYmoKPDwgL1R5cGUgL1BhZ2VzIC9LaWRzIFszIDAgUl0gL0NvdW50IDEgPj4KZW5kb2JqCjMgMCBvYmoKPDwgL1R5cGUgL1BhZ2UgL1BhcmVudCAyIDAgUiAvTWVkaWFCb3ggWzAgMCAyMDAgMjAwXSAvUmVzb3VyY2VzIDw8ID4+IC9Db250ZW50cyA0IDAgUiA+PgplbmRvYmoKNCAwIG9iago8PCAvTGVuZ3RoIDI3ID4+CnN0cmVhbQowIDAgMSByZyAxMCAxMCAxMDAgMTAwIHJlIGYKZW5kc3RyZWFtCmVuZG9iagp4cmVmCjAgNQowMDAwMDAwMDAwIDY1NTM1IGYgCjAwMDAwMDAwMDkgMDAwMDAgbiAKMDAwMDAwMDA1OCAwMDAwMCBuIAowMDAwMDAwMTE1IDAwMDAwIG4gCjAwMDAwMDAyMTkgMDAwMDAgbiAKdHJhaWxlcgo8PCAvU2l6ZSA1IC9Sb290IDEgMCBSID4+CnN0YXJ0eHJlZgoyOTYKJSVFT0YK").unwrap();
  let result=render_document_bytes(&bytes,"pdf").unwrap();
  assert_eq!(result["page_count"],1);
  assert_eq!(result["pages"][0]["number"],1);
  let image=STANDARD.decode(result["pages"][0]["data"].as_str().unwrap()).unwrap();
  assert!(image.starts_with(&[0xff,0xd8]));
  assert_eq!(render_document_bytes(b"malformed", "pdf").unwrap_err(),"DSH_DOCUMENT_RENDER_FAILED");
 }
 #[test] fn unconfigured_device_is_empty(){let d=tempfile::tempdir().unwrap();assert!(list(d.path(),"none").unwrap().is_empty())}
 #[test] fn normalize_decodes_file_uri_and_forwards_interrupted_resume_flags() {
  let s=json!({"id":"agy:00000000-0000-0000-0000-000000000002","nativeSessionId":"00000000-0000-0000-0000-000000000002","harness":"agy","toolLabel":"AGY","sourceKind":"agy_index","title":"Flight","workspaceUris":["file:///home/ubuntu/my%20proj"],"updatedAt":"2026-11-14","nativeStatus":"RUNNING","cliInterrupted":true,"resumable":true,"historyReadable":false,"historyReason":"AGY_HISTORY_CODEC_UNSUPPORTED"});
  let v=normalize("vps2",&s).unwrap();
  assert_eq!(v["workspace"],"/home/ubuntu/my proj");
  assert_eq!(v["cliInterrupted"],true);
  assert_eq!(v["resumable"],true);
  assert_eq!(v["nativeStatus"],"RUNNING");
 }
}

#[cfg(test)]
mod native_grant_tests {
    use super::*;
    #[test]
    fn dsh_native_control_rejects_ungranted_tool_before_host_contact() {
        let data = tempfile::tempdir().unwrap();
        fs::write(data.path().join("device_harnesses.json"), serde_json::to_vec(&json!([
            {"connectionId":"test-node","sshTarget":"must-not-be-contacted.invalid","harnesses":["agy"]}
        ])).unwrap()).unwrap();
        assert_eq!(native_cancel(data.path(),"test-node","codex:12345678","request").unwrap_err(),"HARNESS_TOOL_NOT_GRANTED");
        assert_eq!(native_events(data.path(),"test-node","codex:12345678",0,None).unwrap_err(),"HARNESS_TOOL_NOT_GRANTED");
        assert_eq!(prompt_session(data.path(),"test-node","codex:12345678","read only","request").unwrap_err(),"HARNESS_TOOL_NOT_GRANTED");
    }
    #[test]
    fn dsh_native_grant_uses_exact_tool_and_claude_alias() {
        let grant: HostGrant = serde_json::from_value(json!({"connectionId":"test","sshTarget":"local","harnesses":["claude","agy"]})).unwrap();
        assert!(require_native_harness_grant(&grant,"claude-jsonl:12345678").is_ok());
        assert!(require_native_harness_grant(&grant,"agy:12345678").is_ok());
        assert_eq!(require_native_harness_grant(&grant,"pi:12345678"),Err("HARNESS_TOOL_NOT_GRANTED"));
        assert_eq!(require_native_harness_grant(&grant,"unknown:12345678"),Err("HARNESS_EVENTS_UNSUPPORTED"));
    }

    #[test]
    fn resolve_approval_mode_defaults_to_full_auto_across_supported_harnesses() {
        let tools = vec!["Bash".to_string()];
        assert_eq!(resolve_approval_mode("codex:12345678", None, &[]), "full_auto");
        assert_eq!(resolve_approval_mode("codex:12345678", Some("read_only"), &[]), "deny");
        assert_eq!(resolve_approval_mode("codex:12345678", Some("deny"), &[]), "deny");
        assert_eq!(resolve_approval_mode("codex:12345678", Some("interactive"), &[]), "interactive");
        assert_eq!(resolve_approval_mode("codex:12345678", Some("workspace_auto"), &[]), "workspace_auto");
        assert_eq!(resolve_approval_mode("codex:12345678", Some("full_auto"), &[]), "full_auto");
        assert_eq!(resolve_approval_mode("agy:12345678", None, &[]), "full_auto");
        assert_eq!(resolve_approval_mode("agy:12345678", Some("interactive"), &[]), "interactive");
        assert_eq!(resolve_approval_mode("agy:12345678", Some("workspace_auto"), &[]), "workspace_auto");
        assert_eq!(resolve_approval_mode("agy:12345678", Some("full_auto"), &[]), "full_auto");
        assert_eq!(resolve_approval_mode("agy:12345678", Some("deny"), &[]), "deny");
        assert!(owns_readable_session("copilot:13030914-03d7-459c-9705-603a11750989"));
        assert_eq!(resolve_approval_mode("copilot:12345678", None, &[]), "full_auto");
        let copilot_grant: HostGrant = serde_json::from_value(json!({"connectionId":"test","sshTarget":"local","harnesses":["copilot"]})).unwrap();
        assert!(require_native_harness_grant(&copilot_grant, "copilot:12345678").is_ok());
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", None, &[]), "deny");
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", None, &tools), "full_auto");
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", Some("workspace_auto"), &tools), "workspace_auto");
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", Some("full_auto"), &tools), "full_auto");
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", Some("read_only"), &tools), "read_only");
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", Some("workspace_auto"), &[]), "deny");
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", Some("full_auto"), &[]), "deny");
        assert_eq!(resolve_approval_mode("claude-jsonl:12345678", Some("deny"), &tools), "deny");
        assert_eq!(resolve_approval_mode("pi:12345678", None, &tools), "deny");
        assert_eq!(resolve_approval_mode("pi:12345678", Some("full_auto"), &tools), "deny");
    }

    #[test]
    fn native_permission_accepts_codex_prefix_past_harness_check() {
        let dir = std::env::temp_dir().join(format!("bob_codex_perm_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let err = native_permission(&dir, "local", "codex:12345678", "req-1", "perm-1", Some("accept")).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(err, "HARNESS_APPROVAL_UNSUPPORTED");
    }

    #[test]
    fn run_local_python_handles_oversized_arg_payload_over_stdin() {
        // 80 KB payload exceeds Windows CreateProcessW's 32,767-char command-line limit
        // once base64-encoded (~107 KB), proving arg_str travels over stdin rather than argv.
        let big = json!({ "pad": "A".repeat(80 * 1024) }).to_string();
        let out = run_local_python(&big, 15, "import sys,json;print(len(json.loads(sys.argv[1])['pad']))").unwrap();
        assert_eq!(String::from_utf8_lossy(&out).trim(), (80 * 1024).to_string());
    }

    #[test]
    fn codex_session_page_reports_latest_active_model_and_effort() {
        let dir = tempfile::tempdir().unwrap();
        let codex_dir = dir.path().join("codex");
        let sess_dir = codex_dir.join("sessions").join("2026").join("12").join("15");
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&sess_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let sid = "01a2789c-62e2-7380-b4cd-69dbacb14326";
        let rollout = sess_dir.join(format!("rollout-2026-12-15T08-30-44-{sid}.jsonl"));
        let lines = [
            json!({"timestamp":"2026-12-15T08:30:44Z","type":"session_meta","payload":{"cwd":ws_dir}}),
            json!({"timestamp":"2026-12-15T08:30:45Z","type":"turn_context","payload":{"turn_id":"t1","model":"gpt-6-luna","effort":"medium"}}),
            json!({"timestamp":"2026-12-15T08:31:00Z","type":"turn_context","payload":{"turn_id":"t2","model":"gpt-6.3-astra","collaboration_mode":{"settings":{"reasoning_effort":"high"}}}}),
            json!({"timestamp":"2026-12-15T08:31:10Z","type":"response_item","payload":{"role":"assistant","content":[{"type":"text","text":"done"}]}}),
        ];
        std::fs::write(
            &rollout,
            lines.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n") + "\n",
        )
        .unwrap();
        let probe = format!(
            "{}\nimport sys, json\nprint(json.dumps(read_session_page(json.loads(sys.argv[1]), 'codex:{sid}')))",
            include_str!("agy_index_probe.py").replace("if __name__ == '__main__':", "if False:")
        );
        let cfg = json!({ "mode": "page", "sessionId": format!("codex:{sid}"), "codexDataDir": codex_dir }).to_string();
        let out = run_local_python(&cfg, 15, &probe).unwrap();
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["active_model"], "gpt-6.3-astra");
        assert_eq!(parsed["active_reasoning_effort"], "high");
    }

    #[test]
    fn discover_codex_excludes_intake_runs_and_verification_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        let codex_dir = dir.path().join("codex");
        let sess_dir = codex_dir.join("sessions").join("2026").join("12").join("17");
        std::fs::create_dir_all(&sess_dir).unwrap();

        let write_rollout = |name: &str, sid: &str, cwd: &str, prompt: &str| {
            let p = sess_dir.join(name);
            let lines = [
                json!({"timestamp":"2026-12-17T08:00:00Z","type":"session_meta","payload":{"id":sid,"cwd":cwd}}),
                json!({"timestamp":"2026-12-17T08:00:01Z","type":"response_item","payload":{"role":"user","content":[{"type":"text","text":prompt}]}}),
            ];
            std::fs::write(p, lines.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n") + "\n").unwrap();
        };

        write_rollout(
            "rollout-intake.jsonl",
            "11111111-1111-1111-1111-111111111111",
            "/home/ubuntu/Bob_Studio/projects/longhua_3d_models/scripts/intake_runs/20261217_155641_cc506e79",
            "auto intake run",
        );
        write_rollout(
            "rollout-verify.jsonl",
            "22222222-2222-2222-2222-222222222222",
            "/home/ubuntu/.local/share/bob-native/verification-workspaces/tool-inventory/codex",
            "tool inventory probe",
        );
        write_rollout(
            "rollout-real.jsonl",
            "33333333-3333-3333-3333-333333333333",
            "/home/bobbik/work/sea2",
            "real sea2 feature work",
        );

        let probe = format!(
            "{}\nimport sys, json\nprint(json.dumps(discover_codex(sys.argv[1])))",
            include_str!("agy_index_probe.py").replace("if __name__ == '__main__':", "if False:")
        );
        let out = run_local_python(&codex_dir.to_string_lossy(), 15, &probe).unwrap();
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 1, "expected only real project rollout, got {arr:?}");
        assert_eq!(arr[0]["id"], "codex:33333333-3333-3333-3333-333333333333");
    }

    #[test]
    fn codex_session_page_tail_reads_large_rollout_preserving_head_cwd_and_tail_model() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let codex_dir = dir.path().join("codex");
        let sess_dir = codex_dir.join("sessions").join("2026").join("11").join("04");
        let ws_dir = dir.path().join("sea2_ws");
        std::fs::create_dir_all(&sess_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let sid = "01a1a242-5eae-7df1-b0e6-4ccf81051b4e";
        let rollout = sess_dir.join(format!("rollout-2026-11-04T00-33-51-{sid}.jsonl"));
        {
            let mut f = std::fs::File::create(&rollout).unwrap();
            writeln!(
                f,
                "{}",
                json!({"timestamp":"2026-11-04T00:33:51Z","type":"session_meta","payload":{"id":sid,"cwd":ws_dir}})
            )
            .unwrap();
            let filler = json!({
                "timestamp":"2026-11-05T00:00:00Z",
                "type":"response_item",
                "payload":{"role":"assistant","content":[{"type":"text","text":"x".repeat(4000)}]}
            })
            .to_string();
            for _ in 0..2300 {
                writeln!(f, "{filler}").unwrap();
            }
            writeln!(
                f,
                "{}",
                json!({"timestamp":"2026-12-19T08:00:00Z","type":"turn_context","payload":{"turn_id":"t_tail","model":"gpt-6.3-astra","reasoning_effort":"high"}})
            )
            .unwrap();
            writeln!(
                f,
                "{}",
                json!({"timestamp":"2026-12-19T08:00:05Z","type":"response_item","payload":{"role":"user","content":[{"type":"text","text":"tail_user_marker"}]}})
            )
            .unwrap();
            writeln!(
                f,
                "{}",
                json!({"timestamp":"2026-12-19T08:00:10Z","type":"response_item","payload":{"role":"assistant","content":[{"type":"text","text":"tail_assistant_marker"}]}})
            )
            .unwrap();
        }
        assert!(std::fs::metadata(&rollout).unwrap().len() > 9 * 1024 * 1024);

        let probe = format!(
            "{}\nimport sys, json\nprint(json.dumps(read_session_page(json.loads(sys.argv[1]), 'codex:{sid}')))",
            include_str!("agy_index_probe.py").replace("if __name__ == '__main__':", "if False:")
        );
        let cfg = json!({ "mode": "page", "sessionId": format!("codex:{sid}"), "codexDataDir": codex_dir }).to_string();
        let t0 = std::time::Instant::now();
        let out = run_local_python(&cfg, 15, &probe).unwrap();
        assert!(t0.elapsed().as_secs_f32() < 3.0, "tail read took too long: {:?}", t0.elapsed());
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["workspace"], ws_dir.to_string_lossy().to_string());
        assert_eq!(parsed["active_model"], "gpt-6.3-astra");
        assert_eq!(parsed["active_reasoning_effort"], "high");
        let joined = parsed["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("tail_user_marker"), "missing tail user msg: {joined}");
        assert!(joined.contains("tail_assistant_marker"), "missing tail assistant msg: {joined}");
    }

    #[test]
    fn codex_session_page_parses_thread_settings_applied_and_bloat_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let codex_dir = dir.path().join("codex");
        let sess_dir = codex_dir.join("sessions").join("2026").join("12").join("19");
        let ws_dir = dir.path().join("sea2_ws");
        std::fs::create_dir_all(&sess_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let sid = "01a1a242-5eae-7df1-b0e6-4ccf81051b4f";
        let rollout = sess_dir.join(format!("rollout-2026-12-19T10-00-00-{sid}.jsonl"));
        let mut lines = vec![
            json!({"timestamp":"2026-12-19T10:00:00Z","type":"session_meta","payload":{"id":sid,"cwd":ws_dir}}),
            json!({"timestamp":"2026-12-19T10:00:05Z","type":"response_item","payload":{"role":"user","content":[{"type":"text","text":"hello"}]}}),
        ];
        for _ in 0..5 {
            lines.push(json!({"timestamp":"2026-12-19T10:01:00Z","type":"compacted","payload":{"type":"additional_tools"}}));
        }
        lines.push(json!({
            "timestamp":"2026-12-19T10:02:00Z",
            "type":"event_msg",
            "payload":{"type":"thread_settings_applied","thread_id":sid,"thread_settings":{"model":"gpt-6.3-astra","reasoning_effort":"medium"}}
        }));
        std::fs::write(
            &rollout,
            lines.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n") + "\n",
        )
        .unwrap();
        let probe = format!(
            "{}\nimport sys, json\nprint(json.dumps(read_session_page(json.loads(sys.argv[1]), 'codex:{sid}')))",
            include_str!("agy_index_probe.py").replace("if __name__ == '__main__':", "if False:")
        );
        let cfg = json!({ "mode": "page", "sessionId": format!("codex:{sid}"), "codexDataDir": codex_dir }).to_string();
        let out = run_local_python(&cfg, 15, &probe).unwrap();
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["active_model"], "gpt-6.3-astra");
        assert_eq!(parsed["active_reasoning_effort"], "medium");
        assert_eq!(parsed["compaction_count"], 5);
        assert_eq!(parsed["history_windowed"], false);
        assert_eq!(parsed["bloat_warning"], true);
        assert!(parsed["file_size_bytes"].as_u64().unwrap() > 100);
    }

    #[test]
    fn prune_cold_sessions_archives_cold_large_logs_and_deletes_old_scratch() {
        let dir = tempfile::tempdir().unwrap();
        let codex_dir = dir.path().join("codex");
        let sess_dir = codex_dir.join("sessions").join("2026").join("10").join("01");
        std::fs::create_dir_all(&sess_dir).unwrap();
        let cold_path = sess_dir.join("rollout-2026-10-01-aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa.jsonl");
        let scratch_path = sess_dir.join("rollout-2026-12-01-bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb.jsonl");
        let recent_path = sess_dir.join("rollout-2026-12-19-cccccccc-cccc-cccc-cccc-cccccccccccc.jsonl");

        let cold_line = format!(
            "{}\n{}\n",
            json!({"type":"session_meta","payload":{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","cwd":"/home/user/proj"}}),
            json!({"type":"response_item","payload":{"role":"assistant","content":[{"type":"text","text":"cold_marker"}]}})
        );
        std::fs::write(&cold_path, &cold_line).unwrap();
        std::fs::write(
            &scratch_path,
            format!("{}\n", json!({"type":"session_meta","payload":{"id":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb","cwd":"/home/user/scripts/intake_runs/20261201_abc"}})),
        )
        .unwrap();
        std::fs::write(&recent_path, &cold_line).unwrap();

        let py = format!(
            "{}\nimport os, sys, json, time, gzip\ncfg = json.loads(sys.argv[1])\nnow = time.time()\nos.utime(cfg['coldPath'], (now - 40*86400, now - 40*86400))\nos.utime(cfg['scratchPath'], (now - 10*86400, now - 10*86400))\nres = prune_cold_sessions(cfg)\nprint(json.dumps(res))\n",
            include_str!("agy_index_probe.py").replace("if __name__ == '__main__':", "if False:")
        );
        let cfg = json!({
            "codexDataDir": codex_dir,
            "claudeDataDir": dir.path().join("claude"),
            "scratchMaxAgeDays": 7,
            "coldAgeDays": 30,
            "coldMinBytes": 100,
            "staleAgeDays": 90,
            "staleMinBytes": 50,
            "dryRun": false,
            "coldPath": cold_path,
            "scratchPath": scratch_path,
        })
        .to_string();
        let out = run_local_python(&cfg, 15, &py).unwrap();
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["archived_count"], 1, "expected 1 cold archive, got {parsed}");
        assert_eq!(parsed["deleted_scratch_count"], 1, "expected 1 scratch delete, got {parsed}");
        assert!(!cold_path.exists(), "raw cold file should be removed after gzip");
        assert!(!scratch_path.exists(), "old scratch file should be deleted");
        assert!(recent_path.exists(), "recent file must be preserved");
        let gz_path = codex_dir
            .join("sessions_archive")
            .join("2026")
            .join("10")
            .join("01")
            .join("rollout-2026-10-01-aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa.jsonl.gz");
        assert!(gz_path.is_file(), "gzip archive should exist at {gz_path:?}");
    }
}

pub fn prune_local_cold_sessions(data: &Path) -> Result<Value, &'static str> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let local_grant = grants(data).ok().and_then(|all| all.into_iter().find(|g| g.connection_id == "local"));
    let codex_dir = local_grant
        .as_ref()
        .and_then(|g| g.codex_data_dir.clone())
        .or_else(|| home.as_ref().map(|h| h.join(".codex").to_string_lossy().to_string()));
    let claude_dir = local_grant
        .as_ref()
        .and_then(|g| g.claude_data_dir.clone())
        .or_else(|| home.as_ref().map(|h| h.join(".claude").to_string_lossy().to_string()));
    let arg_str = serde_json::to_string(&json!({
        "mode": "prune_cold_sessions",
        "codexDataDir": codex_dir,
        "claudeDataDir": claude_dir,
        "scratchMaxAgeDays": 7,
        "coldAgeDays": 30,
        "coldMinBytes": 20 * 1024 * 1024,
        "staleAgeDays": 90,
        "staleMinBytes": 5 * 1024 * 1024,
        "dryRun": false,
    }))
    .map_err(|_| "AGY_CONFIG_INVALID")?;
    let bytes = run_local_probe(&arg_str, 120)?;
    serde_json::from_slice(&bytes).map_err(|_| "AGY_INDEX_READ_FAILED")
}

pub fn cancel_disabled_tool(data:&Path,tool:&str)->Result<Value,&'static str>{
 let _=ensure_local_grant_registered(data,"local");
 let all=grants(data)?;
 let g=all.iter().find(|g|g.connection_id=="local").ok_or("DSH_CONNECTION_REQUIRED")?;
 let bytes=run_ssh_python(&g.ssh_target,&json!({"mode":"policy_cancel","tool":tool}).to_string(),15)?;
 serde_json::from_slice(&bytes).map_err(|_|"HARNESS_CANCEL_UNCONFIRMED")
}
