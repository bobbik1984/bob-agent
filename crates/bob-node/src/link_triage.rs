//! Multi-source link metadata & Quick Triage extractor for zero-friction universal drop.
//!
//! Supports YouTube (oEmbed + page metadata/captions), WeChat (`mp.weixin.qq.com`),
//! GitHub repositories/issues, and general news/web articles. Degrades honestly on
//! anti-bot/login walls without hallucinating unseen content.

use crate::NodeContext;
use bob_runtime::ModelHubRuntime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkTriageResult {
    pub url: String,
    pub domain: String,
    pub source_type: String, // "youtube" | "wechat" | "github" | "article"
    pub fetch_status: String, // "ok" | "partial" | "blocked" | "unreachable"
    pub title: String,
    pub author: Option<String>,
    pub published_at: Option<String>,
    pub duration_label: Option<String>,
    pub summary: String,
    pub key_points: Vec<String>,
    pub learning_mode: String, // "digest" | "hands_on" | "full_watch"
    pub recommendation: String, // "watch" | "read" | "skip"
    pub timestamps: Vec<String>,
    pub suggested_kind: String, // "todo" | "idea" | "read_later"
    pub suggested_project_id: Option<String>,
    pub suggested_project_title: Option<String>,
    pub tags: Vec<String>,
}

pub fn detect_link_source_type(url: &str) -> (&'static str, String) {
    let lower = url.trim().to_ascii_lowercase();
    let without_scheme = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    let host = without_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_owned();
    let kind = if host.contains("youtube.com") || host == "youtu.be" || host.contains("m.youtube.com") {
        "youtube"
    } else if host == "mp.weixin.qq.com" || host.ends_with(".weixin.qq.com") {
        "wechat"
    } else if host == "github.com" || host.ends_with(".github.com") {
        "github"
    } else {
        "article"
    };
    (kind, host)
}

fn curl_fetch_text(url: &str, max_bytes: usize, timeout_secs: u64) -> Result<String, String> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            &timeout_secs.to_string(),
            "--max-filesize",
            &max_bytes.to_string(),
            "-A",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
            "-H",
            "Accept-Language: zh-CN,zh;q=0.9,en;q=0.8",
            url,
        ])
        .output()
        .map_err(|e| format!("CURL_SPAWN_FAILED: {e}"))?;
    if !out.status.success() {
        return Err(format!("CURL_HTTP_FAILED: {:?}", out.status.code()));
    }
    let slice = if out.stdout.len() > max_bytes {
        &out.stdout[..max_bytes]
    } else {
        &out.stdout[..]
    };
    Ok(String::from_utf8_lossy(slice).into_owned())
}

fn decode_basic_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&#x27;", "'")
}

fn strip_html_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(4096));
    let mut in_tag = false;
    let mut prev_space = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            }
            c if !in_tag => {
                let ws = c.is_whitespace();
                if ws {
                    if !prev_space {
                        out.push(' ');
                        prev_space = true;
                    }
                } else {
                    out.push(c);
                    prev_space = false;
                }
            }
            _ => {}
        }
    }
    decode_basic_html_entities(out.trim())
}

fn extract_tag_inner(html: &str, tag: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let start = lower.find(&open)?;
    let gt = lower[start..].find('>')? + start + 1;
    let end = lower[gt..].find(&close)? + gt;
    let raw = strip_html_tags(&html[gt..end]);
    if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

fn extract_meta_content(html: &str, key: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let needle = key.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("<meta") {
        let start = search_from + rel;
        let end = match lower[start..].find('>') {
            Some(off) => start + off + 1,
            None => break,
        };
        let tag_lower = &lower[start..end];
        let tag_raw = &html[start..end];
        if tag_lower.contains(&format!("\"{needle}\""))
            || tag_lower.contains(&format!("'{needle}'"))
        {
            if let Some(c_pos) = tag_lower.find("content=") {
                let after = &tag_raw[c_pos + 8..];
                let quote = after.chars().next();
                if let Some(q @ ('"' | '\'')) = quote {
                    if let Some(end_q) = after[1..].find(q) {
                        let val = decode_basic_html_entities(after[1..1 + end_q].trim());
                        if !val.is_empty() {
                            return Some(val);
                        }
                    }
                }
            }
        }
        search_from = end;
    }
    None
}

fn extract_paragraph_snippets(html: &str, max_items: usize) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut snippets = Vec::new();
    let mut pos = 0usize;
    while snippets.len() < max_items {
        let Some(rel) = lower[pos..].find("<p") else {
            break;
        };
        let start = pos + rel;
        let Some(gt_rel) = lower[start..].find('>') else {
            break;
        };
        let content_start = start + gt_rel + 1;
        let Some(close_rel) = lower[content_start..].find("</p>") else {
            break;
        };
        let content_end = content_start + close_rel;
        let text = strip_html_tags(&html[content_start..content_end]);
        if text.chars().count() >= 18 {
            let trimmed: String = text.chars().take(180).collect();
            if !snippets.iter().any(|s: &String| s == &trimmed) {
                snippets.push(trimmed);
            }
        }
        pos = content_end + 4;
    }
    snippets
}

