// Slow: eight threads, but each one does its slow work while holding the lock.
use std::sync::Mutex;
use std::{thread, time::Duration};

#[inline(never)]
fn add(results: &Mutex<Vec<u32>>, item: u32) {
    let mut list = results.lock().unwrap();
    thread::sleep(Duration::from_millis(2)); // stands for slow work
    list.push(item);
}

fn main() {
    let results = Mutex::new(Vec::new());
    thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| (0..30).for_each(|item| add(&results, item)));
        }
    });
    println!("{}", results.lock().unwrap().len());
}
