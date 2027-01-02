//! BOB-D-020: Conversation-first follow-up noise filtering & natural auto-dismissal.
//!
//! Pure helpers shared across Clerk, Worker, Assistant routing, and Daily Triage:
//! 1. Separate immediate Bob execution directives from cross-time personal follow-ups.
//! 2. Auto-dismiss stale pending soft follow-up cards when the same conversation advances.
//! 3. Optimistically resolve unambiguous chat-originated todos on explicit close phrases.

use crate::tool_bus::{ActionRiskLevel, ApprovalStatus, PendingApprovalCard};
use bob_kernel::personal_ops::ScheduleItem;
use std::collections::HashSet;

const EXTERNAL_SIGNALS: [&str; 17] = [
    "提醒我",
    "记得",
    "别忘",
    "周五前",
    "明天前",
    "下周",
    "月底前",
    "发给",
    "发函",
    "邮件",
    "报价",
    "waiting for",
    "waiting on",
    "remind me",
    "follow up with",
    "follow-up with",
    "by ",
];

const BY_WEEKDAYS: [&str; 7] = [
    "by monday",
    "by tuesday",
    "by wednesday",
    "by thursday",
    "by friday",
    "by saturday",
    "by sunday",
];

const WAIT_TARGETS: [&str; 4] = ["确认", "回复", "审批", "报价"];

const DIRECT_PREFIXES: [&str; 2] = ["把", "将"];
const DIRECT_VERBS: [&str; 12] = [
    "放进", "放到", "放入", "置入", "插入", "做成", "生成", "导出", "改成", "换成", "整理成", "转成",
];

const CREATE_VERBS: [&str; 13] = [
    "生成", "制作", "做个", "做一个", "画", "绘制", "排版", "配文字", "配图", "渲染", "修改", "重构", "修复",
];
const DELIVERABLE_NOUNS: [&str; 13] = [
    "绘本", "图片", "插画", "网页", "html", "pdf", "ppt", "word", "excel", "文档", "页面", "代码", "图",
];

const DISMISS_SIGNALS: [&str; 18] = [
    "不用了",
    "不用提醒",
    "算了",
    "忽略",
    "取消",
    "搞定了",
    "做好了",
    "办好了",
    "已经完成",
    "完成了",
    "已经放",
    "已经改",
    "已经弄好",
    "先这样",
    "可以了",
    "never mind",
    "skip this",
    "already done",
];

const TODO_CLOSE_SIGNALS: [&str; 13] = [
    "帮我结掉",
    "结掉",
    "搞定了",
    "做好了",
    "办好了",
    "已经完成",
    "已完成",
    "不用做了",
    "先这样吧",
    "可以了",
    "already done",
    "mark done",
    "close todo",
];

const FILLER_TOKENS: [&str; 15] = [
    "项目", "方案", "工作", "事项", "一下", "请", "帮我", "确认", "确定", "the", "and", "for", "with", "this", "todo",
];

fn has_bounded_pair(haystack: &str, left: &[&str], right: &[&str], max_chars: usize) -> bool {
    for l in left {
        let mut offset = 0usize;
        while let Some(pos) = haystack[offset..].find(l) {
            let after = &haystack[offset + pos + l.len()..];
            let window: String = after.chars().take(max_chars + 16).collect();
            for r in right {
                if let Some(rpos) = window.find(r) {
                    if window[..rpos].chars().count() <= max_chars {
                        return true;
                    }
                }
            }
            let step = l.len().max(1);
            offset += pos + step;
        }
    }
    false
}

fn contains_external_followup_signal(lower: &str) -> bool {
    for sig in EXTERNAL_SIGNALS {
        if sig == "by " {
            if BY_WEEKDAYS.iter().any(|wd| lower.contains(wd)) {
                return true;
            }
            continue;
        }
        if lower.contains(sig) {
            return true;
        }
    }
    has_bounded_pair(lower, &["等"], &WAIT_TARGETS, 16)
}

/// True when the user utterance is an immediate in-chat directive for Bob rather than a personal follow-up.
pub fn is_immediate_bob_command(text: &str, title: &str) -> bool {
    let combined = format!("{}\n{}", title.trim(), text.trim()).trim().to_owned();
    if combined.is_empty() {
        return false;
    }
    let lower = combined.to_lowercase();
    if contains_external_followup_signal(&lower) {
        return false;
    }
    has_bounded_pair(&lower, &DIRECT_PREFIXES, &DIRECT_VERBS, 24)
        || has_bounded_pair(&lower, &CREATE_VERBS, &DELIVERABLE_NOUNS, 20)
}

