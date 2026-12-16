use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// One matching user-manual section returned to the assistant chat path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualCitationHit {
    pub anchor: String,
    pub title: String,
    pub locale: String,
    pub excerpt: String,
}

#[derive(Debug, Clone)]
struct ManualSection {
    anchor: String,
    title: String,
    body: String,
    locale: &'static str,
}

#[derive(Debug)]
struct ManualCorpus {
    zh: Vec<ManualSection>,
    en: Vec<ManualSection>,
}

const MANUAL_ZH_FILE: &str = "user-manual.md";
const MANUAL_EN_FILE: &str = "user-manual.en.md";

const FALLBACK_ZH: &str = "# SimMock 用户手册\n\n## SimMock 用户手册（manual）\n\n支持 `${...}` 模板表达式、`${faker.*}` 12 语种假数据与 `$set`/`$if`/`$switch`/`$raw` JSON AST 指令。\n";
const FALLBACK_EN: &str = "# SimMock User Manual\n\n## SimMock User Manual (manual)\n\nSupports `${...}` template expressions, `${faker.*}` 12 locales, and `$set`/`$if`/`$switch`/`$raw` JSON AST directives.\n";

const SCORE_THRESHOLD: i32 = 10;
const MAX_HITS: usize = 3;

const TERM_GROUPS: &[&[&str]] = &[
    &["graphql", "graph ql", "gql", "graphql-mock"],
    &[
        "sse",
        "server-sent",
        "server sent",
        "event stream",
        "sse_events",
        "sse-mock",
        "事件流",
        "事件帧",
    ],
    &[
        "websocket",
        "websocket-mock",
        "ws_rules",
        "ws",
        "双向规则",
    ],
    &["grpc", "grpc-mock", "protobuf", "grpcurl"],
    &["faker", "假数据"],
    &[
        "pre_steps",
        "pre-steps",
        "pre steps",
        "prestep",
        "pre-steps_failed",
        "pre_steps_failed",
        "前置步骤",
        "前后置步骤",
    ],
    &[
        "数据银行",
        "data bank",
        "bank operation",
        "bank operations",
        "bank_op",
        "bank-operations",
        "sql",
    ],
    &[
        "模板",
        "template",
        "templates",
        "response_body",
        "response template",
        "模板语法",
    ],
    &["权限", "permission", "permissions", "rbac", "授权", "scope"],
    &[
        "日志",
        "log",
        "logs",
        "call log",
        "call logs",
        "调用日志",
        "排查",
    ],
];

const STOPWORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "to", "of", "in", "on", "for", "with", "is", "are", "be",
    "how", "what", "why", "when", "where", "which", "who", "can", "could", "do", "does", "did",
    "i", "you", "we", "me", "my", "your", "our", "it", "this", "that", "these", "those", "should",
    "would", "please", "tell", "about", "use", "using", "configure", "config",
];

fn manual_candidates(filename: &str) -> [PathBuf; 4] {
    [
        Path::new("/app/docs").join(filename),
        Path::new("docs").join(filename),
        Path::new("../docs").join(filename),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs").join(filename),
    ]
}

fn load_manual_text(filename: &str, fallback: &str) -> String {
    manual_candidates(filename)
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| fallback.to_string())
}

fn corpus() -> &'static ManualCorpus {
    static CORPUS: OnceLock<ManualCorpus> = OnceLock::new();
    CORPUS.get_or_init(|| {
        let zh_text = load_manual_text(MANUAL_ZH_FILE, FALLBACK_ZH);
        let en_text = load_manual_text(MANUAL_EN_FILE, FALLBACK_EN);
        ManualCorpus {
            zh: parse_sections(&zh_text, "zh"),
            en: parse_sections(&en_text, "en"),
        }
    })
}

fn is_anchor_candidate(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

fn split_heading_anchor(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    let Some(&last) = chars.last() else {
        return (String::new(), None);
    };
    if last == ')' || last == '）' {
        let open = if last == ')' { '(' } else { '（' };
        if let Some(open_idx) = chars.iter().rposition(|&ch| ch == open) {
            let inner: String = chars[open_idx + 1..chars.len() - 1].iter().copied().collect();
            let candidate = inner.trim();
            if is_anchor_candidate(candidate) {
                let title: String = chars[..open_idx].iter().copied().collect::<String>().trim().to_string();
                if !title.is_empty() {
                    return (title, Some(candidate.to_string()));
                }
            }
        }
    }
    (trimmed.to_string(), None)
}

fn sanitize_slug(title: &str, index: usize) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in title.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let slug = out.trim_matches('-').to_string();
    if slug.is_empty() {
        format!("section-{}", index + 1)
    } else {
        slug
    }
}

