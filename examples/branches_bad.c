// Slow: the `if` depends on random data, so the CPU keeps guessing wrong.
#include <stdio.h>
#include <stdlib.h>
#define N 1000000
__attribute__((noinline)) void split(const int *v, int n, int *low, int *high, int *counts) {
    int a = 0, b = 0;
    for (int i = 0; i < n; i++) {
        if (v[i] < 500) low[a++] = v[i];
        else high[b++] = v[i];
    }
    counts[0] = a; counts[1] = b;
}
int main(void) {
    int *v = malloc(N * 4), *low = malloc(N * 4), *high = malloc(N * 4), c[2];
    srand(1);
    for (int i = 0; i < N; i++) v[i] = rand() % 1000;
    long t = 0;
    for (int k = 0; k < 400; k++) { split(v, N, low, high, c); t += c[0] + low[k]; }
    printf("%ld\n", t);
}