fn is_han(ch: char) -> bool {
    matches!(ch as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

fn tokenize_text(input: &str) -> HashSet<String> {
    let lower = input.to_lowercase();
    let filler: HashSet<&str> = FILLER_TOKENS.into_iter().collect();
    let mut tokens = HashSet::new();
    let mut ascii_buf = String::new();
    let mut han_buf: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut HashSet<String>, f: &HashSet<&str>| {
        if buf.len() >= 2 && !f.contains(buf.as_str()) {
            out.insert(buf.clone());
        }
        buf.clear();
    };
    let flush_han = |buf: &mut Vec<char>, out: &mut HashSet<String>, f: &HashSet<&str>| {
        if buf.len() >= 2 {
            for i in 0..buf.len().saturating_sub(1) {
                let bi: String = buf[i..i + 2].iter().collect();
                if !f.contains(bi.as_str()) {
                    out.insert(bi);
                }
                if i + 3 <= buf.len() {
                    let tri: String = buf[i..i + 3].iter().collect();
                    if !f.contains(tri.as_str()) {
                        out.insert(tri);
                    }
                }
            }
        }
        buf.clear();
    };

    for ch in lower.chars() {
        if is_han(ch) {
            flush_ascii(&mut ascii_buf, &mut tokens, &filler);
            han_buf.push(ch);
        } else if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            flush_han(&mut han_buf, &mut tokens, &filler);
            ascii_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut tokens, &filler);
            flush_han(&mut han_buf, &mut tokens, &filler);
        }
    }
    flush_ascii(&mut ascii_buf, &mut tokens, &filler);
    flush_han(&mut han_buf, &mut tokens, &filler);
    tokens
}

/// Computes `(overlap_count, subject_match)` between conversation text and candidate text/title.
pub fn topic_overlap(context_text: &str, candidate_text: &str, candidate_title: &str) -> (usize, bool) {
    let ctx = context_text.trim();
    if ctx.is_empty() {
        return (0, false);
    }
    let ctx_tokens = tokenize_text(ctx);
    let cand_full = format!("{}\n{}", candidate_title.trim(), candidate_text.trim());
    let cand_tokens = tokenize_text(&cand_full);
    let overlap_count = ctx_tokens.iter().filter(|tok| cand_tokens.contains(*tok)).count();
    let title_clean = candidate_title.trim().to_lowercase();
    let subject_match = title_clean.chars().count() >= 2 && ctx.to_lowercase().contains(&title_clean);
    (overlap_count, subject_match)
}

pub fn is_explicit_dismiss_or_close(text: &str) -> bool {
    let lower = text.trim().to_lowercase();
    DISMISS_SIGNALS.iter().any(|sig| lower.contains(sig))
}

pub fn is_explicit_todo_close(text: &str) -> bool {
    let lower = text.trim().to_lowercase();
    TODO_CLOSE_SIGNALS.iter().any(|sig| lower.contains(sig))
}

/// Only soft review/suggestion cards can be auto-dismissed by chat flow; real Action Gates never are.
pub fn is_soft_followup_card(card: &PendingApprovalCard) -> bool {
    card.card.kind == "orchestration_review"
        || card.card.kind == "followup_suggestion"
        || card.tool_name == "soul_update"
        || matches!(
            card.card.risk_level,
            ActionRiskLevel::ReadOnly | ActionRiskLevel::PersonalWrite
        )
}

pub fn card_belongs_to_conversation(card: &PendingApprovalCard, conv_id: &str) -> bool {
    if conv_id.is_empty() {
        return false;
    }
    if card.args.get("conversation_id").and_then(|v| v.as_str()) == Some(conv_id) {
        return true;
    }
    if card
        .card
        .technical_detail
        .as_deref()
        .is_some_and(|d| d.contains(conv_id))
    {
        return true;
    }
    card.tool_name == "soul_update"
}

pub fn should_auto_dismiss_pending_card(
    card: &PendingApprovalCard,
    conv_id: &str,
    user_text: &str,
    unique_soft_in_conv: bool,
    now_ms: i64,
) -> Option<&'static str> {
    if card.status != ApprovalStatus::Pending || card.created_at > now_ms || !is_soft_followup_card(card) {
        return None;
    }
    let same_conv = card_belongs_to_conversation(card, conv_id);
    let fields_joined: String = card
        .card
        .fields
        .iter()
        .map(|f| f.value.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let cand_text = format!("{}\n{}", card.card.summary, fields_joined);
    let (overlap, subject_match) = topic_overlap(user_text, &cand_text, &card.card.title);
    let explicit_close = is_explicit_dismiss_or_close(user_text);

    if same_conv && (overlap >= 1 || subject_match) {
        return Some("chat_followup");
    }
    if same_conv && explicit_close && unique_soft_in_conv {
        return Some("chat_explicit_close");
    }
    if !same_conv && explicit_close && (overlap >= 2 || subject_match) {
        return Some("cross_chat_close");
    }
    None
}

