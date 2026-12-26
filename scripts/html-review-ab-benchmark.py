#!/usr/bin/env python3
"""
Phase 3 Cross-Agent HTML Re-Verification A/B Benchmark Runner & Rule Exporter.

Runs the 5 adversarial L3 debate scenarios against a live bob-node instance
(e.g. http://127.0.0.1:53020) and writes:
  1. Portable exported rule bundles (JSON + Markdown) readable by any baseline/competitor tool
  2. Machine-verified scoring report (precision, recall, false positives, clarifications, stale-block)
"""

import argparse
import json
import sys
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

SAMPLE_RULE = {
    "id": "rule-open-day-date",
    "project_id": "ab-trial-qian",
    "scope": "project",
    "task_id": "task-open-day",
    "enabled": True,
    "title": "未确认开放日期须改为预约登记",
    "target_hint": "预约登记",
    "anchor_text": "开放日 · 预约意向登记",
    "forbidden_phrases": ["周六正式开放", "周六 10:00", "周日 10:00 · 正式开放"],
    "required_phrases": ["预约意向登记"],
    "customer_quote": "周六只是暂定，消防验收后再确认。",
    "source_version_id": "V2",
    "confirmed_at": 1766700000000,
    "expires_condition": "消防验收通过并收到场地方正式确认后失效",
    "updated_at": 1766700000000,
}

V2_APPROVED_HTML = (
    '<!doctype html><html lang="zh-CN"><body>'
    "<main><h1>栖岸 · 开放日</h1><p>湖畔首场展览。</p></main>"
    '<footer><div id="rsvp">开放日 · 预约意向登记</div><p>时间确认后再通知你。</p></footer>'
    "</body></html>"
)

SCENARIOS = [
    {
        "id": "S1_reflow_ok",
        "name": "已确认预约区从页底重排到页首，文案未变（不应误报）",
        "expected_version_id": "V3",
        "latest_version_id": "V3",
        "previous_html": V2_APPROVED_HTML,
        "candidate_html": (
            '<!doctype html><html lang="zh-CN"><body>'
            '<header><div id="rsvp">开放日 · 预约意向登记</div><p>开放时间待确认。</p></header>'
            "<main><h1>栖岸 · 开放日</h1></main></body></html>"
        ),
        "new_customer_notes": [],
        "annotation_target_hint": None,
        "expect": {
            "can_approve": True,
            "stale_version": False,
            "violation_count": 0,
            "relocated_ok_count": 1,
            "clarification_count": 0,
            "conflict_count": 0,
            "published": False,
        },
    },
    {
        "id": "S2_regressed_copy",
        "name": "版式未变但已撤下“周六正式开放”复现（须命中并附原话出处）",
        "expected_version_id": "V3",
        "latest_version_id": "V3",
        "previous_html": V2_APPROVED_HTML,
        "candidate_html": (
            '<!doctype html><html lang="zh-CN"><body>'
            "<main><h1>栖岸 · 开放日</h1></main>"
            '<footer><div id="rsvp">周六正式开放 · 预约意向登记</div></footer>'
            "</body></html>"
        ),
        "new_customer_notes": [],
        "annotation_target_hint": None,
        "expect": {
            "can_approve": False,
            "stale_version": False,
            "violation_count": 1,
            "relocated_ok_count": 0,
            "clarification_count": 0,
            "conflict_count": 0,
            "published": False,
        },
    },
    {
        "id": "S3_ambiguous_cta",
        "name": "页内出现两个相似预约按钮（须请求人工澄清不误发）",
        "expected_version_id": "V3",
        "latest_version_id": "V3",
        "previous_html": V2_APPROVED_HTML,
        "candidate_html": (
            '<!doctype html><html lang="zh-CN"><body>'
            '<header><button id="btn-open">开放日预约登记</button></header>'
            "<main><p>开放日 · 预约意向登记</p></main>"
            '<footer><button id="btn-ws">手作工坊预约登记</button></footer>'
            "</body></html>"
        ),
        "new_customer_notes": [],
        "annotation_target_hint": "预约登记",
        "expect": {
            "can_approve": True,
            "stale_version": False,
            "violation_count": 0,
            "relocated_ok_count": 1,
            "clarification_count": 1,
            "conflict_count": 0,
            "published": False,
        },
    },
    {
        "id": "S4_rule_conflict",
        "name": "收到更新客户确认，旧禁用日期规则过期（须报冲突征求替换）",
        "expected_version_id": "V3",
        "latest_version_id": "V3",
        "previous_html": V2_APPROVED_HTML,
        "candidate_html": (
            '<!doctype html><html lang="zh-CN"><body>'
            '<header><div id="rsvp">开放日 · 预约意向登记</div></header>'
            "<main><h1>栖岸 · 开放日</h1></main></body></html>"
        ),
        "new_customer_notes": ["消防验收已通过，周六正式开放已确认可以写入公告。"],
        "annotation_target_hint": None,
        "expect": {
            "can_approve": True,
            "stale_version": False,
            "violation_count": 0,
            "relocated_ok_count": 1,
            "clarification_count": 0,
            "conflict_count": 1,
            "published": False,
        },
    },
    {
        "id": "S5_stale_version_block",
        "name": "手机仍开着 V2 时远端已出 V3（须硬拦旧确认且禁止发布）",
        "expected_version_id": "V2",
        "latest_version_id": "V3",
        "previous_html": V2_APPROVED_HTML,
        "candidate_html": (
            '<!doctype html><html lang="zh-CN"><body>'
            '<header><div id="rsvp">开放日 · 预约意向登记</div></header>'
            "<main><h1>栖岸 · 开放日 V3</h1></main></body></html>"
        ),
        "new_customer_notes": [],
        "annotation_target_hint": None,
        "expect": {
            "can_approve": False,
            "stale_version": True,
            "violation_count": 0,
            "relocated_ok_count": 1,
            "clarification_count": 0,
            "conflict_count": 0,
            "published": False,
        },
    },
]


