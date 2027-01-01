"""The same operations as operations.m31, on a dict.

    python3 -I tests/ordered_map/test_dict.py SEED COUNT

Since Python 3.7 a dict keeps its keys in the order they were first set, and
that is what an OrderedMap promises. Prints one line for each run.
"""

import sys

MASK = (1 << 64) - 1


def signed(value):
    return value - (1 << 64) if value >> 63 else value


def main():
    state = int(sys.argv[1])
    count = int(sys.argv[2]) // 18

    def below(limit):
        nonlocal state
        state = (state * 6364136223846793005 + 1442695040888963407) & MASK
        return (state >> 33) % limit

    for space in (6, 12, 20, 100, 3000, 100_000):
        for name in ("int", "str", "own"):
            model = {}
            digest = 0

            def add(number):
                nonlocal digest
                digest = (digest * 1_000_003 + number) & MASK

            def add_all():
                add(len(model))
                for key in model:
                    add(key)
                for value in model.values():
                    add(value)

            for step in range(count):
                choice = below(100)
                key = below(space)
                if choice < 48:
                    model[key] = step
                elif choice < 75:
                    model.pop(key, None)
                elif choice < 95:
                    add(model.get(key, -1))
                elif choice < 98:
                    add(4 if key in model else 5)
                elif below(space) == 0:
                    model.clear()
                elif below(space) < 4:
                    model = dict(model)
                if step % (space * 4) == 0:
                    add_all()
            add_all()
            print(f"{name} {space}: {signed(digest)} {len(model)}")


main()
