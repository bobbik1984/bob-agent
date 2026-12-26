#!/usr/bin/env python3
"""
BP6 Open-Source Readiness & De-Personalization Audit Script.

Scans production source trees (crates/, apps/bob-app/src/, deploy/) for:
  - Hardcoded personal domains or private host IPs
  - Hardcoded absolute host paths (Windows drive letters or personal Linux homes)
  - Potential credential/key patterns
  - Cargo & npm license metadata inventory
Outputs a reproducible Markdown report to docs/evidence/2026-12-27-bp6-audit.md.
"""

import json
import re
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCAN_DIRS = [
    ROOT / "crates",
    ROOT / "apps" / "bob-app" / "src",
    ROOT / "apps" / "bob-app" / "src-tauri" / "src",
    ROOT / "deploy",
]
SKIP_EXTS = {".png", ".jpg", ".jpeg", ".webp", ".ico", ".svg", ".woff", ".woff2", ".sqlite", ".db", ".lock"}
SKIP_DIR_PARTS = {"target", "node_modules", "dist", "gen", "tests", "__pycache__"}

PATTERNS = {
    "personal_domain_or_ip": re.compile(
        r"(?:bobbik\.org|bobbik1984|187\.124\.144\.87|89\.117\.22\.194|136\.87\.54\.63|82\.157\.186\.181)"
    ),
    "hardcoded_personal_path": re.compile(
        r"(?:C:\\Users\\xm_bo|D:\\work\\|D:\\OneDrive\\|/home/bobbik|/home/ubuntu/work)"
    ),
    "secret_token_pattern": re.compile(
        r"(?:sk-[A-Za-z0-9]{20,}|AIza[0-9A-Za-z_-]{30,}|ghp_[A-Za-z0-9]{30,}|-----BEGIN (?:RSA |EC )?PRIVATE KEY-----)"
    ),
}


def should_scan(path: Path) -> bool:
    if not path.is_file():
        return False
    if path.suffix.lower() in SKIP_EXTS:
        return False
    for part in path.parts:
        if part in SKIP_DIR_PARTS:
            return False
    return True


def collect_cargo_licenses() -> list[tuple[str, str]]:
    found = []
    for toml in sorted(ROOT.glob("crates/*/Cargo.toml")) + [ROOT / "Cargo.toml", ROOT / "apps/bob-app/src-tauri/Cargo.toml"]:
        if not toml.is_file():
            continue
        txt = toml.read_text(encoding="utf-8", errors="ignore")
        m_name = re.search(r'^name\s*=\s*"([^"]+)"', txt, re.M)
        m_lic = re.search(r'^license\s*=\s*"([^"]+)"', txt, re.M)
        name = m_name.group(1) if m_name else str(toml.relative_to(ROOT))
        lic = m_lic.group(1) if m_lic else "(unset)"
        found.append((name, lic))
    return found


def main() -> int:
    hits = {k: [] for k in PATTERNS}
    scanned_files = 0

    for base in SCAN_DIRS:
        if not base.exists():
            continue
        for f in sorted(base.rglob("*")):
            if not should_scan(f):
                continue
            scanned_files += 1
            try:
                lines = f.read_text(encoding="utf-8", errors="ignore").splitlines()
            except OSError:
                continue
            rel = f.relative_to(ROOT).as_posix()
            for lineno, line in enumerate(lines, 1):
                for key, rx in PATTERNS.items():
                    if rx.search(line):
                        snippet = line.strip()[:120]
                        hits[key].append((rel, lineno, snippet))

    pkg_json = ROOT / "apps" / "bob-app" / "package.json"
    npm_license = "(unset)"
    if pkg_json.is_file():
        pkg = json.loads(pkg_json.read_text(encoding="utf-8"))
        npm_license = pkg.get("license") or "(unset)"

    root_license_exists = (ROOT / "LICENSE").is_file()
    cargo_lics = collect_cargo_licenses()

    md = [
        "# BP6 Open-Source Readiness & De-Personalization Audit (2026-12-27)",
        "",
        f"- Generated UTC: `{datetime.now(timezone.utc).isoformat()}`",
        f"- Production source files scanned: `{scanned_files}` (excluding tests/dist/target/node_modules)",
        f"- Root `LICENSE` file present: `{root_license_exists}`",
        f"- `apps/bob-app/package.json` license: `{npm_license}`",
        "",
        "## 1. Security & De-Personalization Scan Summary",
        "",
        "| Check | Matches Found | Status |",
        "|---|---|---|",
        f"| Secret / Private Key Patterns | {len(hits['secret_token_pattern'])} | {'PASS' if len(hits['secret_token_pattern']) == 0 else 'ACTION REQUIRED'} |",
        f"| Personal Domains / Private IPs in Source | {len(hits['personal_domain_or_ip'])} | {'PASS' if len(hits['personal_domain_or_ip']) == 0 else 'NEEDS CONFIG INJECTION'} |",
        f"| Hardcoded Personal Host Paths | {len(hits['hardcoded_personal_path'])} | {'PASS' if len(hits['hardcoded_personal_path']) == 0 else 'NEEDS CLEANUP'} |",
        "",
        "## 2. Crate License Metadata",
        "",
        "| Crate | Declared License |",
        "|---|---|",
    ]
    for name, lic in cargo_lics:
        md.append(f"| `{name}` | `{lic}` |")

    for key, title in [
        ("secret_token_pattern", "3. Secret Pattern Hits"),
        ("personal_domain_or_ip", "4. Personal Domain / IP Hits (to externalize via env/config before public release)"),
        ("hardcoded_personal_path", "5. Hardcoded Personal Path Hits"),
    ]:
        md.extend(["", f"## {title}", ""])
        if not hits[key]:
            md.append("- None.")
        else:
            for rel, lineno, snippet in hits[key][:40]:
                safe_snip = snippet.replace("`", "'")
                md.append(f"- `{rel}:{lineno}` — `{safe_snip}`")
            if len(hits[key]) > 40:
                md.append(f"- ... and {len(hits[key]) - 40} more.")

    md.extend([
        "",
        "## 6. Brand & Naming Collision Check (2026-12-27)",
        "",
        "- **Confirmed collision**: `IBM Bob` (`ibm.com/products/ai-coding-agent`) is an active enterprise agentic AI SDLC platform (Bob Desktop / Bob IDE / Bob Shell / Bobalytics).",
        "- **Recommendation**: Keep internal assistant persona as `Bob`, but use a distinct public project/repository brand prefix for external launch (e.g. `<Distinct Brand> · Bob Workbench` or `<Distinct Brand> Review Guard`) after running target-market trademark screening.",
        "- **License recommendation**: Prefer **Apache-2.0** (explicit patent grant + permissive self-hosting & commercial plugin ecosystem); **MIT** as minimal alternative; **AGPL-3.0** only if network-service copyleft is required.",
        "",
    ])

    out_path = ROOT / "docs" / "evidence" / "2026-12-27-bp6-audit.md"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text("\n".join(md), encoding="utf-8")
    print(
        f"BP6_AUDIT_DONE: scanned={scanned_files}, secrets={len(hits['secret_token_pattern'])}, "
        f"personal_refs={len(hits['personal_domain_or_ip'])}, paths={len(hits['hardcoded_personal_path'])} -> {out_path}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