/// Finds a single unambiguous open `todo` matching an explicit chat close phrase.
/// Never auto-closes `event` items (meetings) or ambiguous ties.
pub fn match_todos_for_chat_close(items: &[ScheduleItem], user_text: &str) -> Vec<(ScheduleItem, String)> {
    let trimmed = user_text.trim();
    if trimmed.is_empty() || !is_explicit_todo_close(trimmed) {
        return Vec::new();
    }
    let summary: String = trimmed.chars().take(160).collect();
    let mut scored: Vec<(usize, ScheduleItem)> = Vec::new();
    for item in items {
        if item.kind != "todo" || item.status != "scheduled" {
            continue;
        }
        let (overlap, subject_match) = topic_overlap(trimmed, &item.notes, &item.title);
        if overlap >= 2 || subject_match {
            let score = overlap + if subject_match { 4 } else { 0 };
            scored.push((score, item.clone()));
        }
    }
    if scored.is_empty() {
        return Vec::new();
    }
    if scored.len() == 1 {
        return vec![(scored.remove(0).1, summary)];
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    if scored[0].0 > scored[1].0 {
        vec![(scored.remove(0).1, summary)]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool_bus::{CardField, StructuredCard};
    use serde_json::json;

    fn sample_card(id: &str, kind: &str, risk: ActionRiskLevel, conv_id: &str, title: &str, summary: &str, created_at: i64) -> PendingApprovalCard {
        PendingApprovalCard {
            id: id.to_owned(),
            tool_name: "orchestration_review".to_owned(),
            args: json!({ "conversation_id": conv_id }),
            card: StructuredCard {
                id: id.to_owned(),
                kind: kind.to_owned(),
                icon: Some("spark".to_owned()),
                title: title.to_owned(),
                summary: summary.to_owned(),
                risk_level: risk,
                fields: vec![CardField { label: "Topic".to_owned(), value: summary.to_owned() }],
                items: Vec::new(),
                status: Some("pending".to_owned()),
                technical_detail: None,
            },
            created_at,
            expires_at: created_at + 600_000,
            status: ApprovalStatus::Pending,
            error_message: None,
        }
    }

    fn sample_todo(id: &str, kind: &str, title: &str, notes: &str) -> ScheduleItem {
        ScheduleItem {
            timing: Default::default(),
            id: id.to_owned(),
            project_id: None,
            task_id: None,
            origin_device_id: "local".to_owned(),
            title: title.to_owned(),
            kind: kind.to_owned(),
            start_at: 0,
            end_at: None,
            reminder_at: None,
            status: "scheduled".to_owned(),
            notes: notes.to_owned(),
            acceptance: "home".to_owned(),
            version: 1,
            created_at: 1000,
            updated_at: 1000,
        }
    }

    #[test]
    fn d1_filters_immediate_bob_commands_while_preserving_external_followups() {
        assert!(is_immediate_bob_command(
            "把这些新生成的图片放进绘本该放的地方去吧",
            "将新生成的绘本插画置入《解冻》正文对应页位",
        ));
        assert!(is_immediate_bob_command(
            "我想做一个绘本，有这么一些基础图片，我想为每张图片添加一些文字",
            "为绘本图片配文字并生成网页或PDF",
        ));
        assert!(!is_immediate_bob_command(
            "请周五前确认 A 区露台栏杆开启方向，供景观维护用",
            "",
        ));
        assert!(!is_immediate_bob_command(
            "Orchid is waiting for the new quotation",
            "Follow up Orchid quote",
        ));
        assert!(!is_immediate_bob_command(
            "把这些图片放进绘本，并提醒我明早发给编辑",
            "",
        ));
    }

    #[test]
    fn d2_auto_dismisses_soft_cards_only_and_guards_action_gates() {
        let soft = sample_card(
            "c1",
            "followup_suggestion",
            ActionRiskLevel::ReadOnly,
            "conv-1",
            "确认《解冻》绘本排版",
            "把《解冻》绘本第3页排版方案确认好",
            1000,
        );
        assert_eq!(
            should_auto_dismiss_pending_card(&soft, "conv-1", "顺便查下今天深圳天气", false, 2000),
            None
        );
        assert_eq!(
            should_auto_dismiss_pending_card(&soft, "conv-1", "《解冻》绘本按左图右文排版吧", false, 2000),
            Some("chat_followup")
        );
        assert_eq!(
            should_auto_dismiss_pending_card(&soft, "conv-1", "算了不用了", true, 2000),
            Some("chat_explicit_close")
        );

        let hard_gate = sample_card(
            "g1",
            "approval",
            ActionRiskLevel::SideEffect,
            "conv-1",
            "Write file",
            "把《解冻》文件写入硬盘",
            1000,
        );
        assert_eq!(
            should_auto_dismiss_pending_card(&hard_gate, "conv-1", "《解冻》文件算了", true, 2000),
            None
        );
    }

    #[test]
    fn d3_resolves_only_unambiguous_open_todos_and_never_meetings_or_ties() {
        let todo1 = sample_todo("t1", "todo", "《解冻》绘本配文字并导出PDF", "正文排版与配图");
        let meeting = sample_todo("m1", "event", "《解冻》绘本评审会", "会议讨论");
        let res = match_todos_for_chat_close(&[todo1.clone(), meeting], "《解冻》绘本导出PDF已经完成了，不用做了");
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].0.id, "t1");

        // Ambiguous ties must return empty
        let dup1 = sample_todo("a1", "todo", "检查露台栏杆", "");
        let dup2 = sample_todo("a2", "todo", "检查露台栏杆", "");
        assert!(match_todos_for_chat_close(&[dup1, dup2], "检查露台栏杆已经完成了").is_empty());
    }
}
