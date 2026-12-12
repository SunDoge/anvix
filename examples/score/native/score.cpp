#include "weights.h"
extern "C" float predict(const float* x) {
    return x[0]*weights[0] + x[1]*weights[1] + x[2]*weights[2];
}
