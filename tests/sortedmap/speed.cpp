// The same as speed.m31, with std::map.
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <map>
#include <string>
#include <vector>

static const int64_t TOTAL = 2000000;
static const int ATTEMPTS = 3;
static const int WIDTH = 100;

static int64_t now() {
    return std::chrono::steady_clock::now().time_since_epoch() / std::chrono::nanoseconds(1);
}

static std::vector<int64_t> shuffled(int64_t size) {
    std::vector<int64_t> numbers;
    for (int64_t number = 0; number < size; number++) numbers.push_back(number);
    uint64_t state = 31;
    for (int64_t place = size - 1; place > 0; place--) {
        state = state * 6364136223846793005u + 1442695040888963407u;
        int64_t other = (int64_t)((state >> 33) & 0x7fffffff) % (place + 1);
        std::swap(numbers[place], numbers[other]);
    }
    return numbers;
}

template <class K> static void run(const char *name, const std::vector<K> &keys) {
    int64_t best[5] = {INT64_MAX, INT64_MAX, INT64_MAX, INT64_MAX, INT64_MAX};
    int64_t sum = 0;
    for (int attempt = 0; attempt < ATTEMPTS; attempt++) {
        std::vector<std::map<K, int64_t>> maps(TOTAL / keys.size());
        int64_t times[6];
        sum = 0;
        times[0] = now();
        for (auto &map : maps)
            for (size_t i = 0; i < keys.size(); i++) map[keys[i]] = (int64_t)i;
        times[1] = now();
        for (auto &map : maps)
            for (auto &key : keys) sum += map.find(key)->second;
        times[2] = now();
        for (auto &map : maps)
            for (auto &entry : map) sum += entry.second;
        times[3] = now();
        for (auto &map : maps)
            for (size_t i = 0; i < keys.size() / WIDTH; i++) {
                int steps = 0;
                auto entry = map.lower_bound(keys[i]);
                const K &last = map.rbegin()->first;
                while (steps < WIDTH && entry != map.end() && entry->first < last) {
                    sum += entry->second;
                    ++entry;
                    steps++;
                }
            }
        times[4] = now();
        for (auto &map : maps) {
            for (auto &key : keys) map.erase(key);
            sum += (int64_t)map.size();
        }
        times[5] = now();
        for (int i = 0; i < 5; i++)
            if (times[i + 1] - times[i] < best[i]) best[i] = times[i + 1] - times[i];
    }
    printf("%s %zu std::map (set get walk range remove)", name, keys.size());
    for (int i = 0; i < 5; i++) printf(" %.1f", (double)best[i] / (double)TOTAL);
    printf(" sum %lld\n", (long long)sum);
}

int main() {
    for (int64_t size : {1000, 1000000}) {
        std::vector<int64_t> numbers = shuffled(size);
        run("int", numbers);
        std::vector<std::string> texts;
        for (int64_t number : numbers) texts.push_back("key_" + std::to_string(number));
        run("str", texts);
    }
}
