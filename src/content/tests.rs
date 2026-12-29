use super::*;
use std::collections::HashSet;

fn demo(platform: &str) -> Draft {
    generate(
        platform,
        "A1 头戴式耳机",
        "雾银与岩黑两款配色",
        "日常通勤人群",
        69900,
    )
}

#[test]
fn platform_order_and_listing_group_are_stable() {
    assert_eq!(PLATFORMS.join("、"), "小红书、抖音、哔哩哔哩、微博、X、亚马逊、拼多多、视频号、微信公众号、快手、淘宝、京东、YouTube、Instagram、TikTok、1688、Telegram、Mastodon");
    let names: Vec<_> = PLATFORMS.into_iter().filter(|p| is_listing(p)).collect();
    assert_eq!(names, ["亚马逊", "拼多多", "淘宝", "京东", "1688"]);
    assert!(!is_listing("未接入"));
}

#[test]
fn demo_all_channels_pass_and_export_distinct_drafts() {
    let mut bodies = HashSet::new();
    let mut assets = HashSet::new();
    for platform in PLATFORMS {
        let draft = demo(platform);
        assert_eq!(
            inspect(platform, &draft),
            Vec::<String>::new(),
            "{platform}"
        );
        assert_eq!(repair(platform, &draft), draft, "{platform}");
        assert_eq!(demo(platform), draft);
        assert!(draft.body.contains("A1 头戴式耳机"));
        assert!(draft.body.contains("雾银与岩黑两款配色"));
        assert!(draft.asset.contains("日常通勤人群"));
        assert!(bodies.insert(draft.body.clone()));
        assert!(assets.insert(draft.asset.clone()));
        let encoded = serde_json::to_string(&draft).unwrap();
        assert_eq!(serde_json::from_str::<Draft>(&encoded).unwrap(), draft);
        if is_listing(platform) {
            assert!(!draft.body.contains("699"));
            assert!(draft.asset.contains("¥699"));
        }
    }
}

#[test]
fn optional_metadata_does_not_create_unknown_prices_or_features() {
    for platform in PLATFORMS {
        let draft = generate(platform, "便携台灯", "", "", 0);
        assert!(inspect(platform, &draft).is_empty(), "{platform}");
        let copy = format!("{} {} {}", draft.title, draft.body, draft.asset);
        for unsupported in [
            "CNY",
            "¥",
            "参考价",
            "折叠",
            "亲测",
            "已认证",
            "现货",
            "待填写",
        ] {
            assert!(!copy.contains(unsupported), "{platform}: {unsupported}");
        }
    }
    for (cents, value) in [
        (1, "0.01"),
        (105, "1.05"),
        (10050, "100.50"),
        (69900, "699"),
    ] {
        assert!(generate("X", "Lamp", "", "", cents)
            .body
            .contains(&format!("CNY {value}")));
        assert!(generate("小红书", "台灯", "", "", cents)
            .body
            .contains(&format!("¥{value}")));
    }
    assert!(!generate("X", "Lamp", "", "", -1).body.contains("CNY"));
}

#[test]
fn x_uses_weight_not_bytes_and_checks_an_edited_post() {
    let mut d = demo("X");
    for allowed in [
        "a".repeat(280),
        "好".repeat(140),
        "a中".repeat(93),
        "🔔".repeat(140),
    ] {
        d.body = allowed;
        assert!(inspect("X", &d).is_empty());
        d.body.push_str("xy");
        assert!(inspect("X", &d).iter().any(|s| s.contains("280")));
        assert_eq!(repair("X", &d), d);
    }
    assert_eq!(checks::x_weight("a 中！"), 6);
    assert_eq!(checks::x_weight("https://a.co b"), 25);
}

#[test]
fn x_preserves_whole_qualifications_when_copy_is_too_long() {
    let facts = format!("{}仅限指定型号", "细节说明".repeat(70));
    let d = generate("X", "折叠桌", &facts, "租房一族", 120000);
    assert!(checks::x_weight(&d.body) <= 280);
    assert!(inspect("X", &d).is_empty());
    assert!(!d.body.contains("细节说明"));
    assert!(d.asset.contains(&facts));
    let risk = generate("X", "折叠桌", &format!("{facts}，全网最低价"), "", 100);
    assert!(!inspect("X", &risk).is_empty());
    let huge = generate("X", &"超长名称".repeat(100), "", "", 0);
    assert!(checks::x_weight(&huge.body) <= 280);
    assert!(!inspect("X", &huge).is_empty());
}

#[test]
fn blank_unknown_or_oversized_input_requires_review() {
    assert!(!inspect("unknown", &demo("X")).is_empty());
    for platform in PLATFORMS {
        let d = generate(platform, "  ", "外壳", "", 0);
        assert!(!inspect(platform, &d).is_empty());
    }
    let mut d = demo("小红书");
    d.title = "长".repeat(21);
    d.body = "。".repeat(1001);
    d.asset = " ".into();
    d.kind.clear();
    let errors = inspect("小红书", &d).join(" ");
    for field in ["标题", "正文", "素材要求", "内容类型"] {
        assert!(errors.contains(field), "{field}");
    }
}

