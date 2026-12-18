// Slow: asks for 100 prices, one after another. Needs wait_server.py.
#include <arpa/inet.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
__attribute__((noinline)) int price(int port, int item) {
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(port)};
    inet_pton(AF_INET, "127.0.0.1", &to.sin_addr);
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (connect(s, (struct sockaddr *)&to, sizeof to)) exit(1);
    char text[512];
    int n = snprintf(text, sizeof text, "GET /%d HTTP/1.0\r\n\r\n", item), got = 0;
    if (write(s, text, n) != n) exit(1);
    while ((n = read(s, text + got, sizeof text - 1 - got)) > 0)
        got += n;
    close(s);
    text[got] = 0;
    return atoi(strstr(text, "\r\n\r\n") + 4);
}
int main(int argc, char **argv) {
    int total = 0;
    for (int item = 0; item < 100; item++)
        total += price(atoi(argv[1]), item);
    printf("%d\n", total);
}
