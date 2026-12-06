"""Writes t_bcrypt_oracle.m31 and t_bcrypt_oracle.want into the directory
given as the only argument: bcrypt hashes made by libxcrypt (the system's
crypt(3), through ctypes) for seeded-random passwords and salts, at costs 4
and 12, under the $2a$, $2b$ and $2y$ prefixes.

For each vector the program prints `verify wrong made`: whether the password
verifies, whether a one-octet change does (it must not), and, for $2b$, the
hash `hash_with_salt` makes from the same salt (libxcrypt's string), else `-`.

Passwords are 0 to 200 octets of 1..255 (no NUL: C cannot take one), so the
72-octet cut and non-ASCII octets are both covered.

    python3 -I tests/bcrypt/oracle_bcrypt.py DIR
"""
import ctypes
import os
import random
import sys

ALPHABET = b"./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"

libcrypt = ctypes.CDLL("libcrypt.so.2")
libcrypt.crypt.restype = ctypes.c_char_p
libcrypt.crypt.argtypes = [ctypes.c_char_p, ctypes.c_char_p]


def encode(data):
    out = bytearray()
    for start in range(0, len(data), 3):
        chunk = data[start:start + 3]
        value = int.from_bytes(chunk + bytes(3 - len(chunk)), "big")
        for position in range(len(chunk) + 1):
            out.append(ALPHABET[value >> (18 - 6 * position) & 63])
    return bytes(out)


def crypt(password, setting):
    made = libcrypt.crypt(password, setting)
    if made is None or not made.startswith(setting[:7]):
        sys.exit("libxcrypt refused %r" % setting)
    return made


def main():
    out_dir = sys.argv[1]
    rng = random.Random(4242)
    lengths = [0, 1, 2, 3, 4, 5, 8, 15, 16, 31, 32, 50, 70, 71, 72, 73, 100, 200]
    vectors = []
    for prefix in (b"$2a$", b"$2b$", b"$2y$"):
        for length in lengths:
            vectors.append((prefix, 4, length))
    vectors.append((b"$2b$", 12, 12))
    vectors.append((b"$2a$", 12, 80))
    vectors.append((b"$2y$", 12, 5))

    lines = ["import crypto.bcrypt;", "import encoding.hexcodec;", ""]
    lines.append("List<str> rows = [")
    want = []
    rows = []
    for prefix, cost, length in vectors:
        password = bytes(rng.randrange(1, 256) for _ in range(length))
        salt = bytes(rng.randrange(256) for _ in range(16))
        setting = prefix + b"%02d$" % cost + encode(salt)
        stored = crypt(password, setting)
        if len(stored) != 60:
            sys.exit("libxcrypt gave %r" % stored)
        rows += [password.hex(), salt.hex(), str(cost), stored.decode(), prefix.decode()]
        made = stored.decode() if prefix == b"$2b$" else "-"
        want.append("true false " + made)
    lines += ['    "%s",' % row for row in rows[:-1]]
    lines.append('    "%s"' % rows[-1])
    lines.append("];")
    lines.append("List<int> costs = [%s];" % ", ".join(str(cost) for _, cost, _ in vectors))
    lines += [
        "int index = 0;",
        "while (index < rows.size()) {",
        "    bytes password = hexcodec.literal(rows[index]);",
        "    bytes salt = hexcodec.literal(rows[index + 1]);",
        "    int cost = costs[index / 5];",
        "    str stored = rows[index + 3];",
        "    bytes wrong = clone(password);",
        "    wrong.push(122);",
        "    if (wrong.size() > 72) {",
        "        wrong[0] = wrong[0] % 255 + 1;",
        "    }",
        '    str made = "-";',
        '    if (rows[index + 4] == "$2b$") {',
        "        match (bcrypt.hash_with_salt(password, cost, salt)) {",
        "            case Ok(str text): {",
        "                made = text;",
        "            }",
        "            case Err(bcrypt.Error problem): {",
        "                made = problem.to_str();",
        "            }",
        "        }",
        "    }",
        '    print(bcrypt.is_match(password, stored).to_str() + " " + bcrypt.is_match(wrong, stored).to_str() + " " + made);',
        "    index = index + 5;",
        "}",
    ]
    with open(os.path.join(out_dir, "t_bcrypt_oracle.m31"), "w") as handle:
        handle.write("\n".join(lines) + "\n")
    with open(os.path.join(out_dir, "t_bcrypt_oracle.want"), "w") as handle:
        handle.write("\n".join(want) + "\n")


main()
