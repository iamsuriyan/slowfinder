// A linked list. Its values can't simply move to their own array, so the
// wasted-data rule must stay quiet.
#include <stdio.h>
#include <stdlib.h>
typedef struct Node { struct Node *next; long value; char name[32]; } Node;
__attribute__((noinline)) long count(const Node *n, long wanted) {
    long found = 0;
    for (; n; n = n->next)
        if (n->value == wanted) found++;
    return found;
}
int main(void) {
    int n = 1000000;
    Node *nodes = malloc(n * sizeof *nodes);
    int *order = malloc(n * sizeof *order);
    for (int i = 0; i < n; i++) order[i] = i;
    srand(1);
    for (int i = n - 1; i > 0; i--) {
        int j = rand() % (i + 1), t = order[i];
        order[i] = order[j], order[j] = t;
    }
    for (int i = 0; i < n; i++) {
        nodes[order[i]].next = i + 1 < n ? &nodes[order[i + 1]] : NULL;
        nodes[order[i]].value = i % 10;
    }
    long total = 0;
    for (int k = 0; k < 30; k++) total += count(&nodes[order[0]], k % 10);
    printf("%ld\n", total);
}