#[test]
fn quality_flags_protect_all_fields_without_echoing_or_removing_private_data() {
    for risk in [
        "密码 qwerty",
        "API_KEY=abc987",
        "Authorization: Bearer example",
        "sk-demo-0000",
        "138 0000 0000",
        "１３８００００００００",
        "客户 test@example.org",
        "进货价 9.00",
        "单件成本 300",
        "全网最低价",
        "百分之百有效",
        "100％治愈",
        "永久有效",
        "Guaranteed refund",
        "全 网 第 一",
        "TODO",
        "[商品名]",
        "{{name}}",
        "___",
        "标题\u{202e}反向",
        "隐藏\u{200b}字符",
    ] {
        for ix in 0..4 {
            let mut d = demo("微信公众号");
            let slot = match ix {
                0 => &mut d.body,
                1 => &mut d.title,
                2 => &mut d.kind,
                _ => &mut d.asset,
            };
            *slot = risk.into();
            let issues = inspect("微信公众号", &d);
            assert!(!issues.is_empty(), "not detected {risk}");
            assert!(!issues.join("").contains(risk));
            d.body.push_str("\n\n  ");
            assert_eq!(repair("微信公众号", &d), d);
        }
    }
}

#[test]
fn formatting_repair_is_idempotent_and_keeps_facts() {
    let mut d = demo("微博");
    d.title = "  A1\n耳机  ".into();
    d.body = "\n  参考价 ¥699.50   \r\n\r\n\r\n雾银   岩黑\n ".into();
    d.asset = "  备图\n\n\n确认规格  ".into();
    assert!(!inspect("微博", &d).is_empty());
    let fixed = repair("微博", &d);
    assert_eq!(fixed.title, "A1 耳机");
    assert_eq!(fixed.body, "参考价 ¥699.50\n\n雾银 岩黑");
    assert_eq!(fixed.asset, "备图\n\n确认规格");
    assert!(inspect("微博", &fixed).is_empty());
    assert_eq!(repair("微博", &fixed), fixed);
    assert_ne!(fixed.body, d.body);
}

#[test]
fn exported_audience_and_source_material_are_reviewed_too() {
    for platform in PLATFORMS {
        for (name, facts, audience) in [
            ("台灯", "产品特点待填写", "学生"),
            ("台灯", "成本是 18 元", "学生"),
            ("台灯", "可折叠", "客户电话 13800000000"),
            ("【产品名】", "可折叠", "学生"),
        ] {
            let draft = generate(platform, name, facts, audience, 8000);
            assert!(!inspect(platform, &draft).is_empty(), "{platform}");
            assert_eq!(repair(platform, &draft), draft);
        }
    }
}

#[test]
fn content_fits_normal_form_limits_with_multibyte_inputs() {
    let product = "便携灯具";
    let points = "多档亮度".repeat(50);
    let audience = "户外爱好者".repeat(10);
    for platform in PLATFORMS {
        let d = generate(platform, product, &points, &audience, 100_000_000);
        assert!(
            inspect(platform, &d).is_empty(),
            "{platform} {:?}",
            inspect(platform, &d)
        );
        assert!(d.body.contains(&points) || d.asset.contains(&points));
        assert_eq!(repair(platform, &d), d);
    }
}

#[test]
fn price_checks_accept_all_templates_and_ignore_specifications() {
    for platform in PLATFORMS {
        for amount in [1, 69900, 69901, 69950, 100_000_000] {
            let draft = generate(
                platform,
                "A1 头戴式耳机",
                "蓝牙 5.3，40 mm 单元，3.5mm 接口，2 种配色",
                "通勤人群",
                amount,
            );
            assert!(
                inspect_price(&draft, amount).is_empty(),
                "{platform} {amount}"
            );
        }
    }
}

#[test]
fn price_checks_use_exact_fen_for_mixed_width_and_mixed_case() {
    let mut draft = demo("微博");
    for (example, amount) in [
        ("¥699，另有 2 款", 69900),
        ("￥６９９．９０", 69990),
        ("A1 CNY 699.9", 69990),
        ("RMB 1,099.05", 109905),
        ("￥１，０９９．０５", 109905),
        ("１２０．９９ 元", 12099),
        ("9.50 cNy", 950),
        ("ＣＮＹ　０．０１", 1),
        ("人民币 12.1", 1210),
        ("到手价为 699", 69900),
        ("参考价：６９９．５", 69950),
        ("¥.50", 50),
        ("A1，699元起", 69900),
    ] {
        draft.body = example.into();
        assert!(inspect_price(&draft, amount).is_empty(), "{example}");
        assert!(!inspect_price(&draft, amount + 1).is_empty(), "{example}");
    }
}

#[test]
fn price_mismatch_blocks_even_when_the_first_quoted_price_is_correct() {
    let mut draft = demo("微博");
    for amount in [
        "￥699 和 ¥699.01",
        "CNY 699\n实际价格 99",
        "699元，限时价 199元",
        "¥699.001",
        "¥-699",
        "¥699~799",
        "¥699万元",
        "¥99999999999999999999999999999",
        "￥０．０１",
    ] {
        draft.body = amount.into();
        assert!(!inspect_price(&draft, 69900).is_empty(), "{amount}");
    }
    draft.title = "A1 ¥500".into();
    draft.asset = "封面价签 699.05元".into();
    draft.kind = "CNY 70".into();
    assert_eq!(inspect_price(&draft, 69900).len(), 4);
    draft.body = "A1，3.5 mm 接口，功率 15W，图 1 / 3，9∶16 竖屏，12 元件".into();
    assert_eq!(inspect_price(&draft, 69900).len(), 3);
}

#[test]
fn simulated_blog_requires_disclosure_before_any_copy() {
    let mut draft = demo(SIM_BLOG);
    assert!(inspect(SIM_BLOG, &draft).is_empty());
    assert!(draft.body.starts_with(DISCLOSURE));
    draft.body = draft.body[DISCLOSURE.len()..].trim().to_owned();
    assert!(!inspect(SIM_BLOG, &draft).is_empty());
    draft.body.push_str(DISCLOSURE);
    assert!(!inspect(SIM_BLOG, &draft).is_empty());
}
