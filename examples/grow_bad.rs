// Slow algorithm: removing from the front moves every other item.
#[inline(never)]
fn drain(queue: &mut Vec<u64>) -> u64 {
    let mut sum = 0u64;
    while !queue.is_empty() {
        sum = sum.wrapping_mul(31).wrapping_add(queue.remove(0));
    }
    sum
}
#[inline(never)]
fn contains(list: &[u64], value: u64) -> bool {
    list.iter().any(|v| *v == value)
}
fn main() {
    let n: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(60000);
    let mut list = Vec::new();
    for i in 0..n {
        let value = i.wrapping_mul(0x9E3779B97F4A7C15);
        if !contains(&list, value) { list.push(value); }
    }
    println!("{}", drain(&mut list));
}