fn extract_youtube_duration_label(html: &str) -> Option<String> {
    let marker = "\"lengthSeconds\":\"";
    let start = html.find(marker)? + marker.len();
    let end = html[start..].find('"')? + start;
    let secs: u64 = html[start..end].parse().ok()?;
    if secs == 0 {
        return None;
    }
    let mins = secs / 60;
    let rem = secs % 60;
    if mins >= 60 {
        Some(format!("{}h {:02}m", mins / 60, mins % 60))
    } else {
        Some(format!("{mins}:{rem:02}"))
    }
}

fn is_blocked_html(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    lower.contains("环境异常")
        || lower.contains("verify you are human")
        || lower.contains("cf-turnstile")
        || lower.contains("captcha")
        || lower.contains("访问过于频繁")
        || lower.contains("完成验证后即可继续访问")
}

fn infer_suggested_kind(source_type: &str, note: &str, title: &str) -> &'static str {
    let combined = format!("{} {}", note, title).to_ascii_lowercase();
    let note_l = note.to_ascii_lowercase();
    let has_action = note_l.contains("待办")
        || note_l.contains("提醒")
        || note_l.contains("参考这个给")
        || note_l.contains("照这个")
        || note_l.contains("加上")
        || note_l.contains("实现")
        || note_l.contains("修复")
        || note_l.contains("做一下")
        || note_l.contains("todo")
        || note_l.contains("implement")
        || note_l.contains("build");
    if has_action {
        return "todo";
    }
    let has_idea = source_type == "github"
        || note_l.contains("灵感")
        || note_l.contains("想法")
        || note_l.contains("参考")
        || note_l.contains("架构")
        || note_l.contains("思路")
        || note_l.contains("idea")
        || combined.contains("agent")
        || combined.contains("workflow")
        || combined.contains("open source");
    if has_idea {
        "idea"
    } else {
        "read_later"
    }
}

fn match_project_hint(
    note: &str,
    title: &str,
    projects: &[Value],
) -> (Option<String>, Option<String>) {
    let hay = format!("{} {}", note, title).to_ascii_lowercase();
    let mut matches: Vec<(String, String)> = Vec::new();
    for p in projects {
        let id = p.get("id").and_then(Value::as_str).unwrap_or("").trim();
        let ptitle = p.get("title").and_then(Value::as_str).unwrap_or("").trim();
        if id.is_empty()
            || ptitle.is_empty()
            || id == "proj-default"
            || id.starts_with("__bob_")
            || id.starts_with("assistant:")
        {
            continue;
        }
        if hay.contains(&ptitle.to_ascii_lowercase()) {
            matches.push((id.to_owned(), ptitle.to_owned()));
        }
    }
    if matches.len() == 1 {
        (Some(matches[0].0.clone()), Some(matches[0].1.clone()))
    } else {
        (None, None)
    }
}

