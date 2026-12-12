#include <cstddef>
extern "C" int luma(const unsigned char* pixels, size_t n) {
    unsigned sum = 0;
    for (size_t i = 0; i < n; ++i) sum += pixels[i];
    return n ? sum / n : 0;
}
