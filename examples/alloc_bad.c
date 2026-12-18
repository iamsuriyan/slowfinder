// Slow: allocates and frees a small buffer for every item.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
__attribute__((noinline)) long handle(int i, char *buffer) {
    memset(buffer, i, 48);
    return buffer[i % 48];
}
int main(void) {
    long sum = 0;
    for (int i = 0; i < 60000000; i++) {
        char *buffer = malloc(48 + i % 2048);
        sum += handle(i, buffer);
        free(buffer);
    }
    printf("%ld\n", sum);
}
