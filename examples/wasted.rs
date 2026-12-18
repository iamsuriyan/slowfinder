// Bad layout in Rust: a Vec of 64-byte orders, only price is read.
struct Order { _customer: [u8; 40], price: f64, _qty: u64, _id: u64 }
#[inline(never)]
fn total_price(orders: &[Order], k: f64) -> f64 {
    let mut sum = 0.0;
    for o in orders { sum += o.price * k; }
    sum
}
fn main() {
    let orders: Vec<Order> = (0..4_000_000u64)
        .map(|i| Order { _customer: [0; 40], price: (i % 10) as f64, _qty: i, _id: i })
        .collect();
    let mut t = 0.0;
    for k in 0..60 { t += total_price(&orders, k as f64); }
    println!("{t}");
}