fn parse_sections(markdown: &str, locale: &'static str) -> Vec<ManualSection> {
    let mut sections = Vec::new();
    let mut heading: Option<(String, String)> = None;
    let mut body = String::new();
    let mut seen_anchors: HashSet<String> = HashSet::new();
    let mut section_index = 0usize;

    let flush = |sections: &mut Vec<ManualSection>,
                 heading: &mut Option<(String, String)>,
                 body: &mut String| {
        if let Some((anchor, title)) = heading.take() {
            sections.push(ManualSection {
                anchor,
                title,
                body: body.trim().to_string(),
                locale,
            });
        }
        body.clear();
    };

    for line in markdown.lines() {
        if let Some(raw) = line
            .strip_prefix("### ")
            .or_else(|| line.strip_prefix("## "))
        {
            flush(&mut sections, &mut heading, &mut body);
            let (title, explicit_anchor) = split_heading_anchor(raw.trim());
            let mut anchor = explicit_anchor.unwrap_or_else(|| sanitize_slug(&title, section_index));
            if !seen_anchors.insert(anchor.clone()) {
                anchor = format!("{}-{}", anchor, section_index + 1);
                seen_anchors.insert(anchor.clone());
            }
            section_index += 1;
            heading = Some((anchor, title));
        } else if line.starts_with("# ") {
            flush(&mut sections, &mut heading, &mut body);
        } else if heading.is_some() {
            body.push_str(line);
            body.push('\n');
        }
    }
    flush(&mut sections, &mut heading, &mut body);
    sections
}

fn contains_bounded(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    if !needle.is_ascii() {
        return haystack.contains(needle);
    }
    for (idx, _) in haystack.match_indices(needle) {
        let before = haystack[..idx].chars().next_back();
        let after = haystack[idx + needle.len()..].chars().next();
        let left_ok = before.is_none_or(|ch| !ch.is_ascii_alphanumeric());
        let right_ok = after.is_none_or(|ch| !ch.is_ascii_alphanumeric());
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

fn query_tokens(query_lower: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut current = String::new();
    let push = |current: &mut String, out: &mut BTreeSet<String>| {
        let token = current.trim().to_string();
        if token.len() >= 2 && !STOPWORDS.contains(&token.as_str()) {
            out.insert(token);
        }
        current.clear();
    };
    for ch in query_lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            push(&mut current, &mut out);
        }
    }
    push(&mut current, &mut out);
    out
}

fn query_bigrams(query_lower: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut run: Vec<char> = Vec::new();
    let flush = |run: &mut Vec<char>, out: &mut BTreeSet<String>| {
        if run.len() >= 2 {
            for window in run.windows(2) {
                out.insert(window.iter().copied().collect::<String>());
            }
        }
        run.clear();
    };
    for ch in query_lower.chars() {
        let is_cjk = ('\u{4E00}'..='\u{9FFF}').contains(&ch);
        if is_cjk {
            run.push(ch);
        } else {
            flush(&mut run, &mut out);
        }
    }
    flush(&mut run, &mut out);
    out
}

fn section_score(
    query_lower: &str,
    tokens: &BTreeSet<String>,
    bigrams: &BTreeSet<String>,
    title_lower: &str,
    body_lower: &str,
) -> i32 {
    let haystack = format!("{title_lower}\n{body_lower}");
    let mut score = 0_i32;

    for token in tokens {
        if contains_bounded(title_lower, token) {
            score += 30;
        } else if contains_bounded(&haystack, token) {
            score += 10;
        }
    }
    for bigram in bigrams {
        if title_lower.contains(bigram) {
            score += 12;
        } else if body_lower.contains(bigram) {
            score += 6;
        }
    }
    for group in TERM_GROUPS {
        if !group.iter().any(|alias| contains_bounded(query_lower, alias)) {
            continue;
        }
        if group.iter().any(|alias| contains_bounded(title_lower, alias)) {
            score += 30;
        } else if group.iter().any(|alias| contains_bounded(&haystack, alias)) {
            score += 20;
        }
    }
    if !query_lower.is_empty()
        && (title_lower.contains(query_lower) || body_lower.contains(query_lower))
    {
        score += 40;
    }
    score
}

fn build_excerpt(body: &str, tokens: &BTreeSet<String>, bigrams: &BTreeSet<String>) -> String {
    let collapsed: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return String::new();
    }
    let lower = collapsed.to_lowercase();
    let mut terms: Vec<&str> = tokens.iter().map(String::as_str).collect();
    terms.extend(bigrams.iter().map(String::as_str));
    let match_byte = terms
        .iter()
        .copied()
        .filter_map(|term| lower.find(term))
        .min();

    let chars: Vec<char> = collapsed.chars().collect();
    let total = chars.len();
    let window = 220usize;
    if total <= window {
        return collapsed;
    }
    let match_char = match_byte
        .filter(|idx| *idx <= collapsed.len() && collapsed.is_char_boundary(*idx))
        .map(|idx| collapsed[..idx].chars().count())
        .unwrap_or(0);
    let start = match_char.saturating_sub(60).min(total - window);
    let end = (start + window).min(total);
    let slice: String = chars[start..end].iter().copied().collect();
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&slice);
    if end < total {
        out.push('…');
    }
    out
}

