use super::{checks, is_listing, limits, Draft};

// Keep the full product and facts in the body. Prefer a short title over
// clipping a model number or changing the meaning of a product claim.
fn heading(name: &str, suffix: &str, max: usize) -> String {
    let full = format!("{name}{suffix}");
    if full.chars().count() <= max {
        full
    } else if name.chars().count() <= max {
        name.to_owned()
    } else {
        format!("{}…", name.chars().take(max - 1).collect::<String>())
    }
}

fn price(cents: i64) -> String {
    match cents {
        ..=0 => String::new(),
        n if n % 100 == 0 => (n / 100).to_string(),
        n => format!("{}.{:02}", n / 100, n % 100),
    }
}

fn sentence(text: &str) -> String {
    if text.is_empty() || text.ends_with(['。', '！', '？', '!', '?', '.', '…']) {
        text.to_owned()
    } else {
        format!("{text}。")
    }
}

fn block(parts: &[&str]) -> String {
    parts
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn x_post(name: &str, facts: &str, price: &str) -> Draft {
    let question = "Which detail would you like to see up close?";
    let mut asset =
        "准备一张全景和一张细节图，分别编写与画面相符的替代文字。只将正文用于短帖。".to_owned();
    let max = limits("X").1;
    let options = [
        block(&[name, facts, price, question]),
        block(&[name, facts, price]),
        block(&[name, facts]),
    ];
    let body = if let Some(post) = options
        .into_iter()
        .find(|post| checks::x_weight(post) <= max)
    {
        post
    } else {
        // Keep unabridged source material in the reviewable export. In particular
        // never publish a truncated qualification such as "only if ...".
        if !facts.is_empty() {
            asset.push_str(&format!("\n未放入短帖的特点原文，可另拟一帖。\n{facts}"));
        }
        if checks::x_weight(name) > max {
            asset.push_str(&format!("\n商品名过长，请核对并提供简称。\n{name}"));
            String::new() // Requires review, not a post for an unidentified item.
        } else {
            let shorter = block(&[name, price, question]);
            if checks::x_weight(&shorter) <= max {
                shorter
            } else {
                name.to_owned()
            }
        }
    };
    Draft {
        title: heading(name, " · A closer look", limits("X").0),
        kind: "短帖".to_owned(),
        body,
        asset,
    }
}

/// Prepare channel-specific copy. Missing optional fields never imply a price,
/// proof, customer experience, time of delivery or product specification.
pub fn generate(
    platform: &str,
    product: &str,
    selling_points: &str,
    audience: &str,
    price_cents: i64,
) -> Draft {
    let product = checks::single_line(product);
    let name = product.as_str();
    let points = checks::single_line(selling_points);
    let audience = checks::single_line(audience);
    let money = price(price_cents);
    let detail = sentence(&points);
    let price_cn = if money.is_empty() {
        String::new()
    } else {
        format!("参考价 ¥{money}")
    };
    let price_en = if money.is_empty() {
        String::new()
    } else {
        format!("Reference price · CNY {money}")
    };
    let max = limits(platform).0;
    let title = |suffix: &str| heading(name, suffix, max);
    let listing_title = || {
        let short = points.trim_end_matches(['。', '！', '？', '!', '?', '.']);
        let sku = format!("{name} {short}");
        if !short.is_empty() && sku.chars().count() <= max {
            sku
        } else {
            name.to_owned()
        }
    };
    let make = |kind: &str, title: String, body: String, asset: &str| Draft {
        kind: kind.into(),
        title,
        body,
        asset: asset.into(),
    };
    let mut draft = match platform {
        super::SIM_BLOG => make("选型指南", title("｜订阅前核对这三项"),
            block(&[super::DISCLOSURE, name, &detail, &price_cn,
                "先核对功能是否够用，再比较续费价格和退订条件。可以直接前往模拟厂商选购，也可以先查看售前问答。"]),
            "仅用原创素材，购买和售后由模拟厂商办理。"),
        "小红书" => {
            let intro = if audience.is_empty() {
                format!("挑{name}时，先把这三个问题存下来。")
            } else {
                format!("写给正在看{name}的{audience}。选之前，先问自己三个问题。")
            };
            make("图文笔记", title("｜入手前的三个问题"),
                block(&[&intro, &detail, &price_cn,
                    "① 日常用得多的场景是什么？\n② 图片里展示的和准备买的是同一款吗？\n③ 算上运费，到手一共多少钱？",
                    "你最想看哪一处细节？评论区点题。",
                    "#选购清单 #产品细节"]),
                "准备 4 张 3∶4 竖图。封面放商品全景，第二张放细节实拍，第三张展示已核实的规格，最后一张放选购清单。")
        }
        "抖音" => {
            let focus = if detail.is_empty() { "先看整体，再看局部。你最想放大看哪里？" } else { &detail };
            make("竖屏口播", title("，这个细节你会看吗？"),
                block(&[&format!("镜头拉近一点。今天看的是{name}。"), focus, &price_cn,
                    "换你来选，最想先确认什么？评论里留个问题。\n#看细节 #选购指南"]),
                "9∶16 竖屏。前 2 秒用细节特写，随后拉远展示全貌。口播配同步字幕，价格单独做字幕卡，未提供价格时省略。")
        }
        "哔哩哔哩" => make("横屏视频简介", title("｜实物和商品页怎么对照？"),
            block(&[&format!("这期聊{name}。一边看实物，一边对照商品说明，哪些问题能从镜头里找到答案？"),
                &detail,
                "章节导航\n01  从整体到局部，认清展示的款式\n02  对照商品页，哪些信息还要查资料\n03  选好规格后，核对包装清单与售后条件",
                "想补看哪个角度？欢迎带上时间点发弹幕。"]),
            "16∶9 横版视频。将实物和商品页同屏对照，遮挡个人资料。按成片标注三个章节时间，准备横版封面和字幕。"),
        "微博" => make("互动短帖", title("｜评论区征集"),
            block(&[&format!("#选购时你最在意什么# 今天聊{name}。"), &detail, &price_cn,
                "下一组图片，你想看哪种？\nA  自然光下的整体外观\nB  放大的局部细节\nC  包装里都有些什么",
                "评论里留个字母，也可以直接提问。"]),
            "准备 3 张方图，分别拍摄整体、局部和实际包装。角标依次用 A、B、C，核对包装与展示款的对应关系。"),
        "X" => x_post(name, &points, &price_en),
        "亚马逊" => make("商品详情与要点", name.to_owned(),
            block(&[&format!("商品名称　{name}"), &detail,
                "选购说明\n请核对所选型号与商品详情中的规格。如需确认包装内容或适配条件，请通过商品页面向卖家咨询。"]),
            "准备白底主图、细节图和包装清单。按目标站点及类目核实品牌、型号和必填属性，校对当地语言版本。"),
        "拼多多" => make("拼单商品详情", listing_title(),
            block(&[name, &detail,
                "拼单前先看这两项\n选好规格，再看每份包含的数量。多人一起买，请分别核对所选款式。",
                "拼单价格和配送费用以选定规格后的结算页为准。"]),
            "方形主图突出单品，每个在售规格单独配实拍。首屏标清每份件数，核对单买价与拼单价。"),
        "视频号" => make("竖屏讲解", title("，给家里人挑之前问一句"),
            block(&[&format!("给家里人挑{name}，先问一句，平时打算怎么用？"), &detail,
                "把整体和细节都给对方看一眼，问问还有哪儿想看清楚。", &price_cn,
                "正在一起挑的话，可以把这条视频转给对方，听听对方的想法。"]),
            "9∶16 竖屏 30 秒。真人提问开场，接手持实物慢镜头。字幕用大字，结尾留一帧选购问题。"),
        "微信公众号" => {
            let opening = if audience.is_empty() {
                format!("准备选购{name}？先写下自己常用的场景，再去查商品信息。")
            } else {
                format!("这篇写给正在挑选{name}的{audience}。")
            };
            make("公众号推文", title("怎么选？从一张需求清单开始"),
                block(&[&opening,
                    "一、写下使用场景\n谁来用？在哪里用？哪一项需求如果不能满足，就不会考虑？把答案按先后顺序写下来。",
                    &format!("二、对照商品信息\n{name}"), &detail, &price_cn,
                    "用清单对照商品页。如果还缺少关键数据，先请商家按具体型号提供资料。",
                    "三、确认这次买到的内容\n下单前逐项核对型号、包装明细、配送费用和退换条件。给别人代买时，也请对方确认所选规格。",
                    "还有哪些问题没问清？欢迎留言。"]),
                "准备横版封面和正文实拍。文末放一张可保存的需求清单，依次列出场景、型号、包装和费用。")
        }
        "快手" => make("实拍口播", title("，跟着镜头转一圈"),
            block(&[&format!("老铁们，今天看{name}。镜头不切，咱们换个角度接着看。"),
                &detail, &price_cn,
                "哪儿没看清楚？评论里说个位置，咱们照着拍。"]),
            "9∶16 竖屏一镜到底。实物正反面都入镜，近景停留几秒，保留现场原声并加口播字幕。"),
        "淘宝" => make("商品标题与详情", listing_title(),
            block(&[&format!("商品介绍｜{name}"), &detail,
                "选款提示\n选择具体规格后，核对对应图片和包装明细。购买多件时，请逐项确认购物车里的规格与件数。",
                "有具体使用需求？把需求和想选的款式发给店铺客服，确认后再拍。"]),
            "拍摄方形主图、竖版详情图与各规格对应图。首屏放全貌，第二屏展示已核实特点，核对款式名称。"),
        "京东" => make("商品详情与问答", name.to_owned(),
            block(&[&format!("商品概览\n商品名称　{name}"), &detail,
                "如何确认所选商品的规格？\n选定型号后，请对照当前商品的规格与包装信息。",
                "如何查看预计送达时间？\n选择具体规格和收货地区后，查看订单确认页的配送提示。"]),
            "准备商品主体图、细节图、规格参数表和包装清单。按型号复核属性，配送信息使用平台显示结果。"),
        "YouTube" => make("视频简介", title(" | A closer look before you buy"),
            block(&[&format!("Considering {name}? Start with the full view and zoom in on the details."),
                &points, &price_en,
                "In this video\n01  The product from several angles\n02  A closer look at the details\n03  What to check on the listing before ordering",
                "Which detail should we show next? Leave a question in the comments."]),
            "16∶9 横版视频和缩略图。拍摄多角度实物与规格页，核实字幕译文，按成片填写章节时间。"),
        "Instagram" => make("轮播帖", title(" · Swipe for details"),
            block(&[&format!("{name}, from the full frame to the finer details."),
                "01 / The full view\n02 / A different angle\n03 / Up close", &points,
                "Swipe back to your favorite shot. Which angle tells you the most?",
                "#ProductDetails #CloseUp #ProductPhotography"]),
            "4∶5 竖图 3 张。依次摆放全景、侧面和微距，保持光线与构图边距一致，首图留出标题空间。"),
        "TikTok" => make("短视频配文", title(" | Guess the close-up"),
            block(&["Can you guess what this is before the camera pulls back?",
                &format!("The reveal — {name}"), &points, "What gave it away?",
                "#GuessTheProduct #ProductReveal"]),
            "9∶16 竖屏 10 秒。前两秒只露局部，倒数后拉远展示全貌。产品名和特点在揭晓后显示。"),
        "1688" => make("批发商品与询盘", listing_title(),
            block(&[&format!("采购品名　{name}"), &detail,
                "询价请提供\n① 所需规格和采购件数\n② 收货地区和期望到货日\n③ 包装与开票要求",
                "起订量、阶梯单价、含税情况、运费与可发时间，请按本次采购需求逐项确认。"]),
            "准备实物图、规格对照表和整箱包装图。逐项核实起订量、阶梯价、装箱数和发货地。"),
        "Telegram" => make("频道消息", title(" · 新品信息"),
            block(&[name,&detail,&price_cn,"想了解选型和订购方式？欢迎在讨论区留言。"]),
            "频道封面或竖版短片。发出前核实价格和产品实拍授权。"),
        "Mastodon" => make("社区动态", title(" · 细节"),
            block(&[name,&detail,&price_cn,"你最关注哪项细节？ #产品设计"]),
            "提供一张产品图，附准确的无障碍文字说明。"),
        _ => make("", name.into(), points.clone(), ""),
    };
    if name.is_empty() {
        draft.title.clear();
    }
    if !audience.is_empty() {
        draft.asset.push_str(&format!("\n目标受众　{audience}"));
    }
    if is_listing(platform) && !price_cn.is_empty() {
        draft
            .asset
            .push_str(&format!("\n{price_cn}。按站点与规格单独核对报价。"));
    }
    draft
}
