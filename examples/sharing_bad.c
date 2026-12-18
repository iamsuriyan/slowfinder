// Slow: each thread has its own counter, but they share one cache line.
#include <pthread.h>
#include <stdio.h>
struct Counter { volatile long hits; };
static struct Counter counters[4] __attribute__((aligned(64)));
static void *work(void *arg) {
    struct Counter *c = arg;
    for (long i = 0; i < 100000000; i++) c->hits++;
    return 0;
}
int main(void) {
    pthread_t t[4];
    for (int i = 0; i < 4; i++) pthread_create(&t[i], 0, work, &counters[i]);
    long sum = 0;
    for (int i = 0; i < 4; i++) { pthread_join(t[i], 0); sum += counters[i].hits; }
    printf("%ld\n", sum);
}
