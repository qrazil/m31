"""The same operations as operations.m31, on a sorted list and a dict.

    python3 -I tests/sortedmap/test_bisect.py SEED COUNT

Prints one line for each run.
"""

import sys
from bisect import bisect_left, bisect_right, insort

MASK = (1 << 64) - 1


def signed(value):
    return value - (1 << 64) if value >> 63 else value


def str_key(number):
    # Code points sort as their UTF-8 bytes do.
    return ("key of entry ", "é", "")[number % 3] + str(number)


def str_number(key):
    return int(key[13:] if key[0] == "k" else key.lstrip("é"))


# For each kind: a key that sorts as the program's does, and its number back.
KINDS = {
    "int": (lambda number: number, lambda key: key),
    "str": (str_key, str_number),
    "own": (lambda number: -number, lambda key: -key),
}


def main():
    state = int(sys.argv[1])
    count = int(sys.argv[2]) // 12

    def below(limit):
        nonlocal state
        state = (state * 6364136223846793005 + 1442695040888963407) & MASK
        return (state >> 33) % limit

    for space in (12, 100, 3000, 100_000):
        for name, (make, number_of) in KINDS.items():
            order = []
            values = {}
            digest = 0

            def add(number):
                nonlocal digest
                digest = (digest * 1_000_003 + number) & MASK

            def put(key, value):
                if key not in values:
                    insort(order, key)
                values[key] = value

            def drop(key):
                if values.pop(key, None) is not None:
                    del order[bisect_left(order, key)]

            def add_all():
                add(len(order))
                for key in order:
                    add(number_of(key))
                    add(values[key])
                for key in order:
                    add(number_of(key))
                for key in order:
                    add(values[key])

            for step in range(count):
                choice = below(100)
                number = below(space)
                key = make(number)
                sets = 15 if step // (space * 2) % 2 == 1 else 50
                if choice < sets:
                    put(key, step)
                elif choice < 65:
                    drop(key)
                elif choice < 80:
                    add(values.get(key, -1))
                elif choice < 85:
                    add(4 if key in values else 5)
                elif choice < 87:
                    add(number_of(order[0]) if order else -1)
                    add(number_of(order[-1]) if order else -1)
                elif choice < 95:
                    until = make((number + below(60)) % space)
                    start = bisect_left(order, key)
                    found = order[start : max(start, min(start + 40, bisect_left(order, until)))]
                    for one in found:
                        add(number_of(one))
                        add(values[one])
                    add(len(found))
                elif choice < 98:
                    until = make((number + below(60)) % space)
                    place = bisect_left(order, key)
                    for _ in range(20):
                        if place >= len(order) or order[place] >= until:
                            break
                        one = order[place]
                        reached = number_of(one)
                        add(reached)
                        if below(2) == 0:
                            drop(one)
                        else:
                            put(one, step)
                            add(step)
                        place = bisect_right(order, one)
                elif below(space) == 0:
                    order.clear()
                    values.clear()
                elif below(space) < 4:
                    order = list(order)
                if step % (space * 4) == 0:
                    add_all()
            add_all()
            print(f"{name} {space}: {signed(digest)} {len(order)}")


main()
