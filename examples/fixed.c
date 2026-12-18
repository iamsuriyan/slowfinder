// Same work as wasted.c, with health stored in its own array.
#include <stdio.h>
#include <stdlib.h>
struct PlayerRest { char name[32]; double x, y, z; int id; };
#define N 4000000L
__attribute__((noinline)) long total_health(int *health, long n, int min) {
    long sum = 0;
    for (long i = 0; i < n; i++)
        if (health[i] > min) sum += health[i];
    return sum;
}
int main(void) {
    struct PlayerRest *rest = calloc(N, sizeof *rest);
    int *health = calloc(N, sizeof *health);
    for (long i = 0; i < N; i++) { health[i] = i % 100; rest[i].id = 0; }
    long t = 0;
    for (int k = 0; k < 100; k++) t += total_health(health, N, k % 7);
    printf("%ld\n", t);
}
