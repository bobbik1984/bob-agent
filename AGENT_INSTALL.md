# AGENT_INSTALL.md — Machine-Readable Install & Self-Registration Protocol for AI Agents

> **Audience**: AI Coding / Desktop Agents (`WorkBuddy`, `DSH`, `Codex`, `Claude Code`, `Antigravity`, `OpenClaw`, `Pi`, etc.) when the user says something like **"帮我装一下这个"** or **"Install Bob here"**.
> **Core Principle**: Keep installation silent, non-interactive, zero-firewall, and safe. Hand the user a single clickable onboarding link (plus optional phone QR URL) in **at most 3 lines** — never dump walls of terminal logs or ask networking jargon questions up front.

---

## Hard Safety Rules (MUST OBEY)

1. **NEVER read, print, or transmit existing API keys, `.env` secrets, browser cookies, or SSH keys.**
2. **NEVER modify host Nginx / Apache / Caddy / firewall (`ufw`/`iptables`) or bind ports `80`/`443` without explicit user consent.**
3. **NEVER run interactive prompts (`y/n`, `sudo` password prompts) that block agent shells.**
4. **Default bind to `127.0.0.1:8787`** (loopback only). Only expose to phone/remote via Tailscale Serve or Cloudflare Quick Tunnel (`cloudflared`), never raw unencrypted public ports.

---

## 5-Step Deterministic Install Flow

### Step 1 — Obtain `bob-node` Single Binary + Static Web Bundle (Prefer Prebuilt, Zero Docker)

Prefer a native single binary over Docker on any host that already has user project folders or local AI CLIs (avoids Docker volume/port mapping friction).

1. Check if `bob-node` is already installed (`command -v bob-node`).
2. Otherwise check GitHub Releases (`https://github.com/bobbik1984/bob-agent/releases/latest`) for a prebuilt tarball (`bob-node-linux-x86_64.tar.gz`) containing `bob-node` + `web_dist/` and unpack to `$HOME/.local/share/bob-hub/`.
3. If no prebuilt binary matches the host OS/arch:
   - On a clean Linux server with Docker & no local project folders needed: use `deploy/docker-compose.yml` (`docker compose up -d --build`).
   - Or if Rust + pnpm are installed locally:
     ```bash
     pnpm --dir apps/bob-app install --frozen-lockfile && pnpm --dir apps/bob-app build
     cargo build --release -p bob-node
     ```

### Step 2 — Probe Environment (Zero Side Effects)

Run non-interactive diagnostics:

```bash
bob-node doctor --bind 127.0.0.1:8787 --data-dir "$HOME/.local/share/bob-hub/data" --json
```

Read the JSON fields:
- `is_headless`: `false` = user's desktop/laptop; `true` = remote/cloud VPS.
- `port_available`: if `false`, pick `8788` (or first free port).
- `recommended_access`: `"localhost"` | `"tailscale_serve"` | `"cloudflared_quick_tunnel"`.
- `detected_agents`: locally installed CLIs (`dsh`, `codex`, `claude`, `workbuddy`, etc.).

### Step 3 — Start `bob-node` in Background

Start `bob-node` bound strictly to `127.0.0.1:<PORT>` with `--static-dir <web_dist>` and `--data-dir "$HOME/.local/share/bob-hub/data"` (nohup / systemd user service / background daemon) and wait until `http://127.0.0.1:<PORT>/api/capabilities` returns HTTP `200`.

### Step 4 — Choose Access URL & Run Self-Registration (`onboard --json`)

Choose `--public-url` automatically based on `is_headless`:
- **Desktop (`is_headless == false`)**:
  - `PUBLIC_URL="http://127.0.0.1:<PORT>"`
- **Headless VPS (`is_headless == true`)**:
  - If `tailscale` is installed & logged in (`tailscale status` succeeds): enable `tailscale serve --bg http://127.0.0.1:<PORT>` and use its `https://<host>.ts.net` URL.
  - Otherwise, if `cloudflared` is available (or downloaded to `$HOME/.local/bin/cloudflared`): start `cloudflared tunnel --url http://127.0.0.1:<PORT>` in background, extract the generated `https://*.trycloudflare.com` URL (zero account, zero firewall ports).

Then run self-registration so **the current project directory and you (the installing Agent)** are automatically registered:

```bash
bob-node onboard \
  --agent "<your-agent-name: dsh|codex|claude|workbuddy|agy>" \
  --workspace "$PWD" \
  --bind "127.0.0.1:<PORT>" \
  --public-url "$PUBLIC_URL" \
  --data-dir "$HOME/.local/share/bob-hub/data" \
  --json
```

From the JSON receipt, read:
- `onboarding_url` / `dual_qr_url` (standard `http(s)://.../#pair=...` URL — works in **both** phone native camera for Web AND Bob App QR scanner!)
- If desktop (`is_headless == false`), attempt to open `onboarding_url` directly in the user's browser (`open` on macOS, `xdg-open` on desktop Linux, `start` on Windows).

### Step 5 — Concise 3-Line Handoff to the User

Reply to the user in **at most 3 clean lines** (in the user's language):
1. Confirm Bob is running and automatically linked to the current project (`registered_workspace`) and `<your-agent-name>`.
2. Provide the clickable `onboarding_url` (and mention that the same QR URL can be scanned directly with a phone camera — no app required — if on same Wi-Fi / tunnel).
3. Reassure the user: no firewall ports or existing web servers were modified, and no existing API keys were read.

---

## Optional Post-Install Collaboration Hook (Ask User First!)

After the user confirms Bob opened cleanly, you may offer ONE optional yes/no question:
> "Would you like me to add a 4-line note to this project's `AGENTS.md` so I automatically run Bob's HTML Review Guard before handing you revised web pages?"

Only write it if the user says yes.