/// Searches the bundled Chinese/English user manual for the most relevant sections.
///
/// Scoring is fully deterministic: keyword hits, Chinese bigrams, and a fixed
/// multi-protocol/feature synonym table. At most three hits above the relevance
/// threshold are returned, ordered by score descending and then document order.
#[must_use]
pub fn search_manual_sections(query: &str, locale: &str, top_k: usize) -> Vec<ManualCitationHit> {
    if top_k == 0 {
        return Vec::new();
    }
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return Vec::new();
    }
    let tokens = query_tokens(&query_lower);
    let bigrams = query_bigrams(&query_lower);
    if tokens.is_empty() && bigrams.is_empty() {
        return Vec::new();
    }

    let locale_key = if locale.trim().to_ascii_lowercase().starts_with("en") {
        "en"
    } else {
        "zh"
    };
    let sections = if locale_key == "en" {
        &corpus().en
    } else {
        &corpus().zh
    };

    let mut scored: Vec<(i32, usize, &ManualSection)> = sections
        .iter()
        .enumerate()
        .filter_map(|(idx, section)| {
            let title_lower =
                format!("{} {}", section.title.to_lowercase(), section.anchor.to_lowercase());
            let body_lower = section.body.to_lowercase();
            let score = section_score(
                &query_lower,
                &tokens,
                &bigrams,
                &title_lower,
                &body_lower,
            );
            (score >= SCORE_THRESHOLD).then_some((score, idx, section))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let limit = top_k.min(MAX_HITS);
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, section)| ManualCitationHit {
            anchor: section.anchor.clone(),
            title: section.title.clone(),
            locale: section.locale.to_string(),
            excerpt: build_excerpt(&section.body, &tokens, &bigrams),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_chinese_and_english_anchor_slugs() {
        let zh = parse_sections(
            "## 23. AI 助手（ai-assistant）\nintro\n### 23.2 授权边界（ai-assistant-scope）\n权限说明\n### 无锚点标题\n正文\n",
            "zh",
        );
        assert_eq!(zh.len(), 3);
        assert_eq!(zh[0].anchor, "ai-assistant");
        assert_eq!(zh[0].title, "23. AI 助手");
        assert_eq!(zh[1].anchor, "ai-assistant-scope");
        assert_eq!(zh[1].title, "23.2 授权边界");
        assert_eq!(zh[2].anchor, "section-3");
        assert_eq!(zh[2].title, "无锚点标题");

        let en = parse_sections(
            "## 23. AI assistant (ai-assistant)\nintro\n### 23.2 Authorization boundary (ai-assistant-scope)\nScope details\n### Security Notes\nBody\n",
            "en",
        );
        assert_eq!(en.len(), 3);
        assert_eq!(en[0].anchor, "ai-assistant");
        assert_eq!(en[0].title, "23. AI assistant");
        assert_eq!(en[1].anchor, "ai-assistant-scope");
        assert_eq!(en[1].title, "23.2 Authorization boundary");
        assert_eq!(en[2].anchor, "security-notes");
    }

    #[test]
    fn actual_manuals_parse_expected_section_titles() {
        let corpus = corpus();
        let zh_scope = corpus
            .zh
            .iter()
            .find(|s| s.anchor == "ai-assistant-scope")
            .expect("zh scope section");
        assert_eq!(zh_scope.title, "23.2 授权边界");
        let en_scope = corpus
            .en
            .iter()
            .find(|s| s.anchor == "ai-assistant-scope")
            .expect("en scope section");
        assert_eq!(en_scope.title, "23.2 Authorization boundary");
    }

    #[test]
    fn searches_chinese_and_english_sections_with_terms() {
        let zh_hits = search_manual_sections("SSE 事件流模板怎么写", "zh-CN", 5);
        assert!(!zh_hits.is_empty());
        assert!(zh_hits.len() <= 3);
        assert!(zh_hits.iter().any(|hit| hit.anchor == "sse-mock"));
        assert!(zh_hits
            .iter()
            .all(|hit| hit.locale == "zh" && !hit.excerpt.is_empty()));

        let zh_data_hits = search_manual_sections("数据银行前置步骤怎么配 SQL", "zh", 3);
        assert!(!zh_data_hits.is_empty());
        assert!(zh_data_hits
            .iter()
            .any(|hit| hit.anchor == "data-bank" || hit.anchor == "ai-assistant-capability"));

        let en_hits =
            search_manual_sections("How do I configure a websocket event stream", "en", 3);
        assert!(!en_hits.is_empty());
        assert!(en_hits.iter().all(|hit| hit.locale == "en"));
        assert!(en_hits.iter().all(|hit| corpus()
            .en
            .iter()
            .any(|section| section.anchor == hit.anchor)));

        assert!(search_manual_sections("zzzxxyyy irrelevant", "zh", 3).is_empty());
        assert!(search_manual_sections("   ", "zh", 3).is_empty());
    }
}
