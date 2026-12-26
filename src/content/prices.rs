use super::{checks, Draft};

/// Check explicit RMB amounts against the approved per-item price, in fen.
/// Multiple prices (including coupons or shipping fees) require review when
/// they differ. Never rewrite prices or echo the original input in diagnostics.
pub fn inspect_price(draft: &Draft, price_cents: i64) -> Vec<String> {
    let mut issues = Vec::new();
    for (label, text) in [
        ("标题", &draft.title),
        ("正文", &draft.body),
        ("素材要求", &draft.asset),
        ("内容类型", &draft.kind),
    ] {
        if conflicting_price(text, price_cents) {
            issues.push(format!(
                "{label}中有标价与商品售价不一致或金额格式异常，请核对"
            ));
        }
    }
    issues
}

fn prefix(text: &str) -> bool {
    let label = text.trim_end_matches(|ch: char| ch.is_whitespace() || ":=为是约".contains(ch));
    [
        "¥",
        "cny",
        "rmb",
        "人民币",
        "售价",
        "标价",
        "报价",
        "价格",
        "单价",
        "定价",
        "现价",
        "原价",
        "到手价",
        "参考价",
        "优惠价",
        "促销价",
        "活动价",
        "仅售",
    ]
    .iter()
    .any(|mark| label.ends_with(mark))
}

fn suffix(text: &str) -> bool {
    if let Some(rest) = text.strip_prefix('元') {
        // “元件” and “元素” often follow a quantity or a part number.
        return !rest.starts_with(['件', '素', '旦', '器', '音']);
    }
    if text.starts_with("块钱") {
        return true;
    }
    ["cny", "rmb", "人民币"].iter().any(|mark| {
        // In "A1 CNY 699" the currency belongs to the following number.
        text.strip_prefix(mark).is_some_and(|tail| {
            !tail
                .trim_start_matches(|ch: char| ch.is_whitespace() || ch == ':')
                .starts_with(|ch: char| ch.is_ascii_digit())
        })
    })
}

// Convert the entire amount or reject it. No floating point, rounding or
// unchecked arithmetic. Group separators are validated by the scanner.
fn fen(number: &str) -> Option<i64> {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let minor = match fraction.as_bytes() {
        [] => 0,
        [d] if d.is_ascii_digit() => i64::from(d - b'0') * 10,
        [a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
            i64::from(a - b'0') * 10 + i64::from(b - b'0')
        }
        _ => return None,
    };
    let major = whole
        .chars()
        .filter(|&c| c != ',')
        .try_fold(0i64, |n, ch| {
            n.checked_mul(10)?.checked_add(i64::from(ch.to_digit(10)?))
        })?;
    major.checked_mul(100)?.checked_add(minor)
}

fn conflicting_price(raw: &str, expected: i64) -> bool {
    let text: String = raw
        .chars()
        .map(|c| match c {
            '￥' => '¥',
            _ => checks::folded(c),
        })
        .collect();
    let digit = |c: char| c.is_ascii_digit();
    let mut cursor = 0;
    while let Some(offset) = text[cursor..].find(digit) {
        let mut start = cursor + offset;
        if text[..start].ends_with('.') {
            start -= 1;
        }
        let before = text[..start].trim_end();
        let negative = before.ends_with(['-', '−']);
        let marked = prefix(before.trim_end_matches(['-', '−', '+']));
        // Avoid treating the 1 in "A1，699元" as a thousands group.
        let allow_groups = marked || !before.ends_with(|c: char| c.is_ascii_alphabetic());
        let mut end = start;
        while let Some(&ch) = text.as_bytes().get(end) {
            let number_char = match ch {
                b'0'..=b'9' => true,
                b'.' => text[end + 1..].starts_with(digit),
                b',' if allow_groups => {
                    text[end + 1..]
                        .bytes()
                        .take(4)
                        .take_while(u8::is_ascii_digit)
                        .count()
                        == 3
                }
                _ => false,
            };
            if !number_char {
                break;
            }
            end += 1;
        }
        let after = text[end..].trim_start();
        // Never equate a range or a scaled amount to its first decimal token.
        let range = after
            .strip_prefix(['-', '~', '至', '–', '—'])
            .is_some_and(|rest| rest.trim_start().starts_with(digit));
        if after.starts_with("万元")
            || after.starts_with("千元")
            || (marked && range)
            || ((marked || suffix(after)) && (negative || fen(&text[start..end]) != Some(expected)))
        {
            return true;
        }
        cursor = end;
    }
    false
}
