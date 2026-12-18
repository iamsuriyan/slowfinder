// Bad layout in C++: a std::vector of 64-byte particles, only mass is read.
#include <cstdio>
#include <vector>
struct Particle { double pos[3]; double vel[3]; double charge; float mass; int id; };
__attribute__((noinline)) double total_mass(const std::vector<Particle> &ps, float k) {
    double sum = 0;
    for (const auto &p : ps) sum += p.mass * k;
    return sum;
}
int main() {
    std::vector<Particle> ps(4000000);
    for (size_t i = 0; i < ps.size(); i++) ps[i].mass = i % 10;
    double t = 0;
    for (int k = 0; k < 60; k++) t += total_mass(ps, k);
    printf("%.0f\n", t);
}
