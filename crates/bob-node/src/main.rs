use bob_node::{
    issue_node_access_cli_pairing, issue_offline_online_pairing, resolve_public_url,
    spawn_node_server, BobNodeConfig,
};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn command_in_path(name: &str) -> bool {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".grok/bin"));
        dirs.push(home.join(".cargo/bin"));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    for dir in dirs {
        for ext in exts {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return true;
            }
        }
    }
    false
}

fn detect_headless_environment() -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return true;
    }
    if cfg!(target_os = "linux") {
        let has_display = std::env::var("DISPLAY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        let has_wayland = std::env::var("WAYLAND_DISPLAY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        return !has_display && !has_wayland;
    }
    false
}

fn detect_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        None
    } else {
        Some(ip.to_string())
    }
}

fn check_port_available(bind_addr: &str) -> bool {
    TcpListener::bind(bind_addr).is_ok()
}

fn build_doctor_report(bind_addr: &str, data_dir: &Path) -> serde_json::Value {
    let port = parse_port(bind_addr);
    let is_headless = detect_headless_environment();
    let lan_ip = detect_lan_ip();
    let detected_agents: Vec<&'static str> = [
        "codex",
        "claude",
        "grok",
        "agy",
        "dsh",
        "pi",
        "workbuddy",
        "openclaw",
        "copilot",
    ]
    .into_iter()
    .filter(|tool| command_in_path(tool))
    .collect();
    let detected_transports: Vec<&'static str> = ["tailscale", "cloudflared", "docker"]
        .into_iter()
        .filter(|tool| command_in_path(tool))
        .collect();
    let has_tailscale = detected_transports.contains(&"tailscale");
    let recommended_access = if !is_headless {
        "localhost"
    } else if has_tailscale {
        "tailscale_serve"
    } else {
        "cloudflared_quick_tunnel"
    };
    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "bob-host".to_owned());
    let onboarding_completed = data_dir
        .join(bob_node::onboarding::ONBOARDING_COMPLETED_FILE)
        .is_file();
    let node_access_enabled = bob_node::node_access::enabled(data_dir);
    serde_json::json!({
        "ok": true,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "hostname": hostname,
        "is_headless": is_headless,
        "bind_addr": bind_addr,
        "port": port,
        "port_available": check_port_available(bind_addr),
        "lan_ip": lan_ip,
        "local_url": format!("http://127.0.0.1:{port}"),
        "lan_url": lan_ip.as_ref().map(|ip| format!("http://{ip}:{port}")),
        "detected_agents": detected_agents,
        "detected_transports": detected_transports,
        "recommended_access": recommended_access,
        "data_dir": data_dir.to_string_lossy(),
        "onboarding_completed": onboarding_completed,
        "node_access_enabled": node_access_enabled,
    })
}

fn persist_agent_onboard_record(
    data_dir: &Path,
    agent_name: Option<&str>,
    workspace: Option<&Path>,
) -> Result<serde_json::Value, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("create data_dir failed: {e}"))?;
    let path = data_dir.join("agent_onboard.json");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut doc = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({ "v": 1, "agents": [], "workspaces": [] }));

    if let Some(agent) = agent_name.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = agent.to_ascii_lowercase();
        if let Some(arr) = doc.get_mut("agents").and_then(serde_json::Value::as_array_mut) {
            if !arr.iter().any(|v| v.as_str() == Some(lower.as_str())) {
                arr.push(serde_json::json!(lower));
            }
        }
        doc["last_registered_agent"] = serde_json::json!(lower);
    }
    if let Some(ws) = workspace {
        let canonical = std::fs::canonicalize(ws).unwrap_or_else(|_| ws.to_path_buf());
        let ws_str = canonical.to_string_lossy().to_string();
        if let Some(arr) = doc
            .get_mut("workspaces")
            .and_then(serde_json::Value::as_array_mut)
        {
            if !arr.iter().any(|v| v.as_str() == Some(ws_str.as_str())) {
                arr.push(serde_json::json!(ws_str));
            }
        }
        doc["last_registered_workspace"] = serde_json::json!(ws_str);
    }
    doc["updated_at_ms"] = serde_json::json!(now_ms);
    let payload = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    std::fs::write(&path, payload).map_err(|e| format!("write agent_onboard.json failed: {e}"))?;
    Ok(doc)
}