pub fn triage_url_deterministic(
    url: &str,
    note: &str,
    projects: &[Value],
    oembed_json: Option<&str>,
    page_html: Option<&str>,
) -> LinkTriageResult {
    let (source_type, domain) = detect_link_source_type(url);
    let mut title = String::new();
    let mut author: Option<String> = None;
    let mut published_at: Option<String> = None;
    let mut duration_label: Option<String> = None;
    let mut description = String::new();
    let mut snippets: Vec<String> = Vec::new();
    let mut fetch_status = "unreachable";

    if let Some(raw_oembed) = oembed_json {
        if let Ok(val) = serde_json::from_str::<Value>(raw_oembed) {
            if let Some(t) = val.get("title").and_then(Value::as_str).map(str::trim) {
                if !t.is_empty() {
                    title = t.to_owned();
                    fetch_status = "partial";
                }
            }
            if let Some(a) = val.get("author_name").and_then(Value::as_str).map(str::trim) {
                if !a.is_empty() {
                    author = Some(a.to_owned());
                }
            }
        }
    }

    if let Some(html) = page_html {
        if is_blocked_html(html) {
            fetch_status = if title.is_empty() { "blocked" } else { "partial" };
        } else {
            if title.is_empty() {
                title = extract_meta_content(html, "og:title")
                    .or_else(|| extract_meta_content(html, "twitter:title"))
                    .or_else(|| extract_tag_inner(html, "title"))
                    .unwrap_or_default();
            }
            if author.is_none() {
                author = extract_meta_content(html, "author")
                    .or_else(|| extract_meta_content(html, "article:author"));
            }
            published_at = extract_meta_content(html, "article:published_time")
                .or_else(|| extract_meta_content(html, "publishdate"))
                .or_else(|| extract_meta_content(html, "datePublished"));
            if source_type == "youtube" {
                duration_label = extract_youtube_duration_label(html);
            }
            description = extract_meta_content(html, "og:description")
                .or_else(|| extract_meta_content(html, "description"))
                .unwrap_or_default();
            snippets = extract_paragraph_snippets(html, 4);
            fetch_status = if !title.is_empty() || !description.is_empty() || !snippets.is_empty() {
                "ok"
            } else {
                "partial"
            };
        }
    }

    if title.is_empty() {
        title = if !note.trim().is_empty() {
            note.trim().chars().take(60).collect()
        } else {
            format!("{domain} 链接")
        };
    }

    let mut key_points: Vec<String> = Vec::new();
    if !note.trim().is_empty() {
        key_points.push(format!("你的附注：{}", note.trim()));
    }
    if !description.is_empty() {
        let short_desc: String = description.chars().take(160).collect();
        key_points.push(short_desc);
    }
    for s in snippets.into_iter().take(3) {
        if key_points.len() >= 4 {
            break;
        }
        if !key_points.iter().any(|k| k.contains(&s) || s.contains(k.as_str())) {
            key_points.push(s);
        }
    }
    if key_points.is_empty() {
        if fetch_status == "blocked" {
            key_points.push("目标站点存在访问验证/防抓限制，已保留原始链接与附注，未编造正文。".to_owned());
        } else {
            key_points.push(format!("已记录来自 {domain} 的链接，可随时回看原文。"));
        }
    }

    let summary = if !description.is_empty() {
        description.chars().take(180).collect()
    } else {
        key_points[0].clone()
    };

    let suggested_kind = infer_suggested_kind(source_type, note, &title).to_owned();
    let (suggested_project_id, suggested_project_title) = match_project_hint(note, &title, projects);
    let learning_mode = match source_type {
        "github" => "hands_on",
        "youtube" => "digest",
        _ => "digest",
    }
    .to_owned();
    let recommendation = if fetch_status == "blocked" || fetch_status == "unreachable" {
        "read"
    } else if source_type == "youtube" {
        if suggested_kind == "idea" || suggested_kind == "todo" {
            "watch"
        } else {
            "read"
        }
    } else {
        "read"
    }
    .to_owned();

    let mut tags = vec![source_type.to_owned()];
    if !domain.is_empty() {
        tags.push(domain.clone());
    }
    if let Some(ref pt) = suggested_project_title {
        tags.push(pt.clone());
    }

    LinkTriageResult {
        url: url.trim().to_owned(),
        domain,
        source_type: source_type.to_owned(),
        fetch_status: fetch_status.to_owned(),
        title,
        author,
        published_at,
        duration_label,
        summary,
        key_points,
        learning_mode,
        recommendation,
        timestamps: Vec::new(),
        suggested_kind,
        suggested_project_id,
        suggested_project_title,
        tags,
    }
}

