// One big answer that arrives slowly, read in pieces. Needs wait_server.py.
#include <arpa/inet.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
int main(int argc, char **argv) {
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(atoi(argv[argc - 1]))};
    inet_pton(AF_INET, "127.0.0.1", &to.sin_addr);
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (connect(s, (struct sockaddr *)&to, sizeof to)) return 1;
    if (write(s, "GET /big HTTP/1.0\r\n\r\n", 21) != 21) return 1;
    static char part[65536];
    long n, size = 0;
    do {
        struct pollfd wait = {.fd = s, .events = POLLIN};
        poll(&wait, 1, -1);
        size += n = read(s, part, sizeof part);
    } while (n > 0);
    printf("%d\n", size > 50000);
}
