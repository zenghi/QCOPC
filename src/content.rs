//! Local, deterministic marketing drafts. Asset notes are production instructions,
//! never proof that media exists. Checks are editorial hints, not platform approval.
use serde::{Deserialize, Serialize};

mod checks;
mod prices;
mod templates;

pub use self::checks::contains_private;
pub use self::prices::inspect_price;
pub use self::templates::generate;

// This channel is never included in a normal host's platform list.
pub const SIM_BLOG: &str = "模拟博客";
pub const DISCLOSURE: &str = "广告 · 本地演练，若通过推荐入口购买，我们可能获得佣金。";

pub const PLATFORMS: [&str; 18] = [
    "小红书",
    "抖音",
    "哔哩哔哩",
    "微博",
    "X",
    "亚马逊",
    "拼多多",
    "视频号",
    "微信公众号",
    "快手",
    "淘宝",
    "京东",
    "YouTube",
    "Instagram",
    "TikTok",
    "1688",
    "Telegram",
    "Mastodon",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Draft {
    pub title: String,
    pub body: String,
    pub asset: String,
    pub kind: String,
}

pub fn is_listing(platform: &str) -> bool {
    matches!(platform, "亚马逊" | "拼多多" | "淘宝" | "京东" | "1688")
}

// Local editorial budgets. On caption-only channels the title is an internal label.
// Actual limits may differ by region, account, product category and post type.
fn limits(platform: &str) -> (usize, usize) {
    match platform {
        "小红书" => (20, 1000),
        "抖音" => (30, 500),
        "哔哩哔哩" => (80, 2000),
        "微博" => (36, 500),
        "X" => (72, 280),
        "Telegram" => (80, 1024),
        "Mastodon" => (80, 500),
        "亚马逊" => (160, 2000),
        "拼多多" | "淘宝" => (30, 3000),
        "视频号" => (30, 500),
        "微信公众号" => (64, 10000),
        "快手" => (30, 500),
        "京东" => (60, 3000),
        "YouTube" => (100, 5000),
        "Instagram" => (68, 2200),
        "TikTok" => (72, 1000),
        "1688" => (48, 3000),
        _ => (60, 1000),
    }
}

/// Validate every exported field. Never include the matched secret in the report.
pub fn inspect(platform: &str, draft: &Draft) -> Vec<String> {
    let mut issues = Vec::new();
    if platform == SIM_BLOG {
        if !draft.body.starts_with(DISCLOSURE) {
            issues.push("模拟推广稿须保留开头的佣金披露".into());
        }
    } else if !PLATFORMS.contains(&platform) {
        issues.push("发布渠道未识别".into());
    }
    let (title_limit, body_limit) = limits(platform);
    let mut flags = checks::Flags::default();
    for (label, text, limit) in [
        ("标题", &draft.title, title_limit),
        ("正文", &draft.body, body_limit),
        ("素材要求", &draft.asset, 1500),
        ("内容类型", &draft.kind, 48),
    ] {
        if text.trim().is_empty() {
            issues.push(format!("{label}不能为空"));
        } else if label == "正文" && platform == "X" {
            if checks::x_weight(text) > body_limit {
                issues.push("X 正文超过 280 个加权字符，请精简或拆帖".into());
            }
        } else if text.chars().count() > limit {
            issues.push(format!("{label}超过 {limit} 字，请精简"));
        }
        flags.scan(text);
    }
    if draft.title.contains(['\n', '\r']) || draft.kind.contains(['\n', '\r']) {
        issues.push("标题和内容类型请各用一行".into());
    }
    flags.report(&mut issues);
    issues
}

/// The caller retains the original revision. Never truncate a claim or a price,
/// remove a secret or replace an unsupported assertion with a made-up fact.
pub fn repair(_platform: &str, draft: &Draft) -> Draft {
    let mut flags = checks::Flags::default();
    for text in [&draft.title, &draft.body, &draft.asset, &draft.kind] {
        flags.scan(text);
    }
    if flags.needs_review()
        || (!flags.formatting
            && !draft.title.contains(['\n', '\r'])
            && !draft.kind.contains(['\n', '\r']))
    {
        return draft.clone();
    }
    Draft {
        title: checks::single_line(&draft.title),
        body: checks::paragraphs(&draft.body),
        asset: checks::paragraphs(&draft.asset),
        kind: checks::single_line(&draft.kind),
    }
}

#[cfg(test)]
mod tests;