pub fn handle_link_triage_rpc(
    state: &Arc<Mutex<NodeContext>>,
    args: &Value,
) -> Result<Value, &'static str> {
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .ok_or("INVALID_URL")?
        .to_owned();
    let note = args
        .get("note")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let projects = args
        .get("projects")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // Extract data_dir under lock and immediately release mutex before network / LLM I/O.
    let data_dir = {
        let guard = state.lock().map_err(|_| "LOCK_POISONED")?;
        guard.runtime.data_dir.clone()
    };

    let (source_type, _) = detect_link_source_type(&url);
    let oembed_json = if source_type == "youtube" {
        let encoded = url
            .replace('%', "%25")
            .replace('&', "%26")
            .replace('=', "%3D")
            .replace('?', "%3F")
            .replace(':', "%3A")
            .replace('/', "%2F");
        let oembed_url = format!("https://www.youtube.com/oembed?url={encoded}&format=json");
        curl_fetch_text(&oembed_url, 65_536, 5).ok()
    } else {
        None
    };

    let page_html = curl_fetch_text(&url, 262_144, 6).ok();
    let mut result = triage_url_deterministic(
        &url,
        &note,
        &projects,
        oembed_json.as_deref(),
        page_html.as_deref(),
    );

    // Optional Flash LLM enrichment when a direct Flash model key is configured and content was fetched.
    if result.fetch_status == "ok" || result.fetch_status == "partial" {
        if let Ok(rt) = ModelHubRuntime::with_file_vault(data_dir) {
            if let Ok(profile) = rt.resolve_role_profile("flash") {
                let prompt = format!(
                    "请对以下链接做极简速筛，只返回严格 JSON（不要 markdown 代码块）：\n\
                     {{\"summary\":\"一句话核心价值\",\"key_points\":[\"要点1\",\"要点2\",\"要点3\"],\"learning_mode\":\"digest|hands_on|full_watch\",\"recommendation\":\"watch|read|skip\",\"suggested_kind\":\"todo|idea|read_later\"}}\n\
                     链接类型：{}\n标题：{}\n用户附注：{}\n摘要与片段：{}",
                    result.source_type,
                    result.title,
                    note,
                    result.key_points.join(" | ")
                );
                if let Ok(raw_reply) = rt.invoke_direct_model(&profile, &[], &prompt) {
                    let cleaned = raw_reply
                        .trim()
                        .trim_start_matches("```json")
                        .trim_start_matches("```")
                        .trim_end_matches("```")
                        .trim();
                    if let Ok(parsed) = serde_json::from_str::<Value>(cleaned) {
                        if let Some(s) = parsed.get("summary").and_then(Value::as_str).map(str::trim) {
                            if !s.is_empty() {
                                result.summary = s.chars().take(200).collect();
                            }
                        }
                        if let Some(arr) = parsed.get("key_points").and_then(Value::as_array) {
                            let pts: Vec<String> = arr
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .take(5)
                                .map(str::to_owned)
                                .collect();
                            if !pts.is_empty() {
                                result.key_points = pts;
                            }
                        }
                        if let Some(lm) = parsed.get("learning_mode").and_then(Value::as_str) {
                            if matches!(lm, "digest" | "hands_on" | "full_watch") {
                                result.learning_mode = lm.to_owned();
                            }
                        }
                        if let Some(rec) = parsed.get("recommendation").and_then(Value::as_str) {
                            if matches!(rec, "watch" | "read" | "skip") {
                                result.recommendation = rec.to_owned();
                            }
                        }
                        if let Some(sk) = parsed.get("suggested_kind").and_then(Value::as_str) {
                            if matches!(sk, "todo" | "idea" | "read_later") {
                                result.suggested_kind = sk.to_owned();
                            }
                        }
                    }
                }
            }
        }
    }

    serde_json::to_value(result).map_err(|_| "SERIALIZE_FAILED")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_and_wechat_and_github_deterministic_triage_works() {
        let projects = vec![
            json!({ "id": "proj-bob", "title": "bob-agent" }),
            json!({ "id": "proj-mall", "title": "IndoorMap" }),
        ];

        // 1. YouTube oEmbed + duration metadata
        let yt = triage_url_deterministic(
            "https://www.youtube.com/watch?v=abc123",
            "参考这个给 bob-agent 加上语音派活",
            &projects,
            Some(r#"{"title":"Voice First Agent Workflows","author_name":"Builder Lab"}"#),
            Some(r#"<html><head><meta property="og:description" content="Hands-on guide to low latency voice dictation for personal agents."></head><body>"lengthSeconds":"742"</body></html>"#),
        );
        assert_eq!(yt.source_type, "youtube");
        assert_eq!(yt.title, "Voice First Agent Workflows");
        assert_eq!(yt.author.as_deref(), Some("Builder Lab"));
        assert_eq!(yt.duration_label.as_deref(), Some("12:22"));
        assert_eq!(yt.suggested_kind, "todo");
        assert_eq!(yt.suggested_project_id.as_deref(), Some("proj-bob"));

        // 2. WeChat anti-bot wall degrades honestly without hallucinating
        let wx = triage_url_deterministic(
            "https://mp.weixin.qq.com/s/test123",
            "周末看看这篇商业复盘",
            &projects,
            None,
            Some("<html><title>验证</title><body>当前环境异常，完成验证后即可继续访问</body></html>"),
        );
        assert_eq!(wx.source_type, "wechat");
        assert_eq!(wx.fetch_status, "blocked");
        assert!(wx.key_points.iter().any(|k| k.contains("周末看看这篇商业复盘")));

        // 3. GitHub repo defaults to dev idea
        let gh = triage_url_deterministic(
            "https://github.com/example/html-diff-guard",
            "",
            &projects,
            None,
            Some(r#"<html><head><meta property="og:title" content="example/html-diff-guard"><meta property="og:description" content="Semantic HTML layout reflow detector for client reviews."></head></html>"#),
        );
        assert_eq!(gh.source_type, "github");
        assert_eq!(gh.suggested_kind, "idea");
        assert_eq!(gh.learning_mode, "hands_on");
        assert_eq!(gh.title, "example/html-diff-guard");
    }
}
