// X charges most CJK characters twice. Count complex emoji conservatively
// and reserve at least 23 units for links, without a network lookup.
pub(super) fn x_weight(text: &str) -> usize {
    fn weight(c: char) -> usize {
        match c as u32 {
            0..=0x10ff | 0x2000..=0x200d | 0x2010..=0x201f | 0x2032..=0x2037 => 1,
            _ => 2,
        }
    }
    let mut result = 0;
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        let link = word.starts_with("https://") || word.starts_with("http://");
        let count = word.chars().map(weight).sum::<usize>();
        result += if link { count.max(23) } else { count };
        result += part[word.len()..].chars().map(weight).sum::<usize>();
    }
    result
}

#[derive(Default)]
pub(super) struct Flags {
    placeholder: bool,
    private: bool,
    internal: bool,
    claim: bool,
    control: bool,
    pub(super) formatting: bool,
}

fn has_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

pub(super) fn folded(ch: char) -> char {
    let ch = match ch {
        '！'..='～' => char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch),
        _ => ch,
    };
    ch.to_ascii_lowercase()
}

fn hidden(ch: char) -> bool {
    matches!(ch, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        || (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

fn private_number(text: &str) -> bool {
    // Include phone numbers split by spaces and hyphens, as well as long card
    // and ID numbers. Stop at punctuation so unrelated amounts don't combine.
    let mut digits = 0;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
            if digits >= 11 {
                return true;
            }
        } else if !matches!(ch, ' ' | '-' | '(' | ')' | '\t') {
            digits = 0;
        }
    }
    false
}

fn email(text: &str) -> bool {
    text.split(|ch: char| !(ch.is_ascii_alphanumeric() || ".+-_@".contains(ch)))
        .any(|part| {
            let Some((user, domain)) = part.split_once('@') else {
                return false;
            };
            !user.is_empty() && domain.trim_matches('.').contains('.')
        })
}

impl Flags {
    pub(super) fn scan(&mut self, raw: &str) {
        let lower: String = raw.chars().map(folded).collect();
        let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
        self.control |= raw.chars().any(hidden);
        self.placeholder |= has_any(
            &compact,
            &[
                "{{",
                "}}",
                "${",
                "___",
                "待填",
                "待定",
                "占位符",
                "此处插入",
                "待上传",
                "待提供",
                "待补充",
                "待完善",
                "待替换",
                "请填写",
                "此处填写",
                "你的产品名",
                "【商品名】",
                "【产品名】",
                "【价格】",
                "【卖点】",
                "【图片】",
                "[卖点]",
                "[图片]",
                "[商品名]",
                "[产品名]",
                "[价格]",
                "[填写",
                "【填写",
                "<商品",
                "<产品",
                "{产品",
                "{商品",
                "{价格",
                "{卖点",
                "[product",
                "{product",
                "{name}",
                "{title}",
                "{selling_points}",
                "{price}",
                "[insert",
                "loremipsum",
            ],
        ) || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| matches!(word, "todo" | "tbd" | "xxx" | "placeholder"));
        self.private |= private_number(&lower)
            || email(&lower)
            || has_any(
                &compact,
                &[
                    "密码",
                    "密钥",
                    "私钥",
                    "秘钥",
                    "口令",
                    "验证码",
                    "账号",
                    "银行卡",
                    "身份证",
                    "微信号",
                    "手机号",
                    "联系电话",
                    "收件人:",
                    "联系人:",
                    "电话号码",
                    "家庭住址",
                    "收货地址",
                    "联系方式:",
                    "客户电话",
                    "password",
                    "passwd",
                    "apikey",
                    "api_key",
                    "api-key",
                    "accesskey",
                    "access_key",
                    "access_token",
                    "accesstoken",
                    "authorization:",
                    "bearer",
                    "token=",
                    "token:",
                    "令牌:",
                    "私密凭证",
                    "access-token",
                    "refreshtoken",
                    "refresh_token",
                    "client_secret",
                    "secretkey",
                    "secret_key",
                    "secret=",
                    "privatekey",
                    "cookie:",
                    "cookie=",
                    "sessionid=",
                    "ghp_",
                    "github_pat_",
                ],
            )
            || lower
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
                .any(|token| token.starts_with("sk-") && token.len() > 8);
        self.internal |= has_any(
            &compact,
            &[
                "成本价",
                "成本为",
                "成本是",
                "成本=",
                "成本约",
                "单件成本",
                "内部底价",
                "内部价格",
                "毛利",
                "利润率",
                "净利润",
                "单件利润",
                "利润:",
                "利润为",
                "进货价",
                "采购价",
                "供货价",
                "出厂底价",
                "成本:",
                "成本¥",
                "成本￥",
                "unitcost",
                "profitmargin",
                "wholesalecost",
            ],
        ) || compact
            .split("成本")
            .skip(1)
            .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        self.claim |= has_any(
            &compact,
            &[
                "全网第一",
                "销量第一",
                "行业第一",
                "全国第一",
                "世界第一",
                "全网最低",
                "最低价",
                "史上最",
                "最佳",
                "顶级",
                "国家级",
                "最强",
                "最便宜",
                "绝对",
                "百分之百",
                "100%",
                "包治",
                "治愈",
                "根治",
                "药到病除",
                "立刻见效",
                "立即见效",
                "保证见效",
                "保证疗效",
                "彻底治好",
                "无任何风险",
                "零副作用",
                "保证有效",
                "永久有效",
                "零风险",
                "无副作用",
                "无效退款",
                "保证到货",
                "保证发货",
                "保证送达",
                "稳赚",
                "全网唯一",
                "永不失效",
                "guaranteed",
                "risk-free",
                "riskfree",
                "miraclecure",
                "lowestprice",
                "no.1",
                "numberone",
                "bestintheworld",
            ],
        );
        self.formatting |= raw != raw.trim()
            || raw.contains("\r\n\r\n\r\n")
            || raw.contains("\n\n\n")
            || raw.lines().any(|line| line.trim() != line)
            || raw.contains("   ");
    }

    pub(super) fn needs_review(&self) -> bool {
        self.placeholder || self.private || self.internal || self.claim || self.control
    }

    pub(super) fn report(&self, issues: &mut Vec<String>) {
        for (detected, note) in [
            (self.placeholder, "含占位内容，请补全真实信息"),
            (self.private, "可能含凭证或个人隐私，请人工复核"),
            (self.internal, "可能含内部成本或利润，请确认披露范围"),
            (self.claim, "可能含绝对化宣传或功效承诺，请核实依据"),
            (self.control, "含不可见控制字符，请人工复核"),
            (self.formatting, "有多余空白或空行，可整理排版"),
        ] {
            if detected {
                issues.push(note.into());
            }
        }
    }
}

pub(super) fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn paragraphs(text: &str) -> String {
    let mut lines = Vec::new();
    let mut blank = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            blank = !lines.is_empty();
        } else {
            if blank {
                lines.push(String::new());
                blank = false;
            }
            lines.push(single_line(line));
        }
    }
    lines.join("\n")
}

/// General writing may discuss operations and costs. Only the privacy and
/// hidden-control checks apply outside marketing copy.
pub fn contains_private(text: &str) -> bool {
    let mut flags = Flags::default();
    flags.scan(text);
    flags.private || flags.control
}
