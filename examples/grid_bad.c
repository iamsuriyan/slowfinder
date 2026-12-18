// Slow: walks down the columns, but the grid is stored row by row.
#include <stdio.h>
#include <stdlib.h>
#define ROWS 8000
#define COLS 4000
__attribute__((noinline)) double total(double (*g)[COLS], double k) {
    double s = 0;
    for (int c = 0; c < COLS; c++)
        for (int r = 0; r < ROWS; r++)
            s += g[r][c] * k;
    return s;
}
int main(void) {
    double (*g)[COLS] = malloc(sizeof(double[ROWS][COLS]));
    for (int r = 0; r < ROWS; r++) for (int c = 0; c < COLS; c++) g[r][c] = (r + c) % 10;
    double t = 0;
    for (int k = 0; k < 8; k++) t += total(g, k);
    printf("%.0f\n", t);
}