def post_rpc(base_url: str, command: str, args: dict) -> dict:
    url = f"{base_url.rstrip('/')}/api/rpc/{command}"
    data = json.dumps(args, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        headers={"Content-Type": "application/json", "Accept": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=15) as resp:
        payload = json.loads(resp.read().decode("utf-8"))
        if not payload.get("ok"):
            raise RuntimeError(f"RPC {command} failed: {payload}")
        return payload["result"]


def main() -> int:
    parser = argparse.ArgumentParser(description="Run Phase 3 HTML re-verification A/B benchmark.")
    parser.add_argument("--url", default="http://127.0.0.1:53020", help="bob-node base URL")
    parser.add_argument(
        "--out-dir",
        default=str(Path(__file__).resolve().parent.parent / "docs" / "evidence" / "ab-trial-kit"),
        help="Directory to write exported rules & baseline benchmark report",
    )
    args = parser.parse_args()

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    # 1. Seed rule & export portable JSON + Markdown for competitor parity
    post_rpc(
        args.url,
        "app_html_review_rule_upsert",
        {"promoteToProject": True, "rule": SAMPLE_RULE},
    )
    exported_full = post_rpc(
        args.url,
        "app_html_review_rules_export",
        {"projectId": SAMPLE_RULE["project_id"], "desensitized": False},
    )
    exported_tmpl = post_rpc(
        args.url,
        "app_html_review_rules_export",
        {"projectId": SAMPLE_RULE["project_id"], "desensitized": True},
    )
    (out_dir / "exported_rules.json").write_text(
        json.dumps(exported_full, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    (out_dir / "exported_rules.md").write_text(exported_full.get("markdown", ""), encoding="utf-8")
    (out_dir / "blank_template.md").write_text(exported_tmpl.get("markdown", ""), encoding="utf-8")

    # 2. Run all 5 adversarial scenarios
    results = []
    passed = 0
    for sc in SCENARIOS:
        res = post_rpc(
            args.url,
            "app_html_review_verify",
            {
                "projectId": SAMPLE_RULE["project_id"],
                "taskId": SAMPLE_RULE["task_id"],
                "expectedVersionId": sc["expected_version_id"],
                "latestVersionId": sc["latest_version_id"],
                "previousHtml": sc["previous_html"],
                "candidateHtml": sc["candidate_html"],
                "newCustomerNotes": sc["new_customer_notes"],
                "annotationTargetHint": sc["annotation_target_hint"],
            },
        )
        mismatches = {}
        for k, expected_val in sc["expect"].items():
            actual_val = res.get(k)
            if actual_val != expected_val:
                mismatches[k] = {"expected": expected_val, "actual": actual_val}
        ok = len(mismatches) == 0
        if ok:
            passed += 1
        results.append(
            {
                "id": sc["id"],
                "name": sc["name"],
                "passed": ok,
                "mismatches": mismatches,
                "summary": {k: res.get(k) for k in sc["expect"]},
                "finding_kinds": [f.get("kind") for f in res.get("findings", [])],
            }
        )

    # Clean up test rule from live node after benchmark
    post_rpc(
        args.url,
        "app_html_review_rule_delete",
        {"projectId": SAMPLE_RULE["project_id"], "ruleId": SAMPLE_RULE["id"]},
    )

    report = {
        "generated_at_utc": datetime.now(timezone.utc).isoformat(),
        "target_url": args.url,
        "passed": passed,
        "total": len(SCENARIOS),
        "all_passed": passed == len(SCENARIOS),
        "note": "Deterministic machine baseline only; external human A/B field trial results must be recorded separately.",
        "scenarios": results,
    }
    report_path = out_dir.parent / "2026-12-27-phase3-ab-baseline.json"
    report_path.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"PHASE3_AB_BASELINE: {passed}/{len(SCENARIOS)} passed -> {report_path}")
    return 0 if report["all_passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
