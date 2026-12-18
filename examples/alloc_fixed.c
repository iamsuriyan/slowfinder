// Same work as alloc_bad.c, reusing one buffer.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
__attribute__((noinline)) long handle(int i, char *buffer) {
    memset(buffer, i, 48);
    return buffer[i % 48];
}
int main(void) {
    long sum = 0;
    char *buffer = malloc(4096);
    for (int i = 0; i < 60000000; i++) {
        sum += handle(i, buffer);
    }
    printf("%ld\n", sum);
}
