// Slow: four threads all add to the same counter.
#include <atomic>
#include <cstdio>
#include <thread>
#include <vector>
std::atomic<long> hits{0};
void work() {
    for (long i = 0; i < 20000000; i++) hits.fetch_add(1, std::memory_order_relaxed);
}
int main() {
    std::vector<std::thread> threads;
    for (int i = 0; i < 4; i++) threads.emplace_back(work);
    for (auto &t : threads) t.join();
    printf("%ld\n", hits.load());
}
