// Slow: builds a new String for every item.
fn main() {
    let mut total = 0usize;
    for i in 0..30_000_000u64 {
        let mut s = String::with_capacity(16 + (i % 64) as usize);
        s.push(if i % 2 == 0 { 'a' } else { 'b' });
        total += std::hint::black_box(&s).len();
    }
    println!("{total}");
}
