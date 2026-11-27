//! Cart math, a line-by-line port of `core/Cart.kt`. Pre-ITBIS discounts, per-line ITBIS, both price modes, propina legal.
use super::money;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaxClass { ItbisStandard, ItbisReduced, ItbisExempt }
impl TaxClass {
    pub const ALL: [TaxClass; 3] = [TaxClass::ItbisStandard, TaxClass::ItbisReduced, TaxClass::ItbisExempt];
    pub fn name(self) -> &'static str {
        match self { TaxClass::ItbisStandard => "ITBIS_STANDARD", TaxClass::ItbisReduced => "ITBIS_REDUCED", TaxClass::ItbisExempt => "ITBIS_EXEMPT" }
    }
    pub fn parse(s: &str) -> Option<TaxClass> { TaxClass::ALL.into_iter().find(|t| t.name() == s) }
}

/// Discount applied BEFORE ITBIS: a fixed amount or a percentage (basis points).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discount { Amount(i64), Percent(i32) }

#[derive(Clone, Debug, PartialEq)]
pub struct OptionPick { pub option_id: Option<String>, pub name: String, pub delta_minor: i64 }

#[derive(Clone, Debug, PartialEq)]
pub struct CartLine {
    pub key: String,
    pub item_id: Option<String>, // None = Otro monto
    pub description: String,
    pub unit: String,
    pub qty_milli: i64,
    /// incl. options; ITBIS-inclusive when `price_includes_tax`, else pre-ITBIS base
    pub unit_price_minor: i64,
    pub tax_class: TaxClass,
    pub tax_bp: i32,
    /// False until the cashier picks 18% / 16% / Exento on this line.
    pub tax_chosen: bool,
    pub options: Vec<OptionPick>,
    pub discount: Option<Discount>,
    pub unit_cost_minor: Option<i64>,
    pub is_open_amount: bool,
    pub is_service: bool,
    /// Shelf price already contains ITBIS: the customer pays exactly price × qty.
    pub price_includes_tax: bool,
}
impl CartLine {
    pub fn new(key: &str, description: &str, qty_milli: i64, unit_price_minor: i64, tax_class: TaxClass, tax_bp: i32) -> Self {
        CartLine { key: key.into(), item_id: None, description: description.into(), unit: "UND".into(), qty_milli, unit_price_minor, tax_class, tax_bp,
            tax_chosen: true, options: vec![], discount: None, unit_cost_minor: None, is_open_amount: false, is_service: false, price_includes_tax: false }
    }
    pub fn with_discount(mut self, d: Option<Discount>) -> Self { self.discount = d; self }
    pub fn inclusive(mut self, on: bool) -> Self { self.price_includes_tax = on; self }
}

