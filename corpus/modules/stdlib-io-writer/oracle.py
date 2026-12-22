#!/usr/bin/env python3
"""The expected output of main.m31, computed with CPython.

    python3 -I oracle.py | diff - main.out

`print` and `io.put` are `sys.stdout.write` with and without "\\n", both
unbuffered here so the order is the order of the calls. `io.Writer` has no
CPython twin with the same contract -- `io.BufferedWriter` splits a large
write to fill its buffer, where the pinned rule (docs/stdlib-roundout-
decision.md §5.2) flushes first and hands a write of `capacity` or more
straight through -- so `Writer` below is that rule written out, over real
files in a temporary directory and over an `io.BytesIO`, and a `Probe` that
records write sizes as main.m31's does. Error text is `io.Error.to_str()`.
"""
import io
import os
import sys
import tempfile

out = sys.stdout


def p(s):
    out.write(str(s) + "\n")
    out.flush()


def put(s):
    out.write(s)
    out.flush()


DENIED = "permission denied"


class Refused(Exception):
    pass


class Writer:
    def __init__(self, target, capacity=65536):
        assert capacity >= 1
        self.target, self.capacity = target, capacity
        self.pending = b""
        self.live = True
        self.failure = None

    def write(self, data):
        assert self.live, "write on a closed Writer"
        if self.failure:
            return "Err(%s)" % self.failure
        if len(data) > self.capacity - len(self.pending):
            r = self.flush_pending()
            if r != "Ok(true)":
                return r
        if len(data) >= self.capacity:
            try:
                self.target.write(data)
            except Refused:
                self.fail()
                return "Err(%s)" % self.failure
            return "Ok(%d)" % len(data)
        self.pending += data
        return "Ok(%d)" % len(data)

    def put(self, s):
        return self.write(s.encode())

    def flush(self):
        assert self.live, "write on a closed Writer"
        return self.flush_pending()

    def close(self):
        if not self.live:
            return "Ok(true)"
        r = self.flush_pending()
        self.live = False
        return r

    def flush_pending(self):
        if self.failure:
            return "Err(%s)" % self.failure
        if self.pending:
            chunk, self.pending = self.pending, b""
            try:
                self.target.write(chunk)
            except Refused:
                self.fail()
                return "Err(%s)" % self.failure
        return "Ok(true)"

    def fail(self):
        self.failure = DENIED
        self.pending = b""


class Stdout:
    def write(self, data):
        put(data.decode())


class Probe:
    def __init__(self):
        self.sizes = []
        self.refusing = False

    def write(self, data):
        if self.refusing:
            raise Refused()
        self.sizes.append(len(data))


def file_text(path):
    with open(path, "rb") as f:
        return "[" + f.read().decode() + "]"


# --- io.put
p("print 1")
put("put a ")
put("put b\n")
p("print 2")
put("")
put("put ünïcode, then print: ")
p("print 3")

# --- a Writer over standard output
w = Writer(Stdout())
p(w.put("w1 "))
p(w.put("w2\n"))
p("printed before the flush")
p(w.flush())
w.put("w3 then ")
w.flush()
p("print 4")
put("put c\n")
p(w.flush())
p(w.close())
p(w.close())
p("print 5")

# --- a Writer over a file, capacity 8
with tempfile.TemporaryDirectory() as d:
    p("dir made")
    path = os.path.join(d, "out.txt")
    with open(path, "wb", buffering=0) as f:
        w = Writer(f, capacity=8)
        p(w.put("abc"))
        p(w.put("defgh"))
        p(file_text(path))
        p(w.put("i"))
        p(file_text(path))
        p(w.put("0123456789"))
        p(file_text(path))
        p(w.put("tail"))
        p(w.close())
        p(file_text(path))
        p("Ok(%d)" % f.write(b"!"))
    p("Ok(true)")
    p(file_text(path))

    # --- flush on drop
    log_path = os.path.join(d, "log.txt")
    with open(log_path, "wb", buffering=0) as f:
        w = Writer(f)
        for i in range(3):
            w.put("line %d\n" % i)
        p("lines buffered: " + file_text(log_path))
        w.close()  # what the destructor does at the end of the function
    p("after drop: " + file_text(log_path))

    # --- a Writer over an io.Buffer
    memory = io.BytesIO()
    w = Writer(memory, capacity=4)
    w.put("ab")
    p(len(memory.getvalue()))
    w.put("cde")
    p(memory.getvalue().decode())
    p(w.write(bytes([0, 255, 10])))
    p(memory.getvalue().hex())
    p(w.flush())
    p(memory.getvalue().hex())
    p(w.close())
    p(len(memory.getvalue()))

    # --- how many writes reach the target
    counter = Probe()
    w = Writer(counter, capacity=64)
    for _ in range(1000):
        w.put("1234567")
    w.close()
    p(len(counter.sizes))
    p(sum(counter.sizes))
    p(counter.sizes[0])
    p(counter.sizes[-1])
    big = Probe()
    w = Writer(big, capacity=16)
    w.put("small")
    block = bytes([7] * 100)
    p(w.write(block))
    p(len(big.sizes))
    p(big.sizes[0])
    p(big.sizes[1])
    w.close()
    p(len(big.sizes))

    # --- a failed flush is sticky
    refusing = Probe()
    w = Writer(refusing, capacity=8)
    p(w.put("abc"))
    refusing.refusing = True
    p(w.flush())
    refusing.refusing = False
    p(w.put("x"))
    p(w.write(block))
    p(w.flush())
    p(w.close())
    p(w.close())
    p(len(refusing.sizes))
    direct = Probe()
    direct.refusing = True
    w = Writer(direct, capacity=2)
    p(w.put("long"))
    direct.refusing = False
    p(w.put("a"))
    p(len(direct.sizes))

p("cleaned up")
p("false")
