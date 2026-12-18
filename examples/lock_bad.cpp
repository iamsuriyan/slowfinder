// Slow: eight threads, but each one does its slow work while holding the lock.
#include <chrono>
#include <cstdio>
#include <mutex>
#include <thread>
#include <vector>
std::mutex guard;
std::vector<int> results;
__attribute__((noinline)) void add(int item) {
    guard.lock();
    std::this_thread::sleep_for(std::chrono::milliseconds(2)); // stands for slow work
    results.push_back(item);
    guard.unlock();
}
int main() {
    std::vector<std::thread> threads;
    for (int t = 0; t < 8; t++)
        threads.emplace_back([] { for (int i = 0; i < 30; i++) add(i); });
    for (auto &t : threads) t.join();
    printf("%zu\n", results.size());
}
