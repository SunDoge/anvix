#include <string_view>
const char* greeting();
int main() { return std::string_view(greeting()) == "Hello from Anvix" ? 0 : 1; }
