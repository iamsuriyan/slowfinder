// Control: big structs, but the loop uses every field, so layout is fine.
#include <stdio.h>
#include <stdlib.h>
struct Vec8 { double a, b, c, d, e, f, g, h; };
#define N 4000000L
__attribute__((noinline)) double sum_all(struct Vec8 *v, long n, double k) {
    double s = 0;
    for (long i = 0; i < n; i++)
        s += k * (v[i].a + v[i].b + v[i].c + v[i].d + v[i].e + v[i].f + v[i].g + v[i].h);
    return s;
}
int main(void) {
    struct Vec8 *v = calloc(N, sizeof *v);
    for (long i = 0; i < N; i++) v[i].a = v[i].h = i % 10;
    double t = 0;
    for (int k = 0; k < 60; k++) t += sum_all(v, N, k);
    printf("%.0f\n", t);
}