fn try_local_daemon_onboarding_status(port: u16) -> Option<serde_json::Value> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!(
        "GET /api/node/v1/onboarding/status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp).ok()?;
    let (_, json_body) = resp.split_once("\r\n\r\n")?;
    serde_json::from_str::<serde_json::Value>(json_body).ok()
}

fn resolve_cli_data_dir(explicit: Option<PathBuf>, one_shot_pair: bool) -> PathBuf {
    if let Some(dir) = explicit {
        return dir;
    }
    if let Ok(env_dir) = std::env::var("BOB_NODE_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if one_shot_pair {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                let user_node_access = PathBuf::from(trimmed).join(".local/share/bob-node-access");
                if user_node_access.join("node_access.sqlite").exists() {
                    return user_node_access;
                }
            }
        }
        let node_access_default = PathBuf::from("/var/lib/bob-node-access");
        if node_access_default.join("node_access.sqlite").exists() {
            return node_access_default;
        }
        let opt_online_default = PathBuf::from("/opt/bob-online/data");
        if opt_online_default.is_dir() {
            return opt_online_default;
        }
        let online_default = PathBuf::from("/var/lib/bob-online");
        if online_default.is_dir() {
            return online_default;
        }
    }
    PathBuf::from("./bob-node-data")
}

fn parse_port(bind_addr: &str) -> u16 {
    bind_addr
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(53020)
}

fn try_local_daemon_qr_create(
    port: u16,
    public_url: &str,
    label: Option<&str>,
) -> Option<bob_runtime::node_pairing::NodePairingInvitation> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let mut payload = serde_json::json!({ "origin": public_url });
    if let Some(l) = label.map(str::trim).filter(|s| !s.is_empty()) {
        payload["label"] = serde_json::json!(l);
    }
    let body = payload.to_string();
    let req = format!(
        "POST /api/rpc/app_pairing_qr_create HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp).ok()?;
    let (_, json_body) = resp.split_once("\r\n\r\n")?;
    let parsed: serde_json::Value = serde_json::from_str(json_body).ok()?;
    if parsed.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    let res = &parsed["result"];
    let qr = res.get("code").and_then(serde_json::Value::as_str)?;
    let inv = bob_runtime::node_pairing::NodePairingInvitation::decode_qr_code(qr, 0).ok()?;
    Some(bob_runtime::node_pairing::NodePairingInvitation {
        v: 1,
        role: res
            .get("role")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&inv.role)
            .to_owned(),
        node_id: res
            .get("node_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&inv.node_id)
            .to_owned(),
        label: res
            .get("home_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&inv.label)
            .to_owned(),
        base_url: res
            .get("base_url")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&inv.base_url)
            .to_owned(),
        pairing_id: res
            .get("pairing_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&inv.pairing_id)
            .to_owned(),
        user_code: res
            .get("user_code")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&inv.user_code)
            .to_owned(),
        expires_at: res
            .get("expires_at")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(inv.expires_at),
        harnesses: inv.harnesses,
    })
}

fn print_invitation_banner(
    inv: &bob_runtime::node_pairing::NodePairingInvitation,
    print_qr: bool,
    boot_code: Option<&str>,
    extra_note: Option<&str>,
) {
    let qr_uri = inv.encode_compact_qr_code();
    let web_pair_url = inv.encode_web_pairing_url();
    println!("----------------------------------------------------------------");
    println!("  Bob Node Ready: {} ({}) [role: {}]", inv.label, inv.base_url, inv.role);
    if !inv.harnesses.is_empty() {
        println!("  Auto-discovered local agents: {}", inv.harnesses.join(", "));
    }
    if let Some(code) = boot_code {
        println!("  Initial Web Onboarding Code (single-use, 30m): {code}");
        println!(
            "  Direct Web Onboarding URL: {}/#setup={code}",
            inv.base_url.trim_end_matches('/')
        );
    }
    println!("  Phone / App Dual QR URL (10m single-use): {web_pair_url}");
    println!("  Pairing URI (App fallback): {qr_uri}");
    if let Some(note) = extra_note {
        println!("  {note}");
    }
    println!("----------------------------------------------------------------");
    if print_qr {
        if let Ok(qr_art) = bob_runtime::node_pairing::render_terminal_qr(&web_pair_url) {
            println!("  Scan this QR code with your phone camera (Web) or Bob App:\n");
            print!("{qr_art}");
            println!("----------------------------------------------------------------");
        }
    }
}

