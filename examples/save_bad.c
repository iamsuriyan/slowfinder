// Slow: makes sure every single line is on the disk before writing the next.
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>
__attribute__((noinline)) int save(int file, int i) {
    char line[32];
    int n = snprintf(line, sizeof line, "line %d\n", i);
    return write(file, line, n) == n && fsync(file) == 0;
}
int main(int argc, char **argv) {
    int file = open(argv[argc - 1], O_CREAT | O_WRONLY | O_TRUNC, 0600), saved = 0;
    for (int i = 0; i < 400; i++)
        saved += save(file, i);
    printf("%d\n", saved);
}
