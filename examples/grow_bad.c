// Slow algorithm: to skip duplicates, it searches the whole list every time.
#include <stdio.h>
#include <stdlib.h>
__attribute__((noinline)) int contains(const int *list, int n, int value) {
    for (int i = 0; i < n; i++)
        if (list[i] == value) return 1;
    return 0;
}
int main(int argc, char **argv) {
    int n = argc > 1 ? atoi(argv[1]) : 60000, count = 0;
    int *list = malloc(n * sizeof *list);
    for (int i = 0; i < n; i++) {
        int value = (int)((i * 2654435761u) >> 1);
        if (!contains(list, count, value)) list[count++] = value;
    }
    printf("%d\n", count);
}
