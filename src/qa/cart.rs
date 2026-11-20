//! QA F01–F07 — port of QaCartTest.kt (pure math, same numbers as the APK).
use crate::core::cart::{self, CartLine, CartTotals, Discount, TaxClass};
use crate::core::money;

fn line(key: &str, price: i64, qty: i64, incl: bool, tc: TaxClass, open: bool, d: Option<Discount>) -> CartLine {
    let mut l = CartLine::new(key, key, qty, price, tc, if tc == TaxClass::ItbisExempt { 0 } else { 1800 }).with_discount(d).inclusive(incl);
    l.is_open_amount = open; l.item_id = if open { None } else { Some(format!("id-{key}")) }; l
}
fn l(key: &str, price: i64) -> CartLine { line(key, price, 1000, false, TaxClass::ItbisStandard, false, None) }
fn tot(lines: &[CartLine], itbis: bool, tip: bool, g: Option<Discount>) -> CartTotals {
    cart::totals(&cart::with_toggles(lines, itbis, 1800, false, 1600), g, if tip { cart::TIP_BP } else { 0 })
}

#[test] fn f01_1_parse_accepts_dot_comma_and_rd_prefix() {
    assert_eq!(money::parse_minor("1234.5"), Some(123450)); assert_eq!(money::parse_minor("1.234,50"), Some(123450));
    assert_eq!(money::parse_minor("RD$ 1,234.50"), Some(123450)); assert_eq!(money::parse_minor("1000"), Some(100000));
    assert_eq!(money::parse_minor(""), None); assert_eq!(money::parse_minor("abc"), None);
}
#[test] fn f01_2_format_groups_and_negatives() {
    assert_eq!(money::format_rd(123456), "RD$1,234.56"); assert_eq!(money::format(-5), "-0.05"); assert_eq!(money::xml(100000), "1000.00");
}
#[test] fn f01_3_rounding_half_away_from_zero() { assert_eq!(money::div_round(1, 2), 1); assert_eq!(money::div_round(-1, 2), -1); assert_eq!(money::pct(50, 1800), 9); }
#[test] fn f01_4_qty_parsing_and_format() {
    assert_eq!(money::parse_qty_milli("1.5"), Some(1500)); assert_eq!(money::format_qty(1500), "1.5"); assert_eq!(money::format_qty(2000), "2");
}
#[test] fn f04_1_itbis_on_adds_18_on_top_of_price_without_itbis() {
    let t = tot(&[l("a", 15000)], true, false, None);
    assert_eq!((t.taxable_minor(), t.itbis_minor(), t.total_minor()), (15000, 2700, 17700));
}
#[test] fn f04_2_itbis_off_makes_everything_exempt() {
    let t = tot(&[l("a", 15000)], false, false, None);
    assert_eq!((t.itbis_minor(), t.exempt_minor, t.total_minor()), (0, 15000, 15000));
}
#[test] fn f04_3_tip_is_10_percent_of_subtotal_without_itbis() {
    let t = tot(&[l("a", 15000)], true, true, None);
    assert_eq!(t.tip_minor, 1500); assert_eq!(t.total_minor(), 15000 + 2700 + 1500); assert_eq!(t.goods_total_minor(), 17700, "goods total excludes propina");
}
#[test] fn f04_4_old_products_saved_with_itbis_included_are_now_treated_as_without() {
    assert_eq!(tot(&[line("a", 11800, 1000, true, TaxClass::ItbisStandard, false, None)], true, false, None).total_minor(), 13924);
}
#[test] fn f04_5_per_product_exempt_flag_is_ignored_by_the_toggle() {
    assert_eq!(tot(&[line("arroz", 4500, 1000, false, TaxClass::ItbisExempt, false, None)], true, false, None).itbis_minor(), 810);
}
#[test] fn f04_6_four_combinations_always_add_up() {
    let ls = [line("a", 33333, 3000, false, TaxClass::ItbisStandard, false, None), l("b", 9999), line("c", 4567, 1250, false, TaxClass::ItbisStandard, false, None)];
    for i in [true, false] { for p in [true, false] {
        let t = tot(&ls, i, p, None);
        assert_eq!(t.taxable_minor() + t.exempt_minor + t.itbis_minor() + t.tip_minor, t.total_minor());
        assert_eq!(t.subtotal_minor - t.discount_minor, t.taxable_minor() + t.exempt_minor);
        assert_eq!(t.lines.iter().map(|x| x.itbis_minor).sum::<i64>(), t.itbis_minor());
    } }
}
#[test] fn f04_7_empty_cart_is_zero_with_both_on() { let t = tot(&[], true, true, None); assert_eq!((t.total_minor(), t.tip_minor), (0, 0)); }
#[test] fn f05_1_open_amount_follows_the_toggles_like_any_price() {
    let open = [line("Otro", 10000, 1000, true, TaxClass::ItbisStandard, true, None)];
    assert_eq!(tot(&open, true, false, None).total_minor(), 11800);
    assert_eq!(tot(&open, false, false, None).total_minor(), 10000);
    assert_eq!(tot(&open, true, true, None).total_minor(), 12800);
}
#[test] fn f05_2_open_amount_mixed_with_products() {
    let t = tot(&[line("Café", 5000, 2000, false, TaxClass::ItbisStandard, false, None), line("Otro", 2550, 1000, false, TaxClass::ItbisStandard, true, None)], true, true, None);
    assert_eq!((t.subtotal_minor, t.itbis_minor(), t.tip_minor, t.total_minor()), (12550, 2259, 1255, 16064));
}
#[test] fn f06_1_line_percent_discount_before_itbis_and_tip() {
    let t = tot(&[line("a", 10000, 1000, false, TaxClass::ItbisStandard, false, Some(Discount::Percent(1000)))], true, true, None);
    assert_eq!((t.discount_minor, t.taxable_minor(), t.itbis_minor(), t.tip_minor, t.total_minor()), (1000, 9000, 1620, 900, 11520));
}
#[test] fn f06_2_global_amount_discount_is_pre_itbis_and_allocated_exactly() {
    let t = tot(&[l("a", 10000), l("b", 20000), l("c", 333)], true, true, Some(Discount::Amount(1001)));
    assert_eq!(t.discount_minor, 1001); assert_eq!(t.lines.iter().map(|x| x.discount_minor).sum::<i64>(), 1001);
    assert_eq!(t.taxable_minor(), 30333 - 1001); assert_eq!(t.tip_minor, money::pct(29332, 1000));
}
#[test] fn f06_3_discount_can_not_exceed_the_sale() {
    let t = tot(&[l("a", 5000)], true, true, Some(Discount::Amount(999_999)));
    assert_eq!((t.total_minor(), t.tip_minor, t.itbis_minor()), (0, 0, 0));
    assert_eq!(tot(&[l("a", 5000)], true, true, Some(Discount::Percent(20_000))).total_minor(), 0);
}
#[test] fn f06_4_discount_shown_in_cart_equals_discount_on_receipt() {
    let t = tot(&[l("a", 10000)], true, false, Some(Discount::Amount(1000)));
    assert_eq!(t.discount_minor, 1000); assert_eq!(t.shown_discount_minor(), 1000); assert_eq!(t.lines[0].shown_discount_minor(), 1000);
}
#[test] fn f06_5_discount_with_itbis_off() {
    let t = tot(&[l("a", 10000)], false, true, Some(Discount::Percent(5000)));
    assert_eq!((t.exempt_minor, t.tip_minor, t.total_minor()), (5000, 500, 5500));
}
#[test] fn f03_1_weight_items_round_per_line() {
    let t = tot(&[line("arroz", 4500, 1234, false, TaxClass::ItbisStandard, false, None)], true, false, None);
    assert_eq!((t.subtotal_minor, t.itbis_minor(), t.total_minor()), (5553, 1000, 6553));
}
#[test] fn f03_2_many_lines_rounding_is_per_line_and_consistent() {
    let ls: Vec<_> = (1..=25).map(|i| line(&format!("x{i}"), 1999 + i, 1000 + i * 37, false, TaxClass::ItbisStandard, false, None)).collect();
    let t = tot(&ls, true, true, None);
    assert_eq!(t.lines.iter().map(|x| x.net_minor).sum::<i64>(), t.taxable_minor());
    assert_eq!(t.lines.iter().map(|x| x.net_minor + x.itbis_minor).sum::<i64>(), t.goods_total_minor());
}
#[test] fn f07_1_change() { assert_eq!(cart::change(17700, 20000), Some(2300)); assert_eq!(cart::change(17700, 10000), None); assert_eq!(cart::change(100, 100), Some(0)); }
#[test] fn f07_2_allocate_sums_exactly() {
    for amt in [1, 7, 100, 12345] { assert_eq!(cart::allocate(amt, &[1, 2, 3, 1000]).iter().sum::<i64>(), amt); }
    assert_eq!(cart::allocate(5, &[0, 0]), vec![0, 0]);
}