fn main() {
    let mut bind_explicit = std::env::var("BOB_NODE_BIND")
        .ok()
        .is_some_and(|s| !s.trim().is_empty());
    let mut bind_addr =
        std::env::var("BOB_NODE_BIND").unwrap_or_else(|_| "0.0.0.0:53020".to_owned());
    let mut explicit_data_dir: Option<PathBuf> = None;
    let mut static_dir = std::env::var("BOB_NODE_STATIC_DIR").ok().map(PathBuf::from);
    let mut legacy_db_path = std::env::var("BOB_NODE_LEGACY_DB").ok().map(PathBuf::from);
    let mut public_url = std::env::var("BOB_NODE_PUBLIC_URL").ok();
    let mut node_label = std::env::var("BOB_NODE_LABEL").ok();
    let mut print_qr = std::env::var("BOB_NODE_NO_QR").ok().as_deref() != Some("1");
    let mut one_shot_pair = false;
    let mut run_doctor = false;
    let mut run_onboard = false;
    let mut json_output = false;
    let mut onboard_agent: Option<String> = None;
    let mut onboard_workspace: Option<PathBuf> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "doctor" => {
                run_doctor = true;
                i += 1;
            }
            "onboard" => {
                run_onboard = true;
                i += 1;
            }
            "--json" => {
                json_output = true;
                i += 1;
            }
            "--agent" if i + 1 < args.len() => {
                onboard_agent = Some(args[i + 1].clone());
                i += 2;
            }
            "--workspace" if i + 1 < args.len() => {
                onboard_workspace = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "pair" | "qr" | "--pair-qr" | "--pair-only" => {
                one_shot_pair = true;
                print_qr = true;
                i += 1;
            }
            "--probe" if i + 1 < args.len() => {
                match bob_runtime::agy_directory::run_local_probe(&args[i + 1], 60) {
                    Ok(bytes) => {
                        let _ = std::io::Write::write_all(&mut std::io::stdout(), &bytes);
                        return;
                    }
                    Err(err) => {
                        eprintln!(r#"{{"error":"{err}"}}"#);
                        std::process::exit(1);
                    }
                }
            }
            "--bind" if i + 1 < args.len() => {
                bind_addr = args[i + 1].clone();
                bind_explicit = true;
                i += 2;
            }
            "--data-dir" if i + 1 < args.len() => {
                explicit_data_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--static-dir" if i + 1 < args.len() => {
                static_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--legacy-db" if i + 1 < args.len() => {
                legacy_db_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--public-url" if i + 1 < args.len() => {
                public_url = Some(args[i + 1].clone());
                i += 2;
            }
            "--label" if i + 1 < args.len() => {
                node_label = Some(args[i + 1].clone());
                i += 2;
            }
            "--no-qr" => {
                print_qr = false;
                i += 1;
            }
            "--print-qr" => {
                print_qr = true;
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    let data_dir = resolve_cli_data_dir(explicit_data_dir, one_shot_pair || run_onboard);

    if run_doctor {
        let report = build_doctor_report(&bind_addr, &data_dir);
        if json_output {
            println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
        } else {
            println!("Bob Node Doctor");
            println!("  OS/Arch           : {}/{}", report["os"], report["arch"]);
            println!("  Headless          : {}", report["is_headless"]);
            println!("  Port {} available : {}", report["port"], report["port_available"]);
            println!("  Recommended access: {}", report["recommended_access"]);
            println!("  Detected agents   : {}", report["detected_agents"]);
            println!("  Detected transport: {}", report["detected_transports"]);
        }
        return;
    }

    if run_onboard {
        let port = parse_port(&bind_addr);
        let ws = onboard_workspace.or_else(|| std::env::current_dir().ok());
        let record = match persist_agent_onboard_record(
            &data_dir,
            onboard_agent.as_deref(),
            ws.as_deref(),
        ) {
            Ok(doc) => doc,
            Err(err) => {
                eprintln!(r#"{{"ok":false,"error":"{err}"}}"#);
                std::process::exit(1);
            }
        };
        let doctor = build_doctor_report(&bind_addr, &data_dir);
        let access_url = public_url
            .as_deref()
            .map(|u| u.trim().trim_end_matches('/').to_owned())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
        let inv = if bob_node::node_access::enabled(Path::new(&data_dir)) {
            issue_node_access_cli_pairing(&data_dir, &access_url, node_label.as_deref()).ok()
        } else if let Some(live_inv) =
            try_local_daemon_qr_create(port, &access_url, node_label.as_deref())
        {
            Some(live_inv)
        } else {
            issue_offline_online_pairing(&data_dir, &access_url, node_label.as_deref()).ok()
        };
        let daemon_status = try_local_daemon_onboarding_status(port);
        let daemon_reachable = daemon_status.is_some();
        let needs_onboarding = daemon_status
            .as_ref()
            .and_then(|s| s.get("needsOnboarding").or_else(|| s.get("needs_onboarding")))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(!data_dir.join(bob_node::onboarding::ONBOARDING_COMPLETED_FILE).is_file());
        let dual_qr_url = inv
            .as_ref()
            .map(bob_runtime::node_pairing::NodePairingInvitation::encode_web_pairing_url);
        let pairing_uri = inv
            .as_ref()
            .map(bob_runtime::node_pairing::NodePairingInvitation::encode_compact_qr_code);
        let onboarding_url = dual_qr_url
            .clone()
            .unwrap_or_else(|| format!("{access_url}/"));
        let receipt = serde_json::json!({
            "ok": true,
            "daemon_reachable": daemon_reachable,
            "needs_onboarding": needs_onboarding,
            "access_url": access_url,
            "onboarding_url": onboarding_url,
            "dual_qr_url": dual_qr_url,
            "pairing_uri": pairing_uri,
            "lan_url": doctor["lan_url"],
            "is_headless": doctor["is_headless"],
            "recommended_access": doctor["recommended_access"],
            "registered_agent": record["last_registered_agent"],
            "registered_workspace": record["last_registered_workspace"],
            "detected_agents": doctor["detected_agents"],
            "data_dir": data_dir.to_string_lossy(),
        });
        if json_output {
            println!("{}", serde_json::to_string_pretty(&receipt).unwrap_or_default());
        } else {
            println!("Bob Onboarding Ready");
            println!("  URL        : {}", receipt["onboarding_url"]);
            println!("  Agent      : {}", receipt["registered_agent"]);
            println!("  Workspace  : {}", receipt["registered_workspace"]);
        }
        return;
    }

    if let Some(idx) = args.iter().position(|a| a == "--set-provider-key") {
        let Some(provider_id) = args.get(idx + 1).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) else {
            eprintln!("--set-provider-key requires a provider id");
            std::process::exit(1);
        };
        let mut api_key = String::new();
        std::io::stdin()
            .take(4096)
            .read_to_string(&mut api_key)
            .expect("api key input unavailable");
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            eprintln!("API key stdin cannot be empty");
            std::process::exit(1);
        }
        std::fs::create_dir_all(&data_dir).expect("failed to create data_dir");
        let runtime = bob_runtime::ModelHubRuntime::with_file_vault(data_dir.clone())
            .expect("failed to open file vault");
        let mut app = bob_kernel::app::LocalApp::open(&data_dir.join("kernel.sqlite"))
            .expect("failed to open kernel sqlite");
        match runtime.set_provider_key(&mut app, &provider_id, Some(trimmed), false) {
            Ok(_) => println!("Provider key configured: {provider_id}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if args.iter().any(|a| a == "--set-pairing-password") {
        let mut password = String::new();
        std::io::stdin()
            .take(1025)
            .read_to_string(&mut password)
            .expect("password input unavailable");
        match bob_node::node_access::initialize(&data_dir, password.trim_end_matches(['\r', '\n']))
        {
            Ok(()) => println!("Node owner password configured"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if one_shot_pair {
        let port = if !bind_explicit && bob_node::node_access::enabled(Path::new(&data_dir)) {
            9527
        } else {
            parse_port(&bind_addr)
        };
        let pseudo_addr = format!("0.0.0.0:{port}").parse().ok();
        let resolved_url = resolve_public_url(public_url.as_deref(), pseudo_addr);
        let inv_res = if bob_node::node_access::enabled(Path::new(&data_dir)) {
            issue_node_access_cli_pairing(&data_dir, &resolved_url, node_label.as_deref())
        } else if let Some(live_inv) =
            try_local_daemon_qr_create(port, &resolved_url, node_label.as_deref())
        {
            Ok(live_inv)
        } else {
            issue_offline_online_pairing(&data_dir, &resolved_url, node_label.as_deref())
        };
        match inv_res {
            Ok(inv) => {
                print_invitation_banner(&inv, print_qr, None, None);
                return;
            }
            Err(err) => {
                eprintln!("failed to create pairing invitation: {err}");
                std::process::exit(1);
            }
        }
    }

    let config = BobNodeConfig {
        bind_addr: bind_addr.clone(),
        data_dir: data_dir.clone(),
        static_dir: static_dir.clone(),
        legacy_db_path: legacy_db_path.clone(),
    };

    bob_runtime::tool_inventory::start_monitor(data_dir.clone());
    bob_node::start_tool_policy_sync(data_dir.clone());
    let server = spawn_node_server(config).expect("failed to start bob-node server");
    if !bob_node::node_access::enabled(&data_dir) {
        if let Some(reg_path) = bob_runtime::project_registry::discover_registry_path() {
            let _ = server.sync_project_registry(&reg_path);
        }
    }
    println!(
        "bob-node listening on http://{} (data_dir: {:?}, static_dir: {:?}, legacy_db: {:?})",
        server.local_addr, data_dir, static_dir, legacy_db_path
    );

    if bob_node::node_access::enabled(&data_dir) {
        if let Ok(inv) = server.issue_node_access_startup_pairing(
            public_url.as_deref(),
            node_label.as_deref(),
        ) {
            print_invitation_banner(&inv, print_qr, None, Some("Auth mode: owner_password + QR invitation"));
        }
    } else {
        let boot_code = server.bootstrap_pairing_code();
        if let Ok(inv) =
            server.issue_startup_pairing(public_url.as_deref(), node_label.as_deref())
        {
            print_invitation_banner(&inv, print_qr, boot_code.as_deref(), None);
        }
    }

    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_report_and_agent_onboard_record_roundtrip() {
        let tmp = std::env::temp_dir().join(format!(
            "bob-node-doctor-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::create_dir_all(&tmp);
        let report = build_doctor_report("127.0.0.1:0", &tmp);
        assert_eq!(report["ok"], serde_json::json!(true));
        assert!(report["detected_agents"].is_array());
        assert!(report["detected_transports"].is_array());

        let rec = persist_agent_onboard_record(&tmp, Some("DSH"), Some(&tmp))
            .expect("persist onboard record");
        assert_eq!(rec["last_registered_agent"], serde_json::json!("dsh"));
        assert!(rec["workspaces"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dual_web_pairing_url_decodes_cleanly() {
        let inv = bob_runtime::node_pairing::NodePairingInvitation {
            v: 1,
            role: "web_host".to_owned(),
            node_id: "node-demo".to_owned(),
            label: "Demo Hub".to_owned(),
            base_url: "https://demo.trycloudflare.com".to_owned(),
            pairing_id: "qr_test_1".to_owned(),
            user_code: "AbCd1234EfGh5678".to_owned(),
            expires_at: 9_999_999_999_000,
            harnesses: vec!["codex".to_owned()],
        };
        let url = inv.encode_web_pairing_url();
        assert!(url.starts_with("https://demo.trycloudflare.com/#pair="));
        let decoded = bob_runtime::node_pairing::NodePairingInvitation::decode_qr_code(
            &url,
            1_000,
        )
        .expect("decode dual web pairing url");
        assert_eq!(decoded.base_url, "https://demo.trycloudflare.com");
        assert_eq!(decoded.pairing_id, "qr_test_1");
        assert_eq!(decoded.user_code, "AbCd1234EfGh5678");
        assert_eq!(decoded.role, "web_host");
    }
}
