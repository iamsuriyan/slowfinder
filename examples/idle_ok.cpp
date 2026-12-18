// The main thread computes while four workers wait for something to do. That is
// normal, so nothing must be reported.
#include <condition_variable>
#include <cstdio>
#include <mutex>
#include <thread>
#include <vector>
std::mutex guard;
std::condition_variable wake;
bool done = false;
void work() {
    std::unique_lock<std::mutex> hold(guard);
    wake.wait(hold, [] { return done; });
}
int main(int argc, char **) {
    std::vector<std::thread> workers;
    for (int i = 0; i < 4; i++) workers.emplace_back(work);
    unsigned long total = argc;
    for (long i = 0; i < 800000000; i++) total = total * 31 + i;
    { std::lock_guard<std::mutex> hold(guard); done = true; }
    wake.notify_all();
    for (auto &w : workers) w.join();
    printf("%lu\n", total);
}