/// gross/discount/net are pre-ITBIS (fiscal): gross - discount == net.
/// charge_gross/charge_discount/charge are what the customer sees: charge_gross - charge_discount == charge == net + itbis.
#[derive(Clone, Debug, PartialEq)]
pub struct LineTotals {
    pub line: CartLine,
    pub gross_minor: i64,
    pub discount_minor: i64,
    pub net_minor: i64,
    pub itbis_minor: i64,
    pub charge_gross_minor: i64,
    pub charge_discount_minor: i64,
}
impl LineTotals {
    pub fn charge_minor(&self) -> i64 { self.net_minor + self.itbis_minor }
    /// Discount to SHOW next to the line: the pre-ITBIS amount (same number as the receipt), except old ITBIS-included prices.
    pub fn shown_discount_minor(&self) -> i64 { if self.line.price_includes_tax { self.charge_discount_minor } else { self.discount_minor } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CartTotals {
    pub lines: Vec<LineTotals>,
    pub subtotal_minor: i64,
    pub discount_minor: i64,
    pub taxable_std_minor: i64,
    pub taxable_red_minor: i64,
    pub exempt_minor: i64,
    pub itbis_std_minor: i64,
    pub itbis_red_minor: i64,
    /// Propina legal rate (1000 = 10%) and amount; 0 when not charged.
    pub tip_bp: i32,
    pub tip_minor: i64,
}
impl CartTotals {
    pub fn taxable_minor(&self) -> i64 { self.taxable_std_minor + self.taxable_red_minor }
    pub fn itbis_minor(&self) -> i64 { self.itbis_std_minor + self.itbis_red_minor }
    /// Pre-ITBIS net of every line, including ones that still have no rate chosen.
    pub fn net_before_itbis_minor(&self) -> i64 { self.lines.iter().map(|l| l.net_minor).sum() }
    /// Fiscal total of the goods (what sales.total_minor stores): base + ITBIS, without propina.
    pub fn goods_total_minor(&self) -> i64 { self.lines.iter().map(|l| l.charge_minor()).sum() }
    /// What the customer pays: goods + propina legal.
    pub fn total_minor(&self) -> i64 { self.goods_total_minor() + self.tip_minor }
    pub fn charge_discount_minor(&self) -> i64 { self.lines.iter().map(|l| l.charge_discount_minor).sum() }
    /// Discount shown in the cart, at checkout and on the receipt (always the same pre-ITBIS number).
    pub fn shown_discount_minor(&self) -> i64 { self.lines.iter().map(|l| l.shown_discount_minor()).sum() }
}

/// True when the cart is not empty and every line has 18%, 16% or Exento chosen.
pub fn all_lines_have_tax(lines: &[CartLine]) -> bool { !lines.is_empty() && lines.iter().all(|l| l.tax_chosen) }

/// Apply one rate to every line (tests / helpers). Live sales set tax per line instead.
pub fn with_toggles(lines: &[CartLine], itbis_on: bool, itbis_bp: i32, itbis16_on: bool, itbis16_bp: i32) -> Vec<CartLine> {
    lines.iter().map(|l| {
        let mut c = l.clone(); c.price_includes_tax = false; c.tax_chosen = true;
        if itbis_on { c.tax_class = TaxClass::ItbisStandard; c.tax_bp = itbis_bp; }
        else if itbis16_on { c.tax_class = TaxClass::ItbisReduced; c.tax_bp = itbis16_bp; }
        else { c.tax_class = TaxClass::ItbisExempt; c.tax_bp = 0; }
        c
    }).collect()
}

/// Propina legal (Código de Trabajo art. 228): 10% of the consumo before ITBIS, after discounts.
pub const TIP_BP: i32 = 1000;
pub fn tip_of(net_before_itbis: i64, tip_bp: i32) -> i64 { if tip_bp <= 0 || net_before_itbis <= 0 { 0 } else { money::pct(net_before_itbis, tip_bp) } }

pub fn discount_of(base: i64, d: Option<Discount>) -> i64 {
    match d {
        None => 0,
        Some(Discount::Amount(m)) => m.clamp(0, base.max(0)),
        Some(Discount::Percent(bp)) => money::pct(base, bp.clamp(0, 10_000)),
    }
}

/// Per-line discounts first, then a global discount allocated proportionally (largest remainder); ITBIS per line on the discounted base.
pub fn totals(lines: &[CartLine], global: Option<Discount>, tip_bp: i32) -> CartTotals {
    let gross: Vec<i64> = lines.iter().map(|l| money::extend(l.qty_milli, l.unit_price_minor)).collect();
    let line_disc: Vec<i64> = lines.iter().enumerate().map(|(i, l)| discount_of(gross[i], l.discount)).collect();
    let after_line: Vec<i64> = (0..lines.len()).map(|i| gross[i] - line_disc[i]).collect();
    let base: i64 = after_line.iter().sum();
    let global_disc = discount_of(base, global);
    let alloc = allocate(global_disc, &after_line);
    let lt: Vec<LineTotals> = lines.iter().enumerate().map(|(i, l)| {
        let rate = if !l.tax_chosen || l.tax_class == TaxClass::ItbisExempt { 0 } else { l.tax_bp };
        let after = after_line[i] - alloc[i];
        if l.price_includes_tax {
            let net = money::remove_tax(after, rate); let itbis = after - net;
            let gross_base = money::remove_tax(gross[i], rate);
            LineTotals { line: l.clone(), gross_minor: gross_base, discount_minor: gross_base - net, net_minor: net, itbis_minor: itbis,
                charge_gross_minor: gross[i], charge_discount_minor: line_disc[i] + alloc[i] }
        } else {
            let itbis = money::pct(after, rate);
            LineTotals { line: l.clone(), gross_minor: gross[i], discount_minor: line_disc[i] + alloc[i], net_minor: after, itbis_minor: itbis,
                charge_gross_minor: gross[i] + money::pct(gross[i], rate),
                charge_discount_minor: line_disc[i] + alloc[i] + (money::pct(gross[i], rate) - itbis) }
        }
    }).collect();
    let sum = |f: &dyn Fn(&LineTotals) -> bool, g: &dyn Fn(&LineTotals) -> i64| lt.iter().filter(|x| f(x)).map(g).sum::<i64>();
    let net_sum: i64 = lt.iter().map(|x| x.net_minor).sum();
    CartTotals {
        subtotal_minor: lt.iter().map(|x| x.gross_minor).sum(),
        discount_minor: lt.iter().map(|x| x.discount_minor).sum(),
        taxable_std_minor: sum(&|x| x.line.tax_chosen && x.line.tax_class == TaxClass::ItbisStandard, &|x| x.net_minor),
        taxable_red_minor: sum(&|x| x.line.tax_chosen && x.line.tax_class == TaxClass::ItbisReduced, &|x| x.net_minor),
        exempt_minor: sum(&|x| x.line.tax_chosen && x.line.tax_class == TaxClass::ItbisExempt, &|x| x.net_minor),
        itbis_std_minor: sum(&|x| x.line.tax_chosen && x.line.tax_class == TaxClass::ItbisStandard, &|x| x.itbis_minor),
        itbis_red_minor: sum(&|x| x.line.tax_chosen && x.line.tax_class == TaxClass::ItbisReduced, &|x| x.itbis_minor),
        tip_bp,
        tip_minor: tip_of(net_sum, tip_bp),
        lines: lt,
    }
}

/// Split `amount` over `weights` proportionally; the result sums exactly to amount (largest remainder, stable order).
pub fn allocate(amount: i64, weights: &[i64]) -> Vec<i64> {
    let total: i64 = weights.iter().sum();
    if amount == 0 || total <= 0 { return vec![0; weights.len()]; }
    let raw: Vec<i64> = weights.iter().map(|w| w * amount).collect();
    let mut out: Vec<i64> = raw.iter().map(|r| r / total).collect();
    let mut rest = amount - out.iter().sum::<i64>();
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by(|a, b| (raw[*b] % total).cmp(&(raw[*a] % total))); // stable, like Kotlin sortedByDescending
    for i in order { if rest <= 0 { break; } out[i] += 1; rest -= 1; }
    out
}

/// Cash change; None if tendered is insufficient.
pub fn change(total_minor: i64, tendered_minor: i64) -> Option<i64> { let c = tendered_minor - total_minor; (c >= 0).then_some(c) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::money::{extend, pct, remove_tax};

    fn line(k: &str, qty: i64, price: i64, tc: TaxClass, bp: i32, d: Option<Discount>) -> CartLine { CartLine::new(k, k, qty, price, tc, bp).with_discount(d) }
    fn std(k: &str, qty: i64, price: i64) -> CartLine { line(k, qty, price, TaxClass::ItbisStandard, 1800, None) }

    // ---- MoneyCartTest.kt ----
    #[test] fn itbis_18_per_line() {
        let t = totals(&[std("a", 1000, 10000), std("b", 2000, 2550), line("c", 1000, 5000, TaxClass::ItbisExempt, 0, None)], None, 0);
        assert_eq!(20100, t.subtotal_minor); assert_eq!(15100, t.taxable_std_minor); assert_eq!(5000, t.exempt_minor);
        assert_eq!(1800 + 918, t.itbis_minor()); assert_eq!(20100 + 2718, t.total_minor());
    }
    #[test] fn discounts_applied_before_itbis() {
        let t = totals(&[line("a", 1000, 10000, TaxClass::ItbisStandard, 1800, Some(Discount::Percent(1000)))], None, 0);
        assert_eq!(1000, t.discount_minor); assert_eq!(9000, t.taxable_std_minor); assert_eq!(1620, t.itbis_minor()); assert_eq!(10620, t.total_minor());
    }
    #[test] fn global_discount_largest_remainder_sums_exactly() {
        let t = totals(&[std("a", 1000, 333), std("b", 1000, 333), std("c", 1000, 334)], Some(Discount::Amount(100)), 0);
        assert_eq!(100, t.lines.iter().map(|l| l.discount_minor).sum::<i64>()); assert_eq!(900, t.taxable_std_minor);
        let mut d: Vec<i64> = t.lines.iter().map(|l| l.discount_minor).collect(); d.sort();
        assert_eq!(vec![33, 33, 34], d);
    }
    #[test] fn allocation_never_loses_cents() {
        for n in 0..200i64 { let w: Vec<i64> = (0..(1 + n % 7)).map(|i| (i * 37 + n) % 1000 + 1).collect(); assert_eq!(n, allocate(n, &w).iter().sum::<i64>()); }
    }
    #[test] fn discount_cannot_exceed_base() { assert_eq!(500, discount_of(500, Some(Discount::Amount(900)))); }
    #[test] fn change_works() { assert_eq!(Some(380), change(9620, 10000)); assert_eq!(None, change(10000, 9000)); }

    // ---- InclusiveTaxTest.kt ----
    fn bp_of(tc: TaxClass) -> i32 { match tc { TaxClass::ItbisStandard => 1800, TaxClass::ItbisReduced => 1600, TaxClass::ItbisExempt => 0 } }
    fn inc(k: &str, qty: i64, price: i64, tc: TaxClass, d: Option<Discount>) -> CartLine { CartLine::new(k, k, qty, price, tc, bp_of(tc)).with_discount(d).inclusive(true) }
    fn incs(k: &str, qty: i64, price: i64) -> CartLine { inc(k, qty, price, TaxClass::ItbisStandard, None) }
    fn assert_consistent(t: &CartTotals) {
        for lt in &t.lines {
            assert_eq!(lt.charge_minor(), lt.net_minor + lt.itbis_minor, "base+itbis==charge");
            assert_eq!(lt.net_minor, lt.gross_minor - lt.discount_minor, "fiscal gross-disc==net");
            assert_eq!(lt.charge_minor(), lt.charge_gross_minor - lt.charge_discount_minor, "customer gross-disc==charge");
            if lt.line.tax_class == TaxClass::ItbisExempt { assert_eq!(0, lt.itbis_minor); }
        }
        assert_eq!(t.total_minor(), t.lines.iter().map(|l| l.charge_minor()).sum::<i64>());
        assert_eq!(t.total_minor(), t.lines.iter().map(|l| l.charge_gross_minor).sum::<i64>() - t.charge_discount_minor());
        assert_eq!(t.total_minor(), t.subtotal_minor - t.discount_minor + t.itbis_minor());
        assert_eq!(t.itbis_minor(), t.lines.iter().map(|l| l.itbis_minor).sum::<i64>());
    }
    #[test] fn two_coffees_at_50_is_exactly_100() {
        let t = totals(&[incs("cafe", 2000, 5000)], None, 0);
        assert_eq!(10000, t.lines[0].charge_minor()); assert_eq!(10000, t.total_minor());
        assert_eq!(8475, t.lines[0].net_minor); assert_eq!(1525, t.lines[0].itbis_minor);
        assert_consistent(&t);
    }
    #[test] fn screenshot_cart_is_347_50() {
        let t = totals(&[incs("Café", 2000, 5000), incs("Empanada", 1000, 7500), incs("Refresco", 1000, 6000), inc("Arroz", 2500, 4500, TaxClass::ItbisExempt, None)], None, 0);
        assert_eq!(vec![10000, 7500, 6000, 11250], t.lines.iter().map(|l| l.charge_minor()).collect::<Vec<_>>());
        assert_eq!(34750, t.total_minor()); assert_consistent(&t);
    }
    /// Small deterministic PRNG (the Kotlin test used kotlin.random with seeds 42/7; we keep the same invariants and volume).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); self.0 >> 33 }
        fn range(&mut self, lo: i64, hi: i64) -> i64 { lo + (self.next() as i64).rem_euclid(hi - lo) }
        fn bool(&mut self) -> bool { self.next() & 1 == 1 }
    }
    #[test] fn random_prices_and_qtys_line_gross_is_price_times_qty() {
        let mut r = Lcg(42);
        for _ in 0..5000 {
            let tc = TaxClass::ALL[r.range(0, 3) as usize];
            let price = r.range(1, 5_000_000); let bulk = r.bool();
            let qty = if bulk { r.range(1, 20_000) } else { r.range(1, 50) * 1000 };
            let t = totals(&[inc("x", qty, price, tc, None)], None, 0);
            let expected = if bulk { extend(qty, price) } else { price * (qty / 1000) };
            assert_eq!(expected, t.lines[0].charge_minor()); assert_eq!(expected, t.total_minor());
            assert_eq!(t.lines[0].net_minor, remove_tax(expected, bp_of(tc)));
            assert_consistent(&t);
        }
    }
    #[test] fn random_mixed_carts_with_discounts_never_lose_a_cent() {
        let mut r = Lcg(7);
        for _ in 0..2000 {
            let n = r.range(1, 8);
            let lines: Vec<CartLine> = (0..n).map(|i| {
                let d = match r.range(0, 4) { 0 => Some(Discount::Percent(r.range(1, 5000) as i32)), 1 => Some(Discount::Amount(r.range(1, 500))), _ => None };
                let qty = if r.bool() { r.range(1, 9) * 1000 } else { r.range(1, 9999) };
                let price = r.range(1, 200_000); let tc = TaxClass::ALL[r.range(0, 3) as usize];
                inc(&format!("l{i}"), qty, price, tc, d)
            }).collect();
            let g = match r.range(0, 3) { 0 => Some(Discount::Percent(r.range(1, 3000) as i32)), 1 => Some(Discount::Amount(r.range(1, 2000))), _ => None };
            let t = totals(&lines, g, 0);
            let gross_sum: i64 = lines.iter().map(|l| extend(l.qty_milli, l.unit_price_minor)).sum();
            assert_eq!(gross_sum, t.lines.iter().map(|l| l.charge_gross_minor).sum::<i64>());
            assert_eq!(gross_sum - t.charge_discount_minor(), t.total_minor());
            assert_consistent(&t);
        }
    }
    #[test] fn discounts_are_in_customer_money() {
        let t = totals(&[inc("a", 1000, 10000, TaxClass::ItbisStandard, Some(Discount::Amount(1000))), incs("b", 1000, 5000)], Some(Discount::Percent(1000)), 0);
        assert_eq!(12600, t.total_minor()); assert_eq!(2400, t.charge_discount_minor());
        assert_eq!(vec![8100, 4500], t.lines.iter().map(|l| l.charge_minor()).collect::<Vec<_>>()); assert_consistent(&t);
    }
    #[test] fn bulk_qty_rounded_once() { let t = totals(&[incs("arroz", 2_345, 6_381)], None, 0); assert_eq!(14963, t.total_minor()); assert_consistent(&t); }
    #[test] fn mixed_18_16_exempt() {
        let t = totals(&[incs("a", 3000, 3333), inc("b", 1000, 9999, TaxClass::ItbisReduced, None), inc("c", 1000, 1234, TaxClass::ItbisExempt, None)], None, 0);
        assert_eq!(9999 + 9999 + 1234, t.total_minor());
        assert_eq!(remove_tax(9999, 1800), t.taxable_std_minor); assert_eq!(9999 - remove_tax(9999, 1800), t.itbis_std_minor);
        assert_eq!(remove_tax(9999, 1600), t.taxable_red_minor); assert_eq!(1234, t.exempt_minor);
        assert_consistent(&t);
    }
    #[test] fn exclusive_lines_still_consistent() {
        let t = totals(&[line("x", 2000, 7500, TaxClass::ItbisStandard, 1800, Some(Discount::Amount(500)))], None, 0);
        assert_eq!(14500 + 2610, t.total_minor()); assert_consistent(&t);
    }

    // ---- PropinaTest.kt ----
    #[test] fn ten_percent_of_base_before_itbis() {
        let drink = |price: i64, d: Option<Discount>| inc("Trago", 1000, price, TaxClass::ItbisStandard, d);
        let t = totals(&[drink(35400, None)], None, TIP_BP);
        assert_eq!(30000, t.taxable_minor()); assert_eq!(5400, t.itbis_minor()); assert_eq!(3000, t.tip_minor);
        assert_eq!(35400, t.goods_total_minor()); assert_eq!(38400, t.total_minor());
        let off = totals(&[drink(35400, None)], None, 0);
        assert_eq!(0, off.tip_minor); assert_eq!(35400, off.total_minor());
        let mixed = totals(&[drink(41300, Some(Discount::Percent(1000))), line("e", 1000, 5000, TaxClass::ItbisExempt, 0, None)], None, TIP_BP);
        assert_eq!(pct(mixed.taxable_minor() + mixed.exempt_minor, 1000), mixed.tip_minor);
    }
    /// Mala Noche No! menu: RD$300 before ITBIS → 300 + 54 ITBIS + 30 propina = 384.
    #[test] fn menu_price_before_itbis_with_propina() {
        let t = totals(&[std("Fresa Frozen", 1000, 30000)], None, TIP_BP);
        assert_eq!(30000, t.taxable_minor()); assert_eq!(5400, t.itbis_minor()); assert_eq!(3000, t.tip_minor); assert_eq!(38400, t.total_minor());
    }


    #[test] fn items_enter_without_a_rate_and_charge_is_blocked() {
        let mut a = std("Café", 1000, 5000); a.tax_chosen = false;
        let mut b = std("Pan", 1000, 4000); b.tax_chosen = false;
        let cart = [a.clone(), b.clone()];
        assert!(!all_lines_have_tax(&cart));
        let t = totals(&cart, None, 0);
        assert_eq!(9000, t.net_before_itbis_minor());
        assert_eq!(0, t.itbis_minor());
        assert_eq!(0, t.exempt_minor);
        assert_eq!(0, t.taxable_minor());
        assert_eq!(9000, t.total_minor());
    }

    #[test] fn mixed_18_16_exempt_breaks_out_itbis_by_rate() {
        let cart = [
            line("Café", 1000, 5000, TaxClass::ItbisStandard, 1800, None),
            line("Arroz", 1000, 4500, TaxClass::ItbisReduced, 1600, None),
            line("Agua", 1000, 2000, TaxClass::ItbisExempt, 0, None),
        ];
        assert!(all_lines_have_tax(&cart));
        let t = totals(&cart, None, 0);
        assert_eq!(5000, t.taxable_std_minor); assert_eq!(900, t.itbis_std_minor);
        assert_eq!(4500, t.taxable_red_minor); assert_eq!(720, t.itbis_red_minor);
        assert_eq!(2000, t.exempt_minor);
        assert_eq!(1620, t.itbis_minor());
        assert_eq!(13120, t.total_minor());
        assert_eq!(13120, t.goods_total_minor());
    }

    #[test] fn checkout_stays_blocked_if_any_line_is_still_unset() {
        let almost = [std("A", 1000, 1000), { let mut b = std("B", 1000, 1000); b.tax_chosen = false; b }];
        assert!(!all_lines_have_tax(&almost));
        assert!(!all_lines_have_tax(&[]));
        assert!(all_lines_have_tax(&[line("A", 1000, 1000, TaxClass::ItbisExempt, 0, None)]));
    }
}
