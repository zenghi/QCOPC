use super::*;

fn line(sku: &str, qty: i64) -> Line {
    Line {
        sku: sku.into(),
        qty,
    }
}

#[test]
fn shared_sku_waits_for_whole_order_but_unrelated_items_move() {
    let mut erp = Erp::default();
    for sku in ["A", "B", "C"] {
        erp.open_item(sku.into(), sku.into(), 5, 0).unwrap();
    }
    erp.order("O1".into(), vec![line("A", 2), line("B", 6)], "owner")
        .unwrap();
    erp.order("O2".into(), vec![line("A", 5)], "owner").unwrap();
    erp.order("O3".into(), vec![line("C", 1)], "owner").unwrap();
    assert_eq!(erp.orders[0].status, Status::Waiting);
    assert_eq!(erp.orders[1].status, Status::Waiting);
    assert_eq!(erp.orders[2].status, Status::Reserved);
    assert_eq!(erp.items["A"].reserved, 0);
    assert_eq!(erp.items["B"].reserved, 0);
    erp.adjust("B", 1, "盘盈").unwrap();
    assert_eq!(erp.items["A"].reserved, 2);
    assert_eq!(erp.items["B"].reserved, 6);
    assert_eq!(erp.orders[0].status, Status::Reserved);
    assert!(erp.adjust("B", -1, "盘亏").is_err());
    erp.close_order(&erp.orders[0].id.clone(), false).unwrap();
    assert_eq!(erp.items["A"].reserved, 5);
    assert_eq!(erp.items["B"].reserved, 0);
    assert_eq!(erp.orders[1].status, Status::Reserved);
}

#[test]
fn receipts_and_approved_but_unreceived_stock_do_not_inflate_availability() {
    let mut ledger = Ledger::default();
    ledger
        .erp
        .open_item("X".into(), "机壳".into(), 10, 2)
        .unwrap();
    ledger
        .erp
        .order("A".into(), vec![line("X", 12)], "owner")
        .unwrap();
    assert_eq!(snapshot(&ledger)["suggestions"][0]["suggested"], 4);
    ledger
        .erp
        .purchase("PO".into(), "X".into(), "".into(), 4)
        .unwrap();
    assert!(snapshot(&ledger)["suggestions"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(ledger.erp.orders[0].status, Status::Waiting);
    let po = ledger.erp.purchases[0].id.clone();
    assert!(ledger.erp.receive(&po, "A".into(), 2).unwrap());
    assert!(!ledger.erp.receive(&po, "A".into(), 2).unwrap());
    assert!(ledger.erp.receive(&po, "A".into(), 1).is_err());
    assert_eq!(ledger.erp.orders[0].status, Status::Reserved);
    ledger.erp.cancel_purchase(&po).unwrap();
    assert_eq!(snapshot(&ledger)["suggestions"][0]["suggested"], 2);
    assert!(ledger.erp.receive(&po, "B".into(), 1).is_err());
    let id = ledger.erp.orders[0].id.clone();
    ledger.erp.close_order(&id, true).unwrap();
    assert_eq!(ledger.erp.items["X"].on_hand, 0);
    assert!(ledger.erp.close_order(&id, true).is_err());
    assert!(ledger.erp.close_order(&id, false).is_err());
}
