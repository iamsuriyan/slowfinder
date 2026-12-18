// Slow: like grid_bad.c, but the size of the grid is only known while running.
#include <stdio.h>
#include <stdlib.h>
__attribute__((noinline)) double total(const double *g, long rows, long cols, double k) {
    double s = 0;
    for (long c = 0; c < cols; c++)
        for (long r = 0; r < rows; r++)
            s += g[r * cols + c] * k;
    return s;
}
int main(int argc, char **argv) {
    long rows = argc > 1 ? atol(argv[1]) : 8000, cols = 4000;
    double *g = malloc(rows * cols * sizeof *g);
    for (long i = 0; i < rows * cols; i++) g[i] = i % 10;
    double t = 0;
    for (int k = 0; k < 8; k++) t += total(g, rows, cols, k);
    printf("%.0f\n", t);
}
