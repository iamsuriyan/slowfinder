// Bad layout: the hot loop reads 4 bytes out of every 64-byte Player.
#include <stdio.h>
#include <stdlib.h>
struct Player { char name[32]; double x, y, z; int health; int id; };
#define N 4000000L
__attribute__((noinline)) long total_health(struct Player *p, long n, int min) {
    long sum = 0;
    for (long i = 0; i < n; i++)
        if (p[i].health > min) sum += p[i].health;
    return sum;
}
int main(void) {
    struct Player *p = calloc(N, sizeof *p);
    for (long i = 0; i < N; i++) p[i].health = i % 100;
    long t = 0;
    for (int k = 0; k < 100; k++) t += total_health(p, N, k % 7);
    printf("%ld\n", t);
}
